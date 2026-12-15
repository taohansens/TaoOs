use linked_list_allocator::LockedHeap;

/// Kernel Heap começa nos 4 MB físicos (0x400000) e tem 16 MB de tamanho (até 20 MB).
/// - 0x000000 .. 0x0200000: Page Tables, GDT, Kernel Code, Buffers I/O e Kernel Stack
/// - 0x0400000 .. 0x1400000: Kernel Heap (16 MB com alocação e liberação real)
/// - 0x1400000 .. 0x4000000: Reservado para futuros programas ELF64 em User-Space
pub const HEAP_START: usize = 0x400000;
pub const HEAP_SIZE: usize = 16 * 1024 * 1024;

#[global_allocator]
static ALLOCATOR: LockedHeap = LockedHeap::empty();

pub fn init_heap() {
    unsafe {
        ALLOCATOR.lock().init(HEAP_START as *mut u8, HEAP_SIZE);
    }
}
