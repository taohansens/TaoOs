use core::arch::asm;

const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;

const PIT_CH0_DATA: u16 = 0x40;
const PIT_CMD: u16 = 0x43;

#[inline]
unsafe fn outb(port: u16, val: u8) {
    asm!("out dx, al", in("dx") port, in("al") val, options(nomem, nostack, preserves_flags));
}

#[inline]
unsafe fn io_wait() {
    outb(0x80, 0);
}

/// Remapeia o PIC 8259 para os vetores 0x20..0x2F (evitando colisão com exceções 0x00..0x1F)
/// e configura o PIT Channel 0 para disparar IRQ0 (vetor 0x20) a ~500 Hz (a cada 2 ms).
pub fn init_pic_and_timer() {
    unsafe {
        // ICW1: Inicia inicialização em cascata
        outb(PIC1_CMD, 0x11);
        io_wait();
        outb(PIC2_CMD, 0x11);
        io_wait();

        // ICW2: Vector offsets (Master -> 0x20, Slave -> 0x28)
        outb(PIC1_DATA, 0x20);
        io_wait();
        outb(PIC2_DATA, 0x28);
        io_wait();

        // ICW3: Cascata IRQ2
        outb(PIC1_DATA, 4);
        io_wait();
        outb(PIC2_DATA, 2);
        io_wait();

        // ICW4: Modo 8086
        outb(PIC1_DATA, 0x01);
        io_wait();
        outb(PIC2_DATA, 0x01);
        io_wait();

        // Máscara: habilita apenas IRQ0 (Timer = bit 0 zerado -> 0xFE)
        outb(PIC1_DATA, 0xFE);
        outb(PIC2_DATA, 0xFF);

        // Configura PIT Channel 0: Modo 2/3 (Square Wave), acesso lobyte/hibyte
        // Frequência base = 1.193.182 Hz -> divisor 2386 ≈ 500 Hz (tick a cada 2 ms)
        let divisor: u16 = 2386;
        outb(PIT_CMD, 0x36);
        outb(PIT_CH0_DATA, (divisor & 0xFF) as u8);
        outb(PIT_CH0_DATA, (divisor >> 8) as u8);
    }
}

/// Envia End-Of-Interrupt (EOI) para o PIC Master
#[inline]
pub unsafe fn send_eoi() {
    outb(PIC1_CMD, 0x20);
}
