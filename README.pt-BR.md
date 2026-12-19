# TaoOS

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)
[![Rust](https://img.shields.io/badge/Rust-no__std%20%2B%20KVM-orange.svg)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Linux%20x86__64%20%28KVM%29-lightgrey.svg)](https://www.linux-kvm.org/)

> **[Read in English](README.md)**

**TaoOS** é um **Unikernel bare-metal 64-bits em Rust** combinado com um **orquestrador KVM leve**, projetado para rodar microVMs efêmeras de altíssima densidade com cold start abaixo de 1 milissegundo e ~2 MB de RAM por instância.

Seu primeiro caso de uso de referência é o **TaoWorker**: um runtime efêmero e isolado criado para substituir contêineres Docker pesados em pipelines de processamento não-confiável (como web scraping massivo, parsing de HTML/editais/PDFs e execução de código isolado), eliminando riscos de ReDoS ou corrupção de memória no Host.

---

## Por que o TaoOS existe?

Contêineres tradicionais (Docker/containerd) compartilham o kernel do host e carregam um overhead considerável de user-space, levando normalmente **segundos** para iniciar (cold start) e consumindo **dezenas ou centenas de megabytes** de RAM por tarefa.

O TaoOS segue uma abordagem de virtualização de hardware inspirada no Firecracker / AWS Lambda, reduzida ao mínimo essencial:
- **Sem kernel Linux no guest**: O guest é um binário flat `no_std` em Rust que boota diretamente em Long Mode 64-bits.
- **Sem bootloader (BIOS/UEFI/GRUB)**: O host escreve as tabelas de paginação e a GDT direto na memória física do guest e configura os registradores da `vCPU`.
- **I/O Zero-Copy entre Host e Guest**: Payloads e resultados trafegam diretamente pela RAM física mapeada, usando uma única hypercall `out 0x99` para sinalizar conclusão.
- **Ciclo de vida efêmero**: Acorda, processa o payload, devolve o dado estruturado e faz `munmap` de toda a VM em microssegundos.

### Resultados de Benchmark (50 MicroVMs Simultâneas)

Medido em ambiente Linux/WSL2 (`x86_64` com KVM ativo) subindo 50 microVMs em paralelo via `std::thread`:

| Métrica | TaoOS / TaoWorker (50 VMs) |
| :--- | :--- |
| **Tempo Total Real (Wall-clock, 50 VMs)** | **90.62 ms** |
| **Melhor Caso (Cold Start + Execução)** | **134 µs** |
| **Tempo Médio por VM** | **502 µs** |
| **Pior Caso por VM** | **1,244 µs** |
| **RAM Total Consumida no Host** | **~95 MB** (~2 MB mapeados por VM) |

Você pode comparar diretamente com contêineres Docker na sua máquina usando o script `TaoWorker/benchmark_docker.sh`.

---

## Arquitetura e Decisões Técnicas

### 1. Boot Direto em Long Mode 64-bits (`TaoWorker/host/src/setup64.rs`)
Em vez de passar pelo modo Real 16-bits e por um bootloader tradicional, o orquestrador Host monta um ambiente 64-bits mínimo antes de chamar `vcpu.run()`:
- **Identity Mapping de 2 MB**: Configura `PML4` (`0x1000`), `PDPT` (`0x2000`) e `PD` (`0x3000`) com uma única Huge Page de 2 MB (`0x83`) mapeando o espaço virtual `0x0..0x200000` direto no físico `0x0..0x200000`.
- **GDT Mínima (`0x4000`)**: Define os descritores Null, Code Segment 64-bits (`L=1`) e Data Segment.
- **Registradores Especiais**: Ativa PAE (`CR4 = 0x20`), Long Mode (`EFER = 0x500`) e Paging + Protection (`CR0 = 0x80000001`), apontando `RIP` para `0x10000` e `RSP` para `0x200000`.

### 2. Mapa de Memória Física do Guest (64 MB Totais)

```text
0x0000000 ┌────────────────────────────────────┐
          │ Page Tables (PML4, PDPT, PD) & GDT │  0x1000 - 0x4000
0x0010000 ├────────────────────────────────────┤
          │ Binário Flat do Guest (.text.boot) │  Entrypoint (_start)
0x0100000 ├────────────────────────────────────┤
          │ Buffer de Entrada (Host -> VM)     │  Payload / HTML bruto
0x0180000 ├────────────────────────────────────┤
          │ Buffer de Saída (VM -> Host)       │  JSON estruturado
0x0200000 ├────────────────────────────────────┤  Stack Pointer do Kernel (RSP, cresce p/ baixo)
          │ Heap do Kernel & Espaço ELF User   │  0x0200000 - 0x4000000 (62 MB)
0x4000000 └────────────────────────────────────┘  Mapeado via 32 × Huge Pages de 2 MB
```

### 3. Entrypoint Determinístico (`TaoWorker/guest_rust/linker.ld`)
Como o `rustc` não garante que `_start` fique no byte `0` de um binário flat, a função `_start` usa `#[link_section = ".text.boot"]` e o `linker.ld` força `*(.text.boot)` como a primeira seção em `0x10000`. Em seguida, o `objcopy -O binary` extrai o binário puro (`guest.bin`).

### 4. `BumpAllocator` Efêmero (`TaoWorker/guest_rust/src/main.rs`)
Para habilitar tipos de alto nível (`alloc::string::String`, `Vec`, `format!`) dentro de `#![no_std]` sem a complexidade de um alocador tradicional, o guest implementa um `GlobalAlloc` do tipo **Bump Allocator** entre `0x1A0000..0x1FFFF0`:
- Cada alocação apenas avança um ponteiro `AtomicUsize` respeitando o alinhamento.
- `dealloc` é propositalmente vazio (*no-op*): como a microVM vive por microssegundos e o Host destrói toda a região de 2 MB com `munmap` no `VcpuExit::Hlt`, liberar objetos individuais seria desperdício de ciclos.

### 5. I/O Zero-Copy e Sinalização via Hypercall (`TaoWorker/host/src/main.rs`)
O Host aloca memória anônima compartilhada com `libc::mmap`, copia o `guest.bin` e o payload terminado em `\0` para a RAM do guest e entra no loop `vcpu.run()`. Ao terminar, o guest grava o resultado em `0x180000`, dispara `outb(0x99, 1)` e executa `hlt`. O Host captura `VcpuExit::IoOut(0x99, _)` e lê o JSON direto de `load_addr + 0x180000`.

### 6. Concorrência Lock-Free por Thread
Cada thread worker abre seu próprio descritor `/dev/kvm` (`Kvm::new()`), evitando contenção de locks ao subir dezenas de microVMs simultaneamente.

---

## Estrutura do Repositório

```text
TaoOs/
├── README.md
├── README.pt-BR.md
├── .gitignore
└── TaoWorker/
    ├── host/                  # Orquestrador KVM Host (Rust, kvm-ioctls, kvm-bindings)
    │   └── src/
    │       ├── main.rs        # Mapeamento de memória, injeção de payload, loop da vCPU
    │       └── setup64.rs     # Page Tables, GDT e sregs para Long Mode 64-bits
    ├── guest_rust/            # Unikernel bare-metal 64-bits em Rust (#![no_std])
    │   ├── .cargo/config.toml # Target de cross-compilation (x86_64-unknown-none)
    │   ├── linker.ld          # Força .text.boot em 0x10000
    │   ├── build.sh           # Compila ELF e extrai binário flat target/guest.bin
    │   └── src/main.rs        # BumpAllocator, outb(0x99) e exemplo de parser HTML->JSON
    ├── guest/                 # Guest ASM 16-bits inicial do Milestone 1 (referência)
    └── benchmark_docker.sh    # Script de comparação com 50 contêineres Docker Alpine
```

---

## Pré-requisitos e Como Rodar

### Requisitos
- **Sistema**: Linux `x86_64` com KVM habilitado (ou **Windows WSL2** com `nestedVirtualization=true` no `.wslconfig`).
- **Permissão no `/dev/kvm`**:
  ```bash
  ls -l /dev/kvm
  # Se necessário, adicione seu usuário ao grupo kvm:
  sudo usermod -aG kvm $USER
  ```
- **Toolchain Rust**:
  ```bash
  rustup target add x86_64-unknown-none
  ```
- **Binutils** (`objcopy`, para extrair o binário flat do guest):
  ```bash
  sudo apt update && sudo apt install -y binutils build-essential
  ```

### Compilando e Executando

1. **Compile o Unikernel bare-metal (`guest.bin`)**:
   ```bash
   cd TaoWorker/guest_rust
   ./build.sh
   ```

2. **Compile e execute o orquestrador KVM Host**:
   ```bash
   cd ../host
   cargo run --release
   ```

   O Host irá instanciar as microVMs isoladas, injetar os payloads de HTML sujo e exibir o JSON extraído junto com a latência em microssegundos.

3. *(Opcional)* **Comparar com Docker**:
   ```bash
   cd ..
   ./benchmark_docker.sh
   ```

---

## Roadmap

O TaoOS está sendo construído passo a passo do zero como um projeto experimental de Sistema Operacional bare-metal e VMM em KVM. O objetivo é evoluir de um unikernel 64-bits mínimo até um SO próprio capaz de carregar binários ELF64 externos e runtimes reais (como Node.js e APIs HTTP) nativamente, sem kernel Linux dentro do guest:

- [x] **Milestones 1–5 — Unikernel 64-bits Mínimo & Benchmark**: Boot direto em Long Mode, guest Rust `no_std`, I/O zero-copy (`out 0x99`) e 50 microVMs simultâneas em `90.62 ms`.
- [x] **Etapa 1 — Memória de 64 MB & Console Serial COM1**: Paginação expandida para 32 × Huge Pages de 2 MB (`64 MB`), configuração de `CPUID` na `vCPU` e saída serial `COM1` (`0x3f8`) no Host. ([docs](docs/etapa-01-kvm-64bits-e-com1.md))
- [x] **Etapa 2 — Driver Serial no Guest & Alocador Real**: `serial_println!` via `COM1` e `linked_list_allocator` (16 MB de Heap) com `dealloc` real. ([docs](docs/etapa-02-serial-e-alocador.md))
- [x] **Etapa 3 — IDT 64-bits & Tratamento de Exceções**: Capturar `#DE`, `#UD`, `#DF`, `#GP` e `#PF` (com `CR2`) no serial em vez de causar Triple Fault. ([docs](docs/etapa-03-idt-e-excecoes.md))
- [x] **Etapa 4 — User-Space em Ring 3 & `syscall`/`sysretq`**: MSRs (`STAR`/`LSTAR`/`SFMASK`), GDT com seletores Ring 3 e TSS configurados para rodar programas isolados em Ring 3. ([docs](docs/etapa-04-ring3-e-syscalls.md))
- [x] **Etapa 5 — ELF64 Loader & `sys_brk`**: Carregamento e execução de binários ELF64 externos dentro do TaoOS (`PT_LOAD`, zeragem de `.bss`, `sys_brk`). ([docs](docs/etapa-05-elf64-loader.md))
- [x] **Etapa 6 — Compatibilidade com `libc` (`glibc`)**: Execução de binários C estáticos reais (`printf`, `malloc`/`free`, `exit(0)`) com `auxv`, SSE/XMM (`CR4.OSFXSR`), `arch_prctl` (`FS_BASE`), `mmap`, `fstat`, `uname`, `getrandom` e `exit_group`. ([docs](docs/etapa-06-libc-e-syscalls-linux.md))
- [x] **Etapa 7 — Benchmark Real (`QuickJS` ES2023)**: Execução da engine JavaScript completa de 2,1 MB em Ring 3 (~2,4 ms de execução JS). ([docs](docs/etapa-07-quickjs-benchmark.md))
- [x] **Etapa 8 — Multithreading Preemptivo Real**: `KVM_CREATE_IRQCHIP` + `PIT2` 500 Hz, escalonador Round-Robin com troca de `FS_BASE`, `clone`, `futex` e execução real de `pthread_create`/`pthread_mutex_lock`/`pthread_join`. ([docs](docs/etapa-08-multithreading-preemptivo.md))
- [x] **Etapa 9 — `VirtIO-Net` (MMIO) & TCP/IP (`smoltcp`)**: Driver `VirtIO-MMIO` modular em `0xD000_0000` com Virtqueues RX/TX zero-copy, pilha IPv4 `smoltcp` (`10.0.2.15/24`) e gateway em user-space (`10.0.2.2`) validado com ARP + ICMP Ping. ([docs](docs/etapa-09-virtio-net-e-smoltcp.md))
- [x] **Etapa 10 — Sockets POSIX em User-Space & Servidor HTTP**: Syscalls `socket`/`bind`/`listen`/`accept`/`read`/`write`/`close` expostas para o Ring 3 sobre `smoltcp` + `VirtIO-Net`, servindo uma API HTTP JSON real em C (`user_http.elf`). ([docs](docs/etapa-10-sockets-e-servidor-http.md))

Veja a pasta [`docs/`](docs/README.md) para as anotações técnicas detalhadas de cada etapa.

---

## Licença

Este projeto é distribuído sob a licença **Apache-2.0**. Consulte os termos da [Apache-2.0](https://opensource.org/licenses/Apache-2.0) para mais detalhes.
