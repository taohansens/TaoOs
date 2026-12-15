use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU64, Ordering};

const IA32_EFER: u32 = 0xC000_0080;
const IA32_STAR: u32 = 0xC000_0081;
const IA32_LSTAR: u32 = 0xC000_0082;
const IA32_FMASK: u32 = 0xC000_0084;

static BRK_START: AtomicU64 = AtomicU64::new(0x2400000);
static CURRENT_BRK: AtomicU64 = AtomicU64::new(0x2400000);
const BRK_MAX: u64 = 0x3F00000;

pub fn set_program_break(addr: u64) {
    BRK_START.store(addr, Ordering::Relaxed);
    CURRENT_BRK.store(addr, Ordering::Relaxed);
}

#[repr(C, packed)]
struct Tss {
    reserved1: u32,
    rsp0: u64,
    rsp1: u64,
    rsp2: u64,
    reserved2: u64,
    ist1: u64,
    ist2: u64,
    ist3: u64,
    ist4: u64,
    ist5: u64,
    ist6: u64,
    ist7: u64,
    reserved3: u64,
    reserved4: u16,
    iomap_base: u16,
}

#[repr(C, packed)]
struct GdtDescriptor {
    limit: u16,
    base: u64,
}

/// GDT com 7 slots de 64-bits:
/// 0 (0x00): Null
/// 1 (0x08): Kernel Code 64-bit (DPL 0)
/// 2 (0x10): Kernel Data (DPL 0)
/// 3 (0x18): User Data (DPL 3) -> STAR[63:48] + 8  = 0x18 | 3 = 0x1B
/// 4 (0x20): User Code 64-bit (DPL 3) -> STAR[63:48] + 16 = 0x20 | 3 = 0x23
/// 5..6 (0x28): TSS Descriptor (16 bytes no modo 64-bits)
static mut GDT: [u64; 7] = [
    0,
    0x00209A0000000000, // Kernel Code 64-bit
    0x0000920000000000, // Kernel Data
    0x0000F20000000000, // User Data (DPL=3)
    0x0020FA0000000000, // User Code 64-bit (DPL=3, L=1)
    0,                  // TSS low (preenchido em runtime)
    0,                  // TSS high (preenchido em runtime)
];

static mut TSS: Tss = Tss {
    reserved1: 0,
    rsp0: 0x200000, // Stack do Kernel caso ocorra exceção/interrupção em Ring 3
    rsp1: 0,
    rsp2: 0,
    reserved2: 0,
    ist1: 0,
    ist2: 0,
    ist3: 0,
    ist4: 0,
    ist5: 0,
    ist6: 0,
    ist7: 0,
    reserved3: 0,
    reserved4: 0,
    iomap_base: 104,
};

#[no_mangle]
static mut KERNEL_SYSCALL_STACK: [u8; 16384] = [0; 16384];
#[no_mangle]
static mut USER_RSP_SAVED: u64 = 0;

unsafe fn rdmsr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high, options(nomem, nostack));
    ((high as u64) << 32) | (low as u64)
}

unsafe fn wrmsr(msr: u32, val: u64) {
    let low = val as u32;
    let high = (val >> 32) as u32;
    asm!("wrmsr", in("ecx") msr, in("eax") low, in("edx") high, options(nomem, nostack));
}

extern "C" {
    fn syscall_entry();
}

global_asm!(
    r#"
    .global syscall_entry
    syscall_entry:
        // Ao entrar via syscall:
        // RCX = RIP do usuário, R11 = RFLAGS do usuário, RSP = ainda é a stack do usuário!
        mov [rip + USER_RSP_SAVED], rsp
        lea rsp, [rip + KERNEL_SYSCALL_STACK + 16384]

        // Salva registradores que o sysretq precisa ou que a ABI preserva
        push qword ptr [rip + USER_RSP_SAVED]
        push rcx
        push r11
        push rbx
        push rbp
        push r12
        push r13
        push r14
        push r15

        // Converte Linux Syscall ABI -> System V C ABI:
        // Syscall: rax=num, rdi=arg1, rsi=arg2, rdx=arg3
        // C ABI:   rdi=num, rsi=arg1, rdx=arg2, rcx=arg3
        mov rcx, rdx
        mov rdx, rsi
        mov rsi, rdi
        mov rdi, rax

        call tao_syscall_handler

        // Restaura registradores (RAX mantém o retorno da syscall!)
        pop r15
        pop r14
        pop r13
        pop r12
        pop rbp
        pop rbx
        pop r11
        pop rcx
        pop rsp

        sysretq
    "#
);

