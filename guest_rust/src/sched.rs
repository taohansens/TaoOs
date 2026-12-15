use alloc::vec::Vec;
use core::arch::asm;

const IA32_FS_BASE: u32 = 0xC000_0100;

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct CpuContext {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rcx: u64,
    pub rax: u64,
    // Frame de hardware do iretq
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum ThreadState {
    Ready,
    Running,
    BlockedFutex(u64),
    Exited,
}

pub struct Thread {
    pub tid: u64,
    pub state: ThreadState,
    pub ctx: CpuContext,
    pub fs_base: u64,
    pub clear_child_tid: u64,
}

struct Scheduler {
    threads: Vec<Thread>,
    current_idx: usize,
    next_tid: u64,
}

static mut SCHED: Option<Scheduler> = None;

#[inline]
unsafe fn sched_opt_mut() -> &'static mut Option<Scheduler> {
    &mut *core::ptr::addr_of_mut!(SCHED)
}

#[inline]
unsafe fn sched_mut() -> &'static mut Scheduler {
    sched_opt_mut().as_mut().unwrap()
}

#[inline]
unsafe fn sched_ref() -> &'static Scheduler {
    (&*core::ptr::addr_of!(SCHED)).as_ref().unwrap()
}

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

pub fn init(entry_rip: u64, user_rsp: u64) {
    let mut main_ctx = CpuContext::default();
    main_ctx.rip = entry_rip;
    main_ctx.cs = 0x23;
    main_ctx.rflags = 0x202;
    main_ctx.rsp = user_rsp;
    main_ctx.ss = 0x1B;

    let mut threads = Vec::new();
    threads.push(Thread {
        tid: 1,
        state: ThreadState::Running,
        ctx: main_ctx,
        fs_base: 0,
        clear_child_tid: 0,
    });

    unsafe {
        *sched_opt_mut() = Some(Scheduler {
            threads,
            current_idx: 0,
            next_tid: 2,
        });
    }
}

pub fn current_tid() -> u64 {
    unsafe {
        let sched = sched_ref();
        sched.threads[sched.current_idx].tid
    }
}

pub fn set_current_fs_base(fs_base: u64) {
    unsafe {
        let sched = sched_mut();
        sched.threads[sched.current_idx].fs_base = fs_base;
        wrmsr(IA32_FS_BASE, fs_base);
    }
}

pub fn current_fs_base() -> u64 {
    unsafe { rdmsr(IA32_FS_BASE) }
}

/// Escolhe a próxima thread Ready em Round-Robin e realiza a troca de contexto em `*ctx`
fn switch_to_next(ctx: &mut CpuContext, new_state_for_current: ThreadState) -> bool {
    unsafe {
        let sched = sched_mut();
        let cur = sched.current_idx;
        sched.threads[cur].ctx = *ctx;
        sched.threads[cur].fs_base = rdmsr(IA32_FS_BASE);
        sched.threads[cur].state = new_state_for_current;

        let n = sched.threads.len();
        for offset in 1..=n {
            let idx = (cur + offset) % n;
            if sched.threads[idx].state == ThreadState::Ready {
                sched.current_idx = idx;
                sched.threads[idx].state = ThreadState::Running;
                *ctx = sched.threads[idx].ctx;
                wrmsr(IA32_FS_BASE, sched.threads[idx].fs_base);
                return true;
            }
        }

        // Nenhuma outra thread Ready: se a atual ainda puder rodar, continua nela
        if new_state_for_current == ThreadState::Ready {
            sched.threads[cur].state = ThreadState::Running;
            return true;
        }
        false
    }
}

/// Chamado a cada tick do Timer PIT (IRQ0) quando estávamos em Ring 3
pub fn on_timer_tick(ctx: &mut CpuContext) {
    unsafe {
        if (&*core::ptr::addr_of!(SCHED)).is_none() {
            return;
        }
    }
    if (ctx.cs & 3) == 3 {
        switch_to_next(ctx, ThreadState::Ready);
    }
}

pub fn sys_sched_yield(ctx: &mut CpuContext) {
    ctx.rax = 0;
    switch_to_next(ctx, ThreadState::Ready);
}

