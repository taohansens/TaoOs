# TaoOS

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](https://opensource.org/licenses/Apache-2.0)
[![Rust](https://img.shields.io/badge/Rust-no__std%20%2B%20KVM-orange.svg)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Linux%20x86__64%20%28KVM%29-lightgrey.svg)](https://www.linux-kvm.org/)

> **[Leia em Português (PT-BR)](README.pt-BR.md)**

**TaoOS** is an experimental **bare-metal 64-bit Rust Unikernel** paired with a **lightweight KVM orchestrator**, built to run ultra-high-density, ephemeral microVMs with sub-millisecond cold starts and ~2 MB of RAM per instance.

Its flagship reference workload is **TaoWorker**: an ephemeral sandboxed runtime designed to replace heavy Docker containers in untrusted data-processing pipelines (such as massive web scraping, HTML/PDF parsing, and untrusted code execution) without ReDoS or memory-corruption risks to the host.

---

## Why TaoOS?

Traditional containers (Docker/containerd) share the host kernel and carry significant user-space overhead, typically taking **seconds** to cold-start and consuming **tens to hundreds of megabytes** of RAM per workload.

TaoOS takes a hardware-virtualization approach inspired by Firecracker / AWS Lambda, stripped down to the bare minimum:
- **No Linux kernel in the guest**: The guest is a flat `no_std` Rust binary booted directly into 64-bit Long Mode.
- **No bootloader (BIOS/UEFI/GRUB)**: The host writes page tables and the GDT straight into guest physical memory and sets `vCPU` registers directly.
- **Zero-copy host–guest I/O**: Payloads and results are exchanged directly through mapped physical RAM, with a single `out 0x99` hypercall to signal completion.
- **Ephemeral lifecycle**: Wake up, process the payload, return structured output, and `munmap` the entire VM in microseconds.

### Benchmark Highlights (50 Concurrent MicroVMs)

Measured on Linux/WSL2 (`x86_64` with KVM enabled) spawning 50 concurrent microVMs via `std::thread`:

| Metric | TaoOS / TaoWorker (50 VMs) |
| :--- | :--- |
| **Total Wall-Clock Time (50 VMs)** | **90.62 ms** |
| **Best-Case Cold Start + Exec** | **134 µs** |
| **Average Time per VM** | **502 µs** |
| **Worst-Case Time per VM** | **1,244 µs** |
| **Total Host RAM Consumed** | **~95 MB** (~2 MB mapped per VM) |

You can compare this directly against Docker containers on your machine using `TaoWorker/benchmark_docker.sh`.

---

## Architecture & Key Design Decisions

### 1. Direct 64-Bit Long Mode Boot (`TaoWorker/host/src/setup64.rs`)
Instead of booting through 16-bit Real Mode and a traditional bootloader, the host orchestrator constructs a minimal 64-bit environment before calling `vcpu.run()`:
- **2 MB Identity-Mapped Paging**: Configures `PML4` (`0x1000`), `PDPT` (`0x2000`), and `PD` (`0x3000`) with a single 2 MB Huge Page (`0x83`) mapping virtual `0x0..0x200000` directly to physical `0x0..0x200000`.
- **Minimal GDT (`0x4000`)**: Sets up Null, 64-bit Code (`L=1`), and Data descriptors.
- **Special Registers**: Enables PAE (`CR4 = 0x20`), Long Mode (`EFER = 0x500`), and Paging + Protection (`CR0 = 0x80000001`), then points `RIP` to `0x10000` and `RSP` to `0x200000`.

### 2. Guest Physical Memory Map (64 MB Total)

```text
0x0000000 ┌────────────────────────────────────┐
          │ Page Tables (PML4, PDPT, PD) & GDT │  0x1000 - 0x4000
0x0010000 ├────────────────────────────────────┤
          │ Guest Flat Binary (.text.boot)     │  Entrypoint (_start)
0x0100000 ├────────────────────────────────────┤
          │ Input Payload Buffer (Host -> VM)  │  Raw task / dirty HTML
0x0180000 ├────────────────────────────────────┤
          │ Output Result Buffer (VM -> Host)  │  Structured JSON result
0x0200000 ├────────────────────────────────────┤  Kernel Stack Pointer (RSP, grows down)
          │ Kernel Heap & ELF User Space       │  0x0200000 - 0x4000000 (62 MB)
0x4000000 └────────────────────────────────────┘  Mapped via 32 × 2 MB Huge Pages
```

### 3. Deterministic Entrypoint (`TaoWorker/guest_rust/linker.ld`)
Because `rustc` does not guarantee that `_start` is placed at byte `0` of a flat binary, `_start` is annotated with `#[link_section = ".text.boot"]` and `linker.ld` forces `*(.text.boot)` to be the very first section at `0x10000`. `objcopy -O binary` then extracts a pure flat binary (`guest.bin`).

### 4. Ephemeral `BumpAllocator` (`TaoWorker/guest_rust/src/main.rs`)
To support high-level Rust types (`alloc::string::String`, `Vec`, `format!`) inside `#![no_std]` without writing a complex general-purpose allocator, the guest implements a `GlobalAlloc` **Bump Allocator** over `0x1A0000..0x1FFFF0`:
- Allocations advance an `AtomicUsize` pointer with proper alignment.
- `dealloc` is an intentional no-op — since the microVM lives for microseconds and the host `munmap`s the entire 2 MB region on `VcpuExit::Hlt`, freeing individual objects is unnecessary overhead.

### 5. Zero-Copy I/O & Hypercall Signaling (`TaoWorker/host/src/main.rs`)
The host maps anonymous shared memory via `libc::mmap`, copies `guest.bin` and the null-terminated input payload into guest RAM, and enters the `vcpu.run()` loop. When the guest finishes processing, it writes the output string to `0x180000`, executes `outb(0x99, 1)`, and halts (`hlt`). The host catches `VcpuExit::IoOut(0x99, _)` and reads the result straight from `load_addr + 0x180000`.

### 6. Lock-Free Per-Thread Concurrency
Each worker thread opens its own `/dev/kvm` file descriptor (`Kvm::new()`), avoiding shared-state contention when spawning dozens of microVMs in parallel.

---

## Repository Structure

```text
TaoOs/
├── README.md
├── README.pt-BR.md
├── .gitignore
└── TaoWorker/
    ├── host/                  # KVM Host Orchestrator (Rust, kvm-ioctls, kvm-bindings)
    │   └── src/
    │       ├── main.rs        # Memory mapping, payload injection, vCPU run loop
    │       └── setup64.rs     # 64-bit Long Mode Page Tables, GDT, and sregs setup
    ├── guest_rust/            # Bare-metal 64-bit Rust Unikernel (#![no_std])
    │   ├── .cargo/config.toml # Cross-compilation target (x86_64-unknown-none)
    │   ├── linker.ld          # Forces .text.boot at 0x10000
    │   ├── build.sh           # Builds ELF and extracts flat target/guest.bin
    │   └── src/main.rs        # BumpAllocator, outb(0x99), and sample HTML->JSON parser
    ├── guest/                 # Early Milestone 1 16-bit ASM guest (historical reference)
    └── benchmark_docker.sh    # Comparison script: 50 Alpine Docker containers
```

---

## Prerequisites & How to Run

### Requirements
- **OS**: Linux `x86_64` with KVM enabled (or **Windows WSL2** with `nestedVirtualization=true` in `.wslconfig`).
- **KVM Access**: `/dev/kvm` must exist and be readable/writable by your user:
  ```bash
  ls -l /dev/kvm
  # If needed, add your user to the kvm group:
  sudo usermod -aG kvm $USER
  ```
- **Rust Toolchain**:
  ```bash
  rustup target add x86_64-unknown-none
  ```
- **Binutils** (`objcopy`, for extracting the flat guest binary):
  ```bash
  sudo apt update && sudo apt install -y binutils build-essential
  ```

### Build & Run

1. **Build the bare-metal Rust guest (`guest.bin`)**:
   ```bash
   cd TaoWorker/guest_rust
   ./build.sh
   ```

2. **Build and run the KVM host orchestrator**:
   ```bash
   cd ../host
   cargo run --release
   ```

   You should see the host spawn isolated microVMs, inject dirty HTML payloads, and print the extracted JSON along with microsecond-level execution latencies.

3. *(Optional)* **Compare against Docker**:
   ```bash
   cd ..
   ./benchmark_docker.sh
   ```

---

## Roadmap

TaoOS is being built step-by-step from scratch as an experimental bare-metal OS & KVM VMM project. The goal is to evolve from a minimal 64-bit unikernel into a standalone OS capable of running external ELF64 binaries and real-world runtimes (such as Node.js / HTTP APIs) natively without a Linux kernel inside the guest:

- [x] **Milestone 1–5 — Minimal 64-bit Unikernel & Benchmark**: Direct Long Mode boot, `no_std` Rust guest, zero-copy shared memory I/O (`out 0x99`), and 50 concurrent microVMs in `90.62 ms`.
- [x] **Step 1 — 64 MB Memory & COM1 Serial Console**: Expanded identity paging to 32 × 2 MB Huge Pages (`64 MB`), added `CPUID` setup on `vCPU`, and implemented `COM1` (`0x3f8`) serial output in the host. ([docs](docs/etapa-01-kvm-64bits-e-com1.md))
- [x] **Step 2 — Guest Serial Driver & Real Heap Allocator**: `serial_println!` over `COM1` and `linked_list_allocator` (16 MB heap) supporting real `dealloc`. ([docs](docs/etapa-02-serial-e-alocador.md))
- [x] **Step 3 — 64-bit IDT & Exception Handling**: Catch `#DE`, `#UD`, `#DF`, `#GP`, and `#PF` (with `CR2`) cleanly over serial instead of triple-faulting. ([docs](docs/etapa-03-idt-e-excecoes.md))
- [x] **Step 4 — Ring 3 User-Space & `syscall`/`sysretq`**: Configured `STAR`/`LSTAR`/`SFMASK` MSRs, GDT Ring 3 selectors, and TSS so user programs run isolated in Ring 3. ([docs](docs/etapa-04-ring3-e-syscalls.md))
- [x] **Step 5 — ELF64 Loader & `sys_brk`**: Loaded and executed external static ELF64 binaries inside TaoOS (`PT_LOAD`, `.bss` zeroing, `sys_brk`). ([docs](docs/etapa-05-elf64-loader.md))
- [x] **Step 6 — Linux `libc` (`glibc`) Compatibility**: Running real static C binaries (`printf`, `malloc`/`free`, `exit(0)`) with `auxv`, SSE/XMM (`CR4.OSFXSR`), `arch_prctl` (`FS_BASE`), `mmap`, `fstat`, `uname`, `getrandom`, and `exit_group`. ([docs](docs/etapa-06-libc-e-syscalls-linux.md))
- [x] **Step 7 — Real-World Benchmark (`QuickJS` ES2023)**: Running a 2.1 MB static JavaScript engine in Ring 3 (~2.4 ms JS execution). ([docs](docs/etapa-07-quickjs-benchmark.md))
- [x] **Step 8 — Real Preemptive Multithreading**: `KVM_CREATE_IRQCHIP` + `PIT2` 500 Hz timer, Round-Robin scheduler with per-thread `FS_BASE`, `clone`, `futex`, and real C `pthread_create`/`pthread_mutex_lock`/`pthread_join`. ([docs](docs/etapa-08-multithreading-preemptivo.md))
- [x] **Step 9 — VirtIO-Net (MMIO) & TCP/IP (`smoltcp`)**: Modular `VirtIO-MMIO` driver at `0xD000_0000` with zero-copy RX/TX Virtqueues, `smoltcp` IPv4 stack (`10.0.2.15/24`), and user-space gateway (`10.0.2.2`) validated with ARP + ICMP Ping. ([docs](docs/etapa-09-virtio-net-e-smoltcp.md))
- [x] **Step 10 — User-Space POSIX Sockets & HTTP Server**: Exposed `socket`/`bind`/`listen`/`accept`/`read`/`write`/`close` syscalls to Ring 3 over `smoltcp` + `VirtIO-Net`, serving a real C HTTP JSON API (`user_http.elf`). ([docs](docs/etapa-10-sockets-e-servidor-http.md))

See [`docs/`](docs/README.md) for detailed technical notes on each step.

---

## License

This project is licensed under the **Apache-2.0 License**. See the [Apache-2.0](https://opensource.org/licenses/Apache-2.0) terms for details.