#[no_mangle]
pub extern "C" fn tao_syscall_handler(num: u64, arg1: u64, arg2: u64, arg3: u64) -> u64 {
    match num {
        // Linux sys_write(fd, buf, count)
        1 => {
            let fd = arg1;
            let buf = arg2 as *const u8;
            let count = arg3 as usize;
            if fd == 1 || fd == 2 {
                let slice = unsafe { core::slice::from_raw_parts(buf, count) };
                if let Ok(s) = core::str::from_utf8(slice) {
                    serial_print!("{}", s);
                }
                count as u64
            } else {
                u64::MAX // -1 (EBADF)
            }
        }
        // Linux sys_brk(addr)
        12 => {
            let cur = CURRENT_BRK.load(Ordering::Relaxed);
            let min = BRK_START.load(Ordering::Relaxed);
            if arg1 == 0 {
                cur
            } else if arg1 >= min && arg1 <= BRK_MAX {
                CURRENT_BRK.store(arg1, Ordering::Relaxed);
                arg1
            } else {
                cur
            }
        }
        // Linux sys_exit(status)
        60 => {
            serial_println!("[TaoOS] Processo Ring 3 finalizou via sys_exit({})", arg1);
            unsafe {
                asm!(
                    "out dx, al",
                    in("dx") 0x99u16,
                    in("al") 1u8,
                    options(nomem, nostack, preserves_flags)
                );
                asm!("hlt");
            }
            0
        }
        _ => {
            serial_println!("[TaoOS] Syscall não implementada: {}", num);
            u64::MAX // -ENOSYS
        }
    }
}

pub fn init_gdt_and_syscall() {
    unsafe {
        let tss_addr = core::ptr::addr_of!(TSS) as u64;
        let tss_limit = (core::mem::size_of::<Tss>() - 1) as u64;

        // Monta descritor TSS de 16 bytes nos índices 5 e 6 da GDT
        let low = (tss_limit & 0xFFFF)
            | ((tss_addr & 0xFFFFFF) << 16)
            | (0x89u64 << 40) // Present | 64-bit TSS Available
            | (((tss_limit >> 16) & 0xF) << 48)
            | (((tss_addr >> 24) & 0xFF) << 56);
        let high = tss_addr >> 32;

        let gdt_ptr = core::ptr::addr_of_mut!(GDT) as *mut u64;
        *gdt_ptr.add(5) = low;
        *gdt_ptr.add(6) = high;

        let gdtr = GdtDescriptor {
            limit: (core::mem::size_of::<[u64; 7]>() - 1) as u16,
            base: gdt_ptr as u64,
        };

        // Carrega nova GDT e TSS (0x28 = índice 5)
        asm!(
            "lgdt [{}]",
            "ltr ax",
            in(reg) &gdtr,
            in("ax") 0x28u16,
            options(nostack, preserves_flags)
        );

        // Habilita bit 0 (SCE - System Call Extensions) no EFER
        let efer = rdmsr(IA32_EFER);
        wrmsr(IA32_EFER, efer | 1);

        // STAR: Kernel CS=0x08 (bits 32..47), User Base=0x13 (bits 48..63)
        let star = ((0x13u64) << 48) | ((0x08u64) << 32);
        wrmsr(IA32_STAR, star);

        // LSTAR: Endereço do handler de syscall
        wrmsr(IA32_LSTAR, syscall_entry as *const () as u64);

        // FMASK: Limpa flag IF (0x200) ao entrar em syscall
        wrmsr(IA32_FMASK, 0x200);
    }
}

/// Salta de Ring 0 para Ring 3 usando `iretq`
pub unsafe fn enter_ring3(entry_rip: u64, user_rsp: u64) -> ! {
    asm!(
        "push 0x1B",      // User SS (0x18 | RPL 3)
        "push {rsp_val}", // User RSP
        "push 0x202",     // RFLAGS (IF=1, bit 1=1)
        "push 0x23",      // User CS (0x20 | RPL 3)
        "push {rip_val}", // User RIP
        "iretq",
        rsp_val = in(reg) user_rsp,
        rip_val = in(reg) entry_rip,
        options(noreturn)
    );
}
