use kvm_bindings::kvm_userspace_memory_region;
use kvm_ioctls::{Kvm, VcpuExit};
use std::io::Write;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

mod setup64;
mod virtio_net;

fn spawn_microvm(
    _worker_id: usize,
    code: Arc<Vec<u8>>,
    user_elf: Arc<Vec<u8>>,
    raw_html: String,
    quiet_serial: bool,
) -> (Duration, String) {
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
    let mut vnet = virtio_net::VirtioNetHost::new(quiet_serial);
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
                        if !quiet_serial {
                            // Porta Serial COM1: faz flush apenas ao encontrar '\n' para reduzir syscalls no Host
                            let mut stdout = std::io::stdout();
                            let _ = stdout.write_all(data);
                            if data.contains(&b'\n') {
                                let _ = stdout.flush();
                            }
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

fn raise_nofile_limit() {
    unsafe {
        let mut rl = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut rl) == 0 {
            let target = rl.rlim_max.min(65536);
            if rl.rlim_cur < target {
                rl.rlim_cur = target;
                libc::setrlimit(libc::RLIMIT_NOFILE, &rl);
            }
        }
    }
}

fn main() {
    raise_nofile_limit();

    let num_instances: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);
    let quiet_serial = num_instances > 1;

    println!("\n========================================================");
    println!("TaoOS + TaoWorker: Benchmark de {} MicroVM(s) Simultânea(s)", num_instances);
    println!("(Boot 64-bit + VirtIO-Net Ping + ELF64 + pthreads)");
    println!("========================================================\n");

    let code = Arc::new(std::fs::read("../guest_rust/target/guest.bin").unwrap());
    let elf_path = if std::path::Path::new("../user_http/user_http.elf").exists() {
        "../user_http/user_http.elf"
    } else if std::path::Path::new("../user_threads/user_threads.elf").exists() {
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

    let bench_start = Instant::now();
    let mut handles = Vec::with_capacity(num_instances);

    for i in 0..num_instances {
        let code_clone = Arc::clone(&code);
        let elf_clone = Arc::clone(&user_elf);
        let raw_html = format!(
            "<html><body><h1>Edital {}</h1><div>CNPJ: 12.345.678/0001-{:02}</div></body></html>",
            i,
            i % 100
        );

        let handle = thread::spawn(move || {
            spawn_microvm(i, code_clone, elf_clone, raw_html, quiet_serial)
        });
        handles.push(handle);
    }

    let mut total_vm_us: u128 = 0;
    let mut min_us: u128 = u128::MAX;
    let mut max_us: u128 = 0;
    let mut completed: usize = 0;

    for (i, handle) in handles.into_iter().enumerate() {
        let (duration, _json_result) = handle.join().unwrap();
        let us = duration.as_micros();
        total_vm_us += us;
        if us < min_us {
            min_us = us;
        }
        if us > max_us {
            max_us = us;
        }
        completed += 1;

        if !quiet_serial {
            println!("[VM {}] Latência total: {} µs", i, us);
        }
    }

    let wall_ms = bench_start.elapsed().as_secs_f64() * 1000.0;
    let avg_us = if completed > 0 { total_vm_us / completed as u128 } else { 0 };
    let vms_per_sec = if wall_ms > 0.0 {
        (completed as f64) / (wall_ms / 1000.0)
    } else {
        0.0
    };

    println!("\n>>> BENCHMARK CONCLUÍDO <<<");
    println!("MicroVMs KVM executadas      : {} / {}", completed, num_instances);
    println!("Tempo TOTAL Real (Wall-clock): {:.2} ms", wall_ms);
    println!("Throughput                   : {:.0} VMs/segundo", vms_per_sec);
    println!("Latência Melhor Caso         : {} µs", min_us);
    println!("Latência Média por VM        : {} µs", avg_us);
    println!("Latência Pior Caso           : {} µs", max_us);
    println!("========================================================\n");
}
