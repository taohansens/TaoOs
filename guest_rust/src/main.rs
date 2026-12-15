#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
mod serial;
mod allocator;
mod elf;
mod idt;
mod sched;
mod syscall;
mod timer;
#[cfg(feature = "net")]
mod virtio_net;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::arch::asm;
use core::panic::PanicInfo;

#[no_mangle]
#[link_section = ".text.boot"]
pub extern "C" fn _start() -> ! {
    // 1. Inicializa o alocador de memória real (Linked List Heap de 16 MB)
    allocator::init_heap();
    // 2. Inicializa a IDT 64-bits para capturar falhas (#PF, #GP, #UD, #DF, #DE)
    idt::init_idt();
    // 3. Configura GDT com descritores Ring 3, TSS e MSRs de syscall/sysretq
    syscall::init_gdt_and_syscall();

    serial_println!("[TaoOS] Kernel 64-bits inicializado (Ring 0)");
    serial_println!("[TaoOS] IDT 64-bits carregada (vetores #DE, #UD, #DF, #GP, #PF)");
    serial_println!("[TaoOS] GDT Ring 3, TSS e MSRs syscall/sysretq configurados");
    serial_println!(
        "[TaoOS] Heap ativo: 0x{:x} .. 0x{:x} ({} MB)",
        allocator::HEAP_START,
        allocator::HEAP_START + allocator::HEAP_SIZE,
        allocator::HEAP_SIZE / (1024 * 1024)
    );

    #[cfg(feature = "net")]
    virtio_net::init_and_ping_test();

    // 2. Teste rápido de alocação e liberação (dealloc) real no Heap
    {
        let boxed = Box::new(42u64);
        let mut items = Vec::new();
        items.push(*boxed);
        items.push(1337);
        serial_println!("[TaoOS] Teste Heap OK: Box={}, Vec={:?}", boxed, items);
    } // Aqui Box e Vec são liberados via dealloc() real!

    // 3. Mantém o fluxo do TaoWorker (leitura de 0x100000 -> JSON em 0x180000)
    let task_ptr = 0x100000 as *const u8;
    let result_ptr = 0x180000 as *mut u8;

    unsafe {
        let mut len = 0;
        while *task_ptr.add(len) != 0 {
            len += 1;
        }

        let slice = core::slice::from_raw_parts(task_ptr, len);
        let raw_html = core::str::from_utf8_unchecked(slice);

        let mut extracted_value = "Não encontrado";
        if let Some(idx) = raw_html.find("CNPJ: ") {
            let start = idx + 6;
            let end = start + 18;
            if end <= raw_html.len() {
                extracted_value = &raw_html[start..end];
            }
        }

        let json_result: String = format!(
            "{{\"status\": \"sucesso\", \"extracao_segura\": \"{}\", \"bytes_analisados\": {}}}\0",
            extracted_value,
            raw_html.len()
        );

        let res_bytes = json_result.as_bytes();
        core::ptr::copy_nonoverlapping(res_bytes.as_ptr(), result_ptr, res_bytes.len());

        // 4. Carrega o binário ELF64 externo injetado pelo Host em 32 MB (0x2000000)
        let elf_len = *(0x1FFFFF8 as *const u64) as usize;
        let elf_base = 0x2000000 as *const u8;

        serial_println!("[TaoOS] Carregando ELF64 de {} bytes em 0x2000000...", elf_len);
        match elf::load_elf(elf_base, elf_len) {
            Ok(loaded) => {
                syscall::set_program_break(loaded.brk_start);
                serial_println!(
                    "[TaoOS] ELF64 pronto! Entrypoint: 0x{:x}, brk_start: 0x{:x}",
                    loaded.entry,
                    loaded.brk_start
                );

                // Monta o layout inicial da stack Linux x86_64 (argc, argv, envp, auxv)
                // necessário para a glibc (__libc_start_main) inicializar TLS e auxv
                let user_rsp = setup_linux_user_stack(0x1800000, &loaded);

                // Inicializa Escalonador Round-Robin (Thread 1) e Timer Preemptivo PIT (500 Hz)
                sched::init(loaded.entry, user_rsp);
                timer::init_pic_and_timer();

                serial_println!("[TaoOS] Escalonador Preemptivo ativo (PIT 500 Hz, IRQ0 -> 0x20)");
                serial_println!("[TaoOS] Saltando para Ring 3 (User-Space)...");
                syscall::enter_ring3(loaded.entry, user_rsp);
            }
            Err(e) => {
                serial_println!("[TaoOS ERRO ELF] {}", e);
                asm!("hlt");
                loop {}
            }
        }
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    serial_println!("[TaoOS PANIC] {}", info);
    unsafe {
        asm!("hlt");
    }
    loop {}
}

/// Monta a stack inicial padrão da ABI Linux x86_64 para processos User-Space:
/// [RSP] -> argc, argv[0], NULL, envp(NULL), auxv(...)
unsafe fn setup_linux_user_stack(stack_top: u64, loaded: &elf::LoadedElf) -> u64 {
    let mut sp = stack_top;

    // 1. 16 bytes aleatórios para AT_RANDOM (usado pelo stack canary da glibc)
    sp -= 16;
    let rand_ptr = sp;
    let rand_slice = core::slice::from_raw_parts_mut(rand_ptr as *mut u8, 16);
    for (i, b) in rand_slice.iter_mut().enumerate() {
        *b = (0xA5u8).wrapping_add(i as u8);
    }

    // 2. String argv[0] = "taoos-app\0"
    let arg0 = b"taoos-app\0";
    sp -= arg0.len() as u64;
    let arg0_ptr = sp;
    core::ptr::copy_nonoverlapping(arg0.as_ptr(), arg0_ptr as *mut u8, arg0.len());

    // Alinha stack em 16 bytes
    sp &= !0xF;

    let push_u64 = |sp_ref: &mut u64, val: u64| {
        *sp_ref -= 8;
        *(*sp_ref as *mut u64) = val;
    };

    // Auxiliary Vector (auxv) - de trás para frente
    push_u64(&mut sp, 0);
    push_u64(&mut sp, 0);                  // AT_NULL (0)
    push_u64(&mut sp, rand_ptr);
    push_u64(&mut sp, 25);                 // AT_RANDOM (25)
    push_u64(&mut sp, 0);
    push_u64(&mut sp, 14);                 // AT_EGID (14)
    push_u64(&mut sp, 0);
    push_u64(&mut sp, 13);                 // AT_GID (13)
    push_u64(&mut sp, 0);
    push_u64(&mut sp, 12);                 // AT_EUID (12)
    push_u64(&mut sp, 0);
    push_u64(&mut sp, 11);                 // AT_UID (11)
    push_u64(&mut sp, loaded.entry);
    push_u64(&mut sp, 9);                  // AT_ENTRY (9)
    push_u64(&mut sp, 4096);
    push_u64(&mut sp, 6);                  // AT_PAGESZ (6)
    push_u64(&mut sp, loaded.phnum);
    push_u64(&mut sp, 5);                  // AT_PHNUM (5)
    push_u64(&mut sp, loaded.phent);
    push_u64(&mut sp, 4);                  // AT_PHENT (4)
    push_u64(&mut sp, loaded.phdr_vaddr);
    push_u64(&mut sp, 3);                  // AT_PHDR (3)

    // envp = [NULL]
    push_u64(&mut sp, 0);

    // argv = [arg0_ptr, NULL]
    push_u64(&mut sp, 0);
    push_u64(&mut sp, arg0_ptr);

    // argc = 1
    push_u64(&mut sp, 1);

    sp
}
