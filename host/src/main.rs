use kvm_bindings::kvm_userspace_memory_region;
use kvm_ioctls::{Kvm, VcpuExit};
use std::io::Write;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

mod setup64;
mod virtio_net;

fn spawn_microvm(_worker_id: usize, code: Arc<Vec<u8>>, user_elf: Arc<Vec<u8>>, raw_html: String) -> (Duration, String) {
    let kvm = Kvm::new().unwrap();
    let vm = kvm.create_vm().unwrap();

    // Cria controlador de interrupções (PIC/IOAPIC/LAPIC) e Timer PIT (IRQ0) no kernel KVM
    // Necessário para escalonamento preemptivo real (Time-Slicing entre threads)
    vm.create_irq_chip().unwrap();
    vm.create_pit2(kvm_bindings::kvm_pit_config::default()).unwrap();

    let mem_size = 0x4000000; // 64MB (mapeados via 32 Huge Pages de 2MB em setup64.rs)

    let load_addr: *mut u8 = unsafe {
        libc::mmap(
            std::ptr::null_mut(), mem_size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_ANONYMOUS | libc::MAP_SHARED | libc::MAP_NORESERVE,
            -1, 0,
        ) as *mut u8
    };

    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), load_addr.add(0x10000), code.len()); }
    
    // Injetando o texto HTML simulado gigantesco na RAM!
    let mut payload = raw_html.into_bytes();
    payload.push(0); 
    unsafe { std::ptr::copy_nonoverlapping(payload.as_ptr(), load_addr.add(0x100000), payload.len()); }

    // Injetando o binário ELF64 externo em 32 MB (0x2000000) e seu tamanho em 0x1FFFFF8
    unsafe {
        let elf_len = user_elf.len() as u64;
        std::ptr::write(load_addr.add(0x1FFFFF8) as *mut u64, elf_len);
        std::ptr::copy_nonoverlapping(user_elf.as_ptr(), load_addr.add(0x2000000), user_elf.len());
    }

    let mem_region = kvm_userspace_memory_region {
        slot: 0, guest_phys_addr: 0x0, memory_size: mem_size as u64, userspace_addr: load_addr as u64, flags: 0,
    };
    unsafe { vm.set_user_memory_region(mem_region).unwrap(); }

    let vcpu = vm.create_vcpu(0).unwrap();

    // Injeta os recursos suportados da CPU física (PAE, Long Mode, etc.) na vCPU
    // Kernels Linux/KVM mais recentes exigem CPUID configurado antes de aceitar EFER.LME no set_sregs
    let cpuid = kvm.get_supported_cpuid(kvm_bindings::KVM_MAX_CPUID_ENTRIES).unwrap();
    vcpu.set_cpuid2(&cpuid).unwrap();

    unsafe { setup64::setup_long_mode(&vcpu, load_addr); }

    let mut regs = vcpu.get_regs().unwrap();
    regs.rip = 0x10000; regs.rsp = 0x200000; regs.rflags = 0x2; 
    vcpu.set_regs(&regs).unwrap();

    let mut exec_time = Duration::ZERO;
    let mut result_json = String::new();
    let mut vnet = virtio_net::VirtioNetHost::new();
    let start_time = Instant::now(); 

    loop {
        match vcpu.run().unwrap() {
            VcpuExit::MmioRead(addr, data) => {
                if addr >= virtio_net::VIRTIO_MMIO_BASE
                    && addr < virtio_net::VIRTIO_MMIO_BASE + virtio_net::VIRTIO_MMIO_SIZE
                {
                    vnet.mmio_read(addr - virtio_net::VIRTIO_MMIO_BASE, data);
                }
            }
            VcpuExit::MmioWrite(addr, data) => {
                if addr >= virtio_net::VIRTIO_MMIO_BASE
                    && addr < virtio_net::VIRTIO_MMIO_BASE + virtio_net::VIRTIO_MMIO_SIZE
                {
                    unsafe {
                        vnet.mmio_write(addr - virtio_net::VIRTIO_MMIO_BASE, data, load_addr);
                    }
                }
            }
            VcpuExit::IoOut(addr, data) => {
                match addr {
                    0x3f8 => {
                        // Porta Serial COM1: faz flush apenas ao encontrar '\n' para reduzir syscalls no Host
                        let mut stdout = std::io::stdout();
                        let _ = stdout.write_all(data);
                        if data.contains(&b'\n') {
                            let _ = stdout.flush();
                        }
                    }
                    0x99 => {
                        exec_time = start_time.elapsed();
                        unsafe {
                            let c_str = std::ffi::CStr::from_ptr(load_addr.add(0x180000) as *const i8);
                            result_json = c_str.to_str().unwrap().to_string();
                        }
                        break;
                    }
                    _ => {}
                }
            }
            VcpuExit::Hlt => break,
            VcpuExit::Shutdown => {
                eprintln!("[Host] ERRO: VcpuExit::Shutdown (Triple Fault no Guest!)");
                break;
            }
            other => {
                eprintln!("[Host] VMExit inesperado: {:?}", other);
                break;
            }
        }
    }

    unsafe { libc::munmap(load_addr as *mut libc::c_void, mem_size); }
    (exec_time, result_json)
}

fn main() {
    println!("\n========================================================");
    println!("TaoWorker: Exemplo Prático - Isolamento de Web Scraping");
    println!("========================================================\n");

    let code = Arc::new(std::fs::read("../guest_rust/target/guest.bin").unwrap());
    let elf_path = if std::path::Path::new("../user_threads/user_threads.elf").exists() {
        "../user_threads/user_threads.elf"
    } else if std::path::Path::new("../user_js/user_js.elf").exists() {
        "../user_js/user_js.elf"
    } else if std::path::Path::new("../user_c/user_c.elf").exists() {
        "../user_c/user_c.elf"
    } else {
        "../user_app/target/x86_64-unknown-none/release/user_app"
    };
    let user_elf = Arc::new(
        std::fs::read(elf_path)
            .expect("Compile o programa User-Space antes (user_threads/build.sh, user_js/build.sh, etc.)"),
    );

    let num_instances = 1; // 1 instância para ler o console serial COM1 sem embaralhar logs
    let mut handles = vec![];

    for i in 0..num_instances {
        let code_clone = Arc::clone(&code);
        let elf_clone = Arc::clone(&user_elf);
        
        // Simulando um texto sujo que o Host baixou da internet
        let raw_html = format!(
            "<html><body><h1>Edital {}</h1><p>Várias coisas confusas aqui...</p>\
             <div>CNPJ: 12.345.678/0001-{:02} - Pagamento Aprovado</div>\
             Mais lixo de HTML...</body></html>",
            i, i * 50000
        );
        
        let handle = thread::spawn(move || {
            spawn_microvm(i, code_clone, elf_clone, raw_html)
        });
        handles.push(handle);
    }

    for (i, handle) in handles.into_iter().enumerate() {
        let (duration, json_result) = handle.join().unwrap();
        println!("[VM {}] Latência do Parse: {} µs", i, duration.as_micros());
        println!("[VM {}] JSON Retornado: {}\n", i, json_result);
    }
}
