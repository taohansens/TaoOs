# TaoOS — Diário Técnico de Construção de um Sistema Operacional do Zero

Esta pasta documenta, etapa por etapa, como o **TaoOS** está sendo construído do zero em **Rust bare-metal (`#![no_std]`)** sobre virtualização **KVM (`x86_64`)** — desde a inicialização da CPU em 64-bits até a execução de programas em **Ring 3 (User-Space)** com `syscall`/`sysretq`.

## Índice das Etapas

1. **[Etapa 1 — KVM Host, Long Mode 64-bits (64 MB) e Console Serial COM1](etapa-01-kvm-64bits-e-com1.md)**
   - Como o Linux `/dev/kvm` cria uma VM e uma `vCPU`.
   - Injeção de `CPUID`, GDT inicial e Paginação em 4 níveis (`PML4` → `PDPT` → `PD` com Huge Pages de 2 MB).
   - Como funciona a porta I/O `0x3f8` (`COM1`) via `VMExit`.

2. **[Etapa 2 — Driver Serial no Guest e Alocador de Memória Real](etapa-02-serial-e-alocador.md)**
   - Implementação de `core::fmt::Write` sobre `out dx, al` para `serial_println!`.
   - Diferença entre `BumpAllocator` (efêmero) e `linked_list_allocator` (16 MB de Heap com `dealloc` real).
   - Impacto de `VMExit` por byte na latência do serial.

3. **[Etapa 3 — IDT 64-bits e Captura de Exceções de CPU](etapa-03-idt-e-excecoes.md)**
   - Por que erros sem IDT causam *Triple Fault* (`VcpuExit::Shutdown`).
   - Estrutura de 16 bytes de uma `IdtEntry` e carregamento com `lidt`.
   - Stubs em `global_asm!` sem depender de Rust Nightly e leitura de `CR2` em *Page Faults* (`#PF`).

4. **[Etapa 4 — Ring 3 (User-Space), TSS e `syscall`/`sysretq`](etapa-04-ring3-e-syscalls.md)**
   - Bit `User` (`0x04`) nas Page Tables e proteção de memória.
   - Ordem obrigatória de `User Data` e `User Code` na GDT para o `sysretq` e papel do **TSS** (`rsp0`).
   - Configuração das MSRs (`EFER.SCE`, `STAR`, `LSTAR`, `FMASK`), troca de stack no `syscall_entry` e salto via `iretq`.

5. **[Etapa 5 — ELF64 Loader e `sys_brk` (Programas Externos)](etapa-05-elf64-loader.md)**
   - Anatomia do cabeçalho `Elf64Ehdr` e segmentos `PT_LOAD` (cópia + zeragem de `.bss`).
   - Isolamento de faixa de memória User-Space (`0x2400000..0x4000000`) e implementação da syscall Linux `sys_brk` (`12`).

6. **[Etapa 6 — Compatibilidade com `libc` (C Real com `printf` e `malloc`)](etapa-06-libc-e-syscalls-linux.md)**
   - Stack inicial Linux (`argc`, `argv`, `envp`, `auxv` com `AT_RANDOM` e `AT_PAGESZ`).
   - `arch_prctl` (`MSR_FS_BASE` para TLS), `mmap` anônimo, `writev`, `uname`, `getrandom` (`rdtsc`) e `exit_group`.

7. **[Etapa 7 — Benchmark Real: Engine JavaScript QuickJS (2,1 MB)](etapa-07-quickjs-benchmark.md)**
   - Execução da engine ES2023 completa em Ring 3 (`clock_gettime`, `gettimeofday`, `munmap`, `futex`).
   - Criação e serialização JSON de 2.000 objetos em **2,632 ms** (`13,471 ms` end-to-end com boot e logs).

8. **[Etapa 8 — Multithreading Preemptivo Real (`pthreads`)](etapa-08-multithreading-preemptivo.md)**
   - `KVM_CREATE_IRQCHIP` + `PIT2`, remapeamento do PIC 8259 e Timer 500 Hz (`IRQ0 -> 0x20`).
   - Escalonador Round-Robin com troca de `IA32_FS_BASE`, `clone`, `futex` e validação real com `pthread_create`/`pthread_mutex_lock`/`pthread_join`.

9. **[Etapa 9 — `VirtIO-Net` (MMIO) e Pilha TCP/IP (`smoltcp`)](etapa-09-virtio-net-e-smoltcp.md)**
   - Mapeamento MMIO em `0xD000_0000`, Virtqueues RX/TX Zero-Copy e Gateway User-Space (`10.0.2.2`) sem `tap0`.
   - Driver modular (`feature = "net"`) validado com ARP + ICMP Ping (`10.0.2.15` ↔ `10.0.2.2`).

10. **[Etapa 10 — Sockets POSIX em Ring 3 e Servidor HTTP TCP](etapa-10-sockets-e-servidor-http.md)**
   - Exposição das syscalls `socket`, `bind`, `listen`, `accept`, `read`/`recvfrom`, `write`/`sendto` e `close` sobre `smoltcp`.
   - Servidor HTTP em C (`user_http.elf`) respondendo `HTTP/1.1 200 OK` em JSON via `VirtIO-Net`.

---

## Mapa de Memória Atual (64 MB Totais)

```text
0x0000000 ┌────────────────────────────────────────┐
          │ Page Tables (PML4, PDPT, PD) & GDT     │  0x1000 - 0x4000
0x0010000 ├────────────────────────────────────────┤
          │ Kernel TaoOS (.text.boot / _start)     │  Binário flat (guest.bin)
0x0100000 ├────────────────────────────────────────┤
          │ Buffer de Entrada (Host -> VM)         │  Payload / Tarefa
0x0180000 ├────────────────────────────────────────┤
          │ Buffer de Saída (VM -> Host)           │  Resultado estruturado
0x0200000 ├────────────────────────────────────────┤  Kernel Stack (RSP/TSS.rsp0, cresce p/ baixo)
0x0400000 ├────────────────────────────────────────┤
          │ Kernel Heap (linked_list_allocator)    │  16 MB (0x0400000 - 0x1400000)
0x1400000 ├────────────────────────────────────────┤
          │ User-Space Stack & Futuro ELF64 Loader │  0x1400000 - 0x4000000 (44 MB)
0x4000000 └────────────────────────────────────────┘
```
