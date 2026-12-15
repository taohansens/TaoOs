# Etapa 8 — Multithreading Preemptivo Real (`IRQCHIP`, `PIT`, `clone`, `futex`, `pthreads`)

**Arquivos principais:**
- `host/src/main.rs` (`create_irq_chip`, `create_pit2`)
- `guest_rust/src/timer.rs` (PIC 8259 + PIT 500 Hz)
- `guest_rust/src/sched.rs` (TCB + Escalonador Round-Robin + `clone`/`futex`)
- `guest_rust/src/idt.rs` (`irq_stub_0` no vetor `0x20`)
- `guest_rust/src/syscall.rs` (`CpuContext` unificado + `iretq`)
- `user_threads/main.c` (`pthread_create`, `pthread_mutex_lock`, `pthread_join`)

---

## 1. Interrupções de Hardware no KVM (`IRQCHIP` + `PIT2`)

Para que o escalonador seja **preemptivo** (capaz de interromper uma thread mesmo que ela esteja em um loop de CPU sem chamar syscalls), precisamos de um relógio de hardware gerando interrupções periódicas:
1. No Host, ativamos `vm.create_irq_chip()` e `vm.create_pit2(...)` antes de criar a `vCPU`.
2. No Guest (`timer.rs`), remapeamos o controlador **PIC 8259** para os vetores **`0x20..0x2F`** (evitando colisão com as exceções da CPU `0x00..0x1F`) e programamos o canal 0 do **PIT** para disparar **IRQ0 (vetor `0x20`) a ~500 Hz** (a cada ~2 ms).

---

## 2. `CpuContext` Unificado e Troca de Contexto via `iretq`

Tanto a interrupção de timer (`irq_stub_0`) quanto as syscalls (`syscall_entry`) constroem exatamente a mesma struct `CpuContext` (15 registradores de propósito geral + 5 valores do frame de `iretq`: `rip, cs, rflags, rsp, ss`).

Quando o escalonador (`sched.rs`) decide trocar da Thread A para a Thread B:
1. Salva o `CpuContext` e a MSR **`IA32_FS_BASE`** (TLS) da Thread A.
2. Carrega o `CpuContext` e restaura a **`IA32_FS_BASE`** da Thread B.
3. Executa `pop` dos registradores + `iretq`, retomando a execução da Thread B exatamente de onde ela havia parado em **Ring 3**.

*(Como `IA32_FMASK = 0x200` desabilita interrupções ao entrar em `syscall` e a IDT usa Interrupt Gates `0x8E`, o Kernel nunca é preemptado no meio de uma alocação no Heap ou escrita no serial — a preempção só ocorre quando `cs & 3 == 3`, ou seja, em Ring 3!)*

---

## 3. Syscalls de Threads Linux (`glibc` `pthreads`)

- **`56` (`sys_clone`)**: Cria uma nova thread (`TCB`) compartilhando a memória (`CLONE_VM`), configurando sua stack (`child_stack`), seu TLS próprio (`CLONE_SETTLS`) e `clear_child_tid` (`CLONE_CHILD_CLEARTID`).
- **`202` (`sys_futex`)**: Implementa `FUTEX_WAIT` (bloqueia a thread e chama o escalonador) e `FUTEX_WAKE` (acorda threads bloqueadas), dando suporte real a `pthread_mutex_lock` e `pthread_join`.
- **`60` (`sys_exit`)**: Encerra apenas a thread atual, zera `*clear_child_tid` e acorda o `pthread_join` via `futex_wake`.
- **`24` (`sched_yield`)**, **`186` (`gettid`)** e **`28` (`madvise`)**.
