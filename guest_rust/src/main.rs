#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::format;
use core::arch::asm;
use core::panic::PanicInfo;
use core::alloc::{GlobalAlloc, Layout};

// =========================================================================
// 1. O NOSSO ALOCADOR DE MEMÓRIA (BUMP ALLOCATOR)
// Permite usar String, Vec, etc, gerenciando a memória física 1.6MB ~ 1.9MB
// =========================================================================
struct BumpAllocator {
    heap_start: usize,
    heap_end: usize,
    next: core::sync::atomic::AtomicUsize,
}

unsafe impl GlobalAlloc for BumpAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut next = self.next.load(core::sync::atomic::Ordering::Relaxed);
        let align = layout.align();
        let mut start = (next + align - 1) & !(align - 1); // Alinhamento de memória
        let end = start + layout.size();
        
        if end > self.heap_end {
            return core::ptr::null_mut(); // Out of Memory
        }
        
        self.next.store(end, core::sync::atomic::Ordering::Relaxed);
        start as *mut u8
    }
    
    // Bump allocator nunca libera memória individual (é efêmero, o Host destrói tudo no fim!)
    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
}

#[global_allocator]
static ALLOCATOR: BumpAllocator = BumpAllocator {
    heap_start: 0x1A0000,
    heap_end: 0x1FFFF0, // Deixa um respiro para a Stack (0x200000)
    next: core::sync::atomic::AtomicUsize::new(0x1A0000),
};

// =========================================================================
// 2. FUNÇÕES DE SUPORTE
// =========================================================================
unsafe fn outb(port: u16, val: u8) {
    asm!("out dx, al", in("dx") port, in("al") val, options(nomem, nostack, preserves_flags));
}

// =========================================================================
// 3. LÓGICA DE NEGÓCIO ISOLADA (O PARSER)
// =========================================================================
#[no_mangle]
#[link_section = ".text.boot"]
pub extern "C" fn _start() -> ! {
    let task_ptr = 0x100000 as *const u8;
    let result_ptr = 0x180000 as *mut u8;

    unsafe {
        // Lemos a string bruta enviada pelo host
        let mut len = 0;
        while *task_ptr.add(len) != 0 { len += 1; }
        
        let slice = core::slice::from_raw_parts(task_ptr, len);
        let raw_html = core::str::from_utf8_unchecked(slice);

        // AQUI ESTÁ O PODER ALTO NÍVEL: Agora temos String!
        // Vamos simular a busca por um "CNPJ" ou "Valor" num edital gigante.
        let mut extracted_value = "Não encontrado";
        
        if let Some(idx) = raw_html.find("CNPJ: ") {
            let start = idx + 6;
            let end = start + 18; // Pega os 18 caracteres seguintes
            if end <= raw_html.len() {
                extracted_value = &raw_html[start..end];
            }
        }

        // Criamos um JSON formatado dinamicamente
        let json_result: String = format!(
            "{{\"status\": \"sucesso\", \"extracao_segura\": \"{}\", \"bytes_analisados\": {}}}\0",
            extracted_value, raw_html.len()
        );

        // Copiamos a String dinâmica final de volta para a RAM do Host
        let res_bytes = json_result.as_bytes();
        core::ptr::copy_nonoverlapping(res_bytes.as_ptr(), result_ptr, res_bytes.len());

        // Sinaliza Sucesso!
        outb(0x99, 1);
        asm!("hlt");
    }

    loop {}
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}
