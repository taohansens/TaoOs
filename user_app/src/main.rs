#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;

unsafe fn sys_write(fd: u64, buf: *const u8, len: usize) -> u64 {
    let ret: u64;
    asm!(
        "syscall",
        in("rax") 1u64,
        in("rdi") fd,
        in("rsi") buf,
        in("rdx") len,
        lateout("rcx") _,
        lateout("r11") _,
        lateout("rax") ret,
        options(nostack)
    );
    ret
}

unsafe fn sys_brk(addr: u64) -> u64 {
    let ret: u64;
    asm!(
        "syscall",
        in("rax") 12u64,
        in("rdi") addr,
        lateout("rcx") _,
        lateout("r11") _,
        lateout("rax") ret,
        options(nostack)
    );
    ret
}

unsafe fn sys_exit(code: u64) -> ! {
    asm!(
        "syscall",
        in("rax") 60u64,
        in("rdi") code,
        options(noreturn)
    );
}

#[no_mangle]
#[link_section = ".text.boot"]
pub extern "C" fn _start() -> ! {
    unsafe {
        let msg = b"[user_app.elf] Executando binario ELF64 externo em Ring 3!\n";
        sys_write(1, msg.as_ptr(), msg.len());

        // Testa alocação dinâmica via syscall Linux sys_brk (12)
        let current_brk = sys_brk(0);
        let new_brk = sys_brk(current_brk + 4096);

        if new_brk >= current_brk + 4096 {
            let ptr = current_brk as *mut u64;
            *ptr = 0xCAFE_BABE;
            if *ptr == 0xCAFE_BABE {
                let ok_msg = b"[user_app.elf] sys_brk(+4096) OK! Memoria de heap User-Space funcional.\n";
                sys_write(1, ok_msg.as_ptr(), ok_msg.len());
            }
        }

        sys_exit(0);
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    unsafe { sys_exit(1) }
}
