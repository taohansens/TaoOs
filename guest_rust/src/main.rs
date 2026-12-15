#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
mod serial;
mod allocator;
mod elf;
mod idt;
mod syscall;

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
                serial_println!("[TaoOS] Saltando para Ring 3 (User-Space)...");
                syscall::enter_ring3(loaded.entry, 0x1800000);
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
