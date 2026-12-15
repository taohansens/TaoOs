use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU64, Ordering};

const IA32_EFER: u32 = 0xC000_0080;
const IA32_STAR: u32 = 0xC000_0081;
const IA32_LSTAR: u32 = 0xC000_0082;
const IA32_FMASK: u32 = 0xC000_0084;
const IA32_FS_BASE: u32 = 0xC000_0100;
const IA32_GS_BASE: u32 = 0xC000_0101;

static BRK_START: AtomicU64 = AtomicU64::new(0x2400000);
static CURRENT_BRK: AtomicU64 = AtomicU64::new(0x2400000);
const BRK_MAX: u64 = 0x3000000; // Até 48 MB para brk

static MMAP_NEXT: AtomicU64 = AtomicU64::new(0x3000000); // 48 MB .. 63 MB para mmap anônimo
const MMAP_MAX: u64 = 0x3F00000;

#[repr(C)]
struct IoVec {
    iov_base: *const u8,
    iov_len: usize,
}

#[repr(C)]
struct UtsName {
    sysname: [u8; 65],
    nodename: [u8; 65],
    release: [u8; 65],
    version: [u8; 65],
    machine: [u8; 65],
    domainname: [u8; 65],
}

fn copy_cstr(dst: &mut [u8; 65], s: &[u8]) {
    let n = s.len().min(64);
    dst[..n].copy_from_slice(&s[..n]);
    dst[n] = 0;
}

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

        // Salva registradores preservados pela Linux Syscall ABI + RCX/R11/RSP
        // (Linux syscall preserva TODOS os registradores exceto RAX, RCX e R11!)
        push qword ptr [rip + USER_RSP_SAVED]
        push rcx
        push r11
        push rbx
        push rbp
        push r12
        push r13
        push r14
        push r15
        push rdi
        push rsi
        push rdx
        push r8
        push r9
        push r10

        // Converte Linux Syscall ABI -> System V C ABI:
        // Syscall: rax=num, rdi=arg1, rsi=arg2, rdx=arg3
        // C ABI:   rdi=num, rsi=arg1, rdx=arg2, rcx=arg3
        mov rcx, rdx
        mov rdx, rsi
        mov rsi, rdi
        mov rdi, rax

        call tao_syscall_handler

        // Restaura todos os registradores (RAX mantém o retorno da syscall!)
        pop r10
        pop r9
        pop r8
        pop rdx
        pop rsi
        pop rdi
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
    let ret = match num {
        // 1: Linux sys_write(fd, buf, count)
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
                (-9i64) as u64 // -EBADF
            }
        }
        // 5: Linux sys_fstat(fd, statbuf)
        5 => {
            if arg1 == 1 || arg1 == 2 {
                let statbuf = arg2 as *mut u8;
                unsafe {
                    core::ptr::write_bytes(statbuf, 0, 144);
                    // st_mode (offset 24, u32) = S_IFCHR (0o020000 | 0o666)
                    *(statbuf.add(24) as *mut u32) = 0o020666;
                    // st_blksize (offset 56, i64) = 4096
                    *(statbuf.add(56) as *mut i64) = 4096;
                }
                0
            } else {
                (-9i64) as u64 // -EBADF
            }
        }
        // 9: Linux sys_mmap(addr, len, prot, flags, fd, offset) -> suporte a MAP_ANONYMOUS
        9 => {
            let len_aligned = (arg2 + 0xFFF) & !0xFFF;
            if len_aligned == 0 {
                return (-22i64) as u64; // -EINVAL
            }
            let addr = MMAP_NEXT.fetch_add(len_aligned, Ordering::Relaxed);
            if addr + len_aligned > MMAP_MAX {
                return (-12i64) as u64; // -ENOMEM
            }
            unsafe {
                core::ptr::write_bytes(addr as *mut u8, 0, len_aligned as usize);
            }
            addr
        }
        // 10: Linux sys_mprotect(addr, len, prot)
        10 => 0,
        // 11: Linux sys_munmap(addr, len)
        11 => 0,
        // 12: Linux sys_brk(addr)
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
        // 13 / 14: rt_sigaction / rt_sigprocmask (stub para single-thread)
        13 | 14 => 0,
        // 16: Linux sys_ioctl(fd, request, arg) -> 0 para TCGETS (0x5401) ativa line-buffering no printf
        16 => {
            if (arg1 == 1 || arg1 == 2) && arg2 == 0x5401 {
                0
            } else {
                (-25i64) as u64 // -ENOTTY
            }
        }
        // 20: Linux sys_writev(fd, iov, iovcnt)
        20 => {
            let fd = arg1;
            let iov_ptr = arg2 as *const IoVec;
            let iovcnt = arg3 as usize;
            if fd != 1 && fd != 2 {
                return (-9i64) as u64; // -EBADF
            }
            let mut total: usize = 0;
            for i in 0..iovcnt {
                let iov = unsafe { &*iov_ptr.add(i) };
                if !iov.iov_base.is_null() && iov.iov_len > 0 {
                    let slice = unsafe { core::slice::from_raw_parts(iov.iov_base, iov.iov_len) };
                    if let Ok(s) = core::str::from_utf8(slice) {
                        serial_print!("{}", s);
                    }
                    total += iov.iov_len;
                }
            }
            total as u64
        }
        // 39: Linux sys_getpid
        39 => 1,
        // 60: sys_exit(status) | 231: sys_exit_group(status)
        60 | 231 => {
            serial_println!("[TaoOS] Processo Ring 3 finalizou via exit({})", arg1);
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
        // 63: Linux sys_uname(buf)
        63 => {
            let uts = unsafe { &mut *(arg1 as *mut UtsName) };
            unsafe { core::ptr::write_bytes(uts as *mut UtsName, 0, 1); }
            copy_cstr(&mut uts.sysname, b"Linux");
            copy_cstr(&mut uts.nodename, b"taoos");
            copy_cstr(&mut uts.release, b"6.8.0-taoos");
            copy_cstr(&mut uts.version, b"#1 TaoOS Bare-Metal");
            copy_cstr(&mut uts.machine, b"x86_64");
            0
        }
        // 89: Linux sys_readlink(path, buf, bufsiz)
        89 => (-2i64) as u64, // -ENOENT
        // 96: Linux sys_gettimeofday(tv, tz)
        96 => {
            if arg1 != 0 {
                let lo: u32;
                let hi: u32;
                unsafe {
                    asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack));
                }
                let tsc = ((hi as u64) << 32) | (lo as u64);
                let us_total = tsc / 3000;
                let tv = arg1 as *mut i64;
                unsafe {
                    *tv = (us_total / 1_000_000) as i64;
                    *tv.add(1) = (us_total % 1_000_000) as i64;
                }
            }
            0
        }
        // 158: Linux sys_arch_prctl(code, addr) -> TLS (FS_BASE / GS_BASE)
        158 => {
            const ARCH_SET_GS: u64 = 0x1001;
            const ARCH_SET_FS: u64 = 0x1002;
            const ARCH_GET_FS: u64 = 0x1003;
            unsafe {
                match arg1 {
                    ARCH_SET_FS => {
                        wrmsr(IA32_FS_BASE, arg2);
                        0
                    }
                    ARCH_GET_FS => {
                        *(arg2 as *mut u64) = rdmsr(IA32_FS_BASE);
                        0
                    }
                    ARCH_SET_GS => {
                        wrmsr(IA32_GS_BASE, arg2);
                        0
                    }
                    _ => (-22i64) as u64, // -EINVAL
                }
            }
        }
        // 202: Linux sys_futex
        202 => 0,
        // 218: Linux sys_set_tid_address(tidptr)
        218 => 1,
        // 228: Linux sys_clock_gettime(clk_id, tp) -> usa TSC aproximado (~3 GHz)
        228 => {
            if arg2 != 0 {
                let lo: u32;
                let hi: u32;
                unsafe {
                    asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack));
                }
                let tsc = ((hi as u64) << 32) | (lo as u64);
                let ns_total = tsc / 3; // ~3 ciclos por ns
                let sec = (ns_total / 1_000_000_000) as i64;
                let nsec = (ns_total % 1_000_000_000) as i64;
                let tp = arg2 as *mut i64;
                unsafe {
                    *tp = sec;
                    *tp.add(1) = nsec;
                }
            }
            0
        }
        // 267: Linux sys_readlinkat(dirfd, pathname, buf, bufsiz)
        267 => (-2i64) as u64, // -ENOENT
        // 273: Linux sys_set_robust_list(head, len)
        273 => 0,
        // 302: Linux sys_prlimit64(pid, resource, new_rlim, old_rlim)
        302 => (-38i64) as u64, // -ENOSYS
        // 318: Linux sys_getrandom(buf, buflen, flags)
        318 => {
            let buf = arg1 as *mut u8;
            let len = arg2 as usize;
            let mut seed: u64;
            unsafe {
                let lo: u32;
                let hi: u32;
                asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack));
                seed = ((hi as u64) << 32) | (lo as u64) | 0x9E37_79B9_7F4A_7C15;
            }
            for i in 0..len {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                unsafe { *buf.add(i) = (seed & 0xFF) as u8; }
            }
            len as u64
        }
        // 334: Linux sys_rseq -> -ENOSYS (glibc faz fallback limpo)
        334 => (-38i64) as u64,
        _ => {
            serial_println!("[TaoOS] Syscall nao implementada: {} (arg1=0x{:x})", num, arg1);
            (-38i64) as u64 // -ENOSYS
        }
    };
    ret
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
/// Zera os registradores (especialmente RDX = rtld_fini = 0 exigido pela ABI ELF x86_64!)
pub unsafe fn enter_ring3(entry_rip: u64, user_rsp: u64) -> ! {
    asm!(
        "push 0x1B",      // User SS (0x18 | RPL 3)
        "push {rsp_val}", // User RSP
        "push 0x202",     // RFLAGS (IF=1, bit 1=1)
        "push 0x23",      // User CS (0x20 | RPL 3)
        "push {rip_val}", // User RIP
        "xor rdx, rdx",   // ABI x86_64: RDX = rtld_fini = NULL (0)
        "xor rax, rax",
        "xor rbx, rbx",
        "xor rcx, rcx",
        "xor rsi, rsi",
        "xor rdi, rdi",
        "xor rbp, rbp",
        "xor r8, r8",
        "xor r9, r9",
        "xor r10, r10",
        "xor r11, r11",
        "iretq",
        rsp_val = in(reg) user_rsp,
        rip_val = in(reg) entry_rip,
        options(noreturn)
    );
}