pub fn sys_clone(ctx: &mut CpuContext) -> u64 {
    const CLONE_VM: u64 = 0x0000_0100;
    const CLONE_SETTLS: u64 = 0x0008_0000;
    const CLONE_PARENT_SETTID: u64 = 0x0010_0000;
    const CLONE_CHILD_CLEARTID: u64 = 0x0020_0000;
    const CLONE_CHILD_SETTID: u64 = 0x0100_0000;

    let flags = ctx.rdi;
    let child_stack = ctx.rsi;
    let parent_tidptr = ctx.rdx;
    let child_tidptr = ctx.r10;
    let tls = ctx.r8;

    if (flags & CLONE_VM) == 0 || child_stack == 0 {
        return (-22i64) as u64; // -EINVAL
    }

    unsafe {
        let sched = sched_mut();
        let tid = sched.next_tid;
        sched.next_tid += 1;

        let mut child_ctx = *ctx;
        child_ctx.rax = 0; // Filho retorna 0 do clone()
        child_ctx.rsp = child_stack;

        let fs_base = if (flags & CLONE_SETTLS) != 0 {
            tls
        } else {
            rdmsr(IA32_FS_BASE)
        };

        if (flags & CLONE_PARENT_SETTID) != 0 && parent_tidptr != 0 {
            *(parent_tidptr as *mut u32) = tid as u32;
        }
        if (flags & CLONE_CHILD_SETTID) != 0 && child_tidptr != 0 {
            *(child_tidptr as *mut u32) = tid as u32;
        }
        let clear_tid = if (flags & CLONE_CHILD_CLEARTID) != 0 {
            child_tidptr
        } else {
            0
        };

        sched.threads.push(Thread {
            tid,
            state: ThreadState::Ready,
            ctx: child_ctx,
            fs_base,
            clear_child_tid: clear_tid,
        });

        tid
    }
}

pub fn futex_wake(uaddr: u64, max_wake: usize) -> u64 {
    let mut woken = 0usize;
    unsafe {
        let sched = sched_mut();
        for t in sched.threads.iter_mut() {
            if t.state == ThreadState::BlockedFutex(uaddr) {
                t.state = ThreadState::Ready;
                woken += 1;
                if woken >= max_wake {
                    break;
                }
            }
        }
    }
    woken as u64
}

pub fn sys_futex(ctx: &mut CpuContext) {
    let uaddr = ctx.rdi;
    let op = ctx.rsi & 0x7F; // Ignora FUTEX_PRIVATE_FLAG (128)
    let val = ctx.rdx as u32;

    const FUTEX_WAIT: u64 = 0;
    const FUTEX_WAKE: u64 = 1;

    match op {
        FUTEX_WAIT => {
            let cur_val = unsafe { core::ptr::read_volatile(uaddr as *const u32) };
            if cur_val != val {
                ctx.rax = (-11i64) as u64; // -EAGAIN
                return;
            }
            ctx.rax = 0;
            if !switch_to_next(ctx, ThreadState::BlockedFutex(uaddr)) {
                // Deadlock: nenhuma outra thread pronta; acorda para evitar trava eterna
                unsafe {
                    let sched = sched_mut();
                    let cur = sched.current_idx;
                    sched.threads[cur].state = ThreadState::Running;
                }
            }
        }
        FUTEX_WAKE => {
            ctx.rax = futex_wake(uaddr, val as usize);
        }
        _ => {
            ctx.rax = 0;
        }
    }
}

/// Encerra a thread atual; retorna `true` se todas as threads acabaram (hora de desligar a VM)
pub fn sys_exit_thread(ctx: &mut CpuContext) -> bool {
    unsafe {
        let sched = sched_mut();
        let cur = sched.current_idx;
        let clear_tid = sched.threads[cur].clear_child_tid;
        if clear_tid != 0 {
            core::ptr::write_volatile(clear_tid as *mut u32, 0);
            futex_wake(clear_tid, 1);
        }
    }
    !switch_to_next(ctx, ThreadState::Exited)
}
