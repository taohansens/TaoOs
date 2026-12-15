use core::arch::{asm, global_asm};

#[repr(C, packed)]
#[derive(Copy, Clone)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    zero: u32,
}

impl IdtEntry {
    const fn missing() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            zero: 0,
        }
    }

    fn set_handler(&mut self, handler_addr: u64) {
        self.offset_low = (handler_addr & 0xFFFF) as u16;
        self.selector = 0x08; // Índice 1 da GDT (Kernel Code Segment 64-bit)
        self.ist = 0;
        self.type_attr = 0x8E; // Present (1) | DPL (00) | Interrupt Gate (0xE)
        self.offset_mid = ((handler_addr >> 16) & 0xFFFF) as u16;
        self.offset_high = ((handler_addr >> 32) & 0xFFFF_FFFF) as u32;
        self.zero = 0;
    }
}

#[repr(C, packed)]
struct IdtDescriptor {
    limit: u16,
    base: u64,
}

#[repr(C)]
pub struct ExceptionFrame {
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

static mut IDT: [IdtEntry; 256] = [IdtEntry::missing(); 256];

extern "C" {
    fn isr_stub_0();
    fn isr_stub_6();
    fn isr_stub_8();
    fn isr_stub_13();
    fn isr_stub_14();
    fn irq_stub_0();
}

global_asm!(
    r#"
    .global isr_stub_0
    isr_stub_0:
        push 0          // Dummy error code (#DE não empilha error code)
        push 0          // Vetor 0
        jmp isr_common

    .global isr_stub_6
    isr_stub_6:
        push 0          // Dummy error code (#UD não empilha error code)
        push 6          // Vetor 6
        jmp isr_common

    .global isr_stub_8
    isr_stub_8:
        push 8          // Vetor 8 (#DF já empilha error code)
        jmp isr_common

    .global isr_stub_13
    isr_stub_13:
        push 13         // Vetor 13 (#GP já empilha error code)
        jmp isr_common

    .global isr_stub_14
    isr_stub_14:
        push 14         // Vetor 14 (#PF já empilha error code)
        jmp isr_common

    isr_common:
        mov rdi, rsp    // 1º argumento: ponteiro para ExceptionFrame
        and rsp, -16    // Alinhamento ABI System V (16 bytes)
        call tao_exception_handler
    1:
        hlt
        jmp 1b

    .global irq_stub_0
    irq_stub_0:
        push rax
        push rcx
        push rdi
        push rsi
        push rdx
        push r8
        push r9
        push r10
        push r11
        push rbx
        push rbp
        push r12
        push r13
        push r14
        push r15

        mov rdi, rsp        // ponteiro para CpuContext
        mov rbx, rsp        // rbx é callee-saved (preservado em C)
        and rsp, -16
        call tao_irq0_handler
        mov rsp, rbx

        pop r15
        pop r14
        pop r13
        pop r12
        pop rbp
        pop rbx
        pop r11
        pop r10
        pop r9
        pop r8
        pop rdx
        pop rsi
        pop rdi
        pop rcx
        pop rax
        iretq
    "#
);

#[no_mangle]
pub extern "C" fn tao_irq0_handler(ctx: &mut crate::sched::CpuContext) {
    unsafe {
        crate::timer::send_eoi();
    }
    crate::sched::on_timer_tick(ctx);
}

#[no_mangle]
pub extern "C" fn tao_exception_handler(frame: &ExceptionFrame) {
    let name = match frame.vector {
        0 => "#DE (Divide Error)",
        6 => "#UD (Invalid Opcode)",
        8 => "#DF (Double Fault)",
        13 => "#GP (General Protection Fault)",
        14 => "#PF (Page Fault)",
        _ => "Exceção Desconhecida",
    };

    serial_println!("\n========================================================");
    serial_println!("[TaoOS EXCEÇÃO DE CPU] Vetor {}: {}", frame.vector, name);
    serial_println!("  RIP        : 0x{:016x}", frame.rip);
    serial_println!("  CS         : 0x{:04x}", frame.cs);
    serial_println!("  Error Code : 0x{:x}", frame.error_code);
    serial_println!("  RFLAGS     : 0x{:016x}", frame.rflags);
    serial_println!("  RSP        : 0x{:016x}", frame.rsp);

    if frame.vector == 14 {
        let cr2: u64;
        unsafe {
            asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack, preserves_flags));
        }
        serial_println!("  CR2 (Addr) : 0x{:016x}", cr2);
    }

    // Imprime os primeiros 4 valores no topo da stack para rastrear quem chamou (callers)
    if frame.rsp >= 0x100000 && frame.rsp < 0x3FF0000 {
        serial_println!("  Stack top  :");
        for i in 0..4 {
            let val = unsafe { *((frame.rsp as *const u64).add(i)) };
            serial_println!("    [RSP+{:02}] = 0x{:016x}", i * 8, val);
        }
    }
    serial_println!("========================================================\n");
}

pub fn init_idt() {
    unsafe {
        let idt_ptr = core::ptr::addr_of_mut!(IDT) as *mut IdtEntry;
        (*idt_ptr.add(0)).set_handler(isr_stub_0 as *const () as u64);
        (*idt_ptr.add(6)).set_handler(isr_stub_6 as *const () as u64);
        (*idt_ptr.add(8)).set_handler(isr_stub_8 as *const () as u64);
        (*idt_ptr.add(13)).set_handler(isr_stub_13 as *const () as u64);
        (*idt_ptr.add(14)).set_handler(isr_stub_14 as *const () as u64);
        (*idt_ptr.add(32)).set_handler(irq_stub_0 as *const () as u64); // Vetor 0x20 = PIT Timer IRQ0

        let idtr = IdtDescriptor {
            limit: (core::mem::size_of::<[IdtEntry; 256]>() - 1) as u16,
            base: idt_ptr as u64,
        };

        asm!("lidt [{}]", in(reg) &idtr, options(readonly, nostack, preserves_flags));
    }
}
