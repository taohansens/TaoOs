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

### 2. Guest Physical Memory Map (2 MB Total)

```text
0x000000 ┌────────────────────────────────────┐
         │ Page Tables (PML4, PDPT, PD) & GDT │  0x1000 - 0x4000
0x010000 ├────────────────────────────────────┤
         │ Guest Flat Binary (.text.boot)     │  Entrypoint (_start)
0x100000 ├────────────────────────────────────┤
         │ Input Payload Buffer (Host -> VM)  │  Raw task / dirty HTML
0x180000 ├────────────────────────────────────┤
         │ Output Result Buffer (VM -> Host)  │  Structured JSON result
0x1A0000 ├────────────────────────────────────┤
         │ Bump Allocator Heap (~384 KB)      │  0x1A0000 - 0x1FFFF0
0x200000 └────────────────────────────────────┘  Stack Pointer (RSP, grows down)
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

## Roadmap & Help Wanted

TaoOS is in its early experimental stage, and **contributions from the open-source community are very welcome!** Here are the main areas we want to evolve next:

- [ ] **VirtIO-Net Support**: Implement a minimal VirtIO network ring buffer (`virtio-net`) in the host and guest so microVMs can fetch URLs or communicate over the network directly without host proxying.
- [ ] **VirtIO-Blk & VirtIO-Vsock**: Add block-device and socket streaming support for larger payloads, stateful workloads, and bidirectional host–guest streams.
- [ ] **Advanced Memory Allocator**: Replace or complement the ephemeral `BumpAllocator` with a linked-list or slab allocator (e.g., `linked_list_allocator`) for longer-lived unikernel workloads that need real `dealloc`.
- [ ] **Security Hardening & Watchdog**:
  - Host-side `vCPU` execution timeout / watchdog thread to kill hung or infinite-looping guests (e.g., untrusted code sandboxing).
  - `seccomp` / `landlock` filtering on the host VMM process.
  - Configurable guest memory limits and guard pages.
- [ ] **Multi-Architecture Support (`aarch64`)**: Add ARM64 KVM setup alongside `x86_64` for ARM servers and Apple Silicon Linux VMs.

### How to Contribute
1. Fork the repository and create a feature branch (`git checkout -b feat/virtio-net`).
2. Keep changes focused and test against `/dev/kvm` before opening a Pull Request.
3. Open an **Issue** if you'd like to discuss architecture, VirtIO ring design, or claim one of the roadmap items above!

---

## License

This project is licensed under the **Apache-2.0 License**. See the [Apache-2.0](https://opensource.org/licenses/Apache-2.0) terms for details.
