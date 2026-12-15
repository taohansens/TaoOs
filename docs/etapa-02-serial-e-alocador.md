# Etapa 2 — Driver Serial no Guest e Alocador de Memória Real

**Arquivos principais:**
- `guest_rust/Cargo.toml`
- `guest_rust/src/serial.rs`
- `guest_rust/src/allocator.rs`
- `guest_rust/src/main.rs`

---

## 1. Driver Serial `COM1` (`serial.rs`)

Em um ambiente `#![no_std]`, não existe `println!` porque não há sistema operacional subjacente nem `stdout`. Porém, a biblioteca `core` do Rust fornece a infraestrutura de formatação (`core::fmt::Write` e `format_args!`).

Implementamos a struct `SerialPort` que implementa `core::fmt::Write`:
- Para cada byte da string formatada, executa `out dx, al` na porta `0x3f8`.
- As macros `serial_print!` e `serial_println!` delegam para `SerialPort::write_fmt`, permitindo imprimir tipos complexos, hexadecimais (`0x{:x}`) e structs via `{:?}`.
- Até o `#[panic_handler]` passa a imprimir o motivo e a linha exata do pânico no terminal do Host antes de executar `hlt`.

### Observação sobre Performance (`VMExit`)
Cada chamada a `outb(0x3f8, byte)` gera uma transição **Guest → Host (`VMExit`)** e um `stdout.flush()`. Na prática, imprimir logs de boot via `COM1` adiciona alguns milissegundos à latência total (ex.: de `~185 µs` sem logs para `~4.4 ms` com logs detalhados). Em produção, o canal serial fica restrito a boot/erros críticos e os dados trafegam via memória compartilhada zero-copy.

---

## 2. De `BumpAllocator` para `linked_list_allocator` (`allocator.rs`)

Para usar `alloc` (`String`, `Vec`, `Box`), o Rust exige um `#[global_allocator]` que implemente a trait `GlobalAlloc` (`alloc` e `dealloc`).

| Característica | `BumpAllocator` (Anterior) | `linked_list_allocator` (Atual) |
| :--- | :--- | :--- |
| **Tamanho do Heap** | ~384 KB (`0x1A0000..0x1FFFF0`) | **16 MB** (`0x400000..0x1400000`) |
| **`dealloc()`** | Não-operação (nunca libera) | **Real**: devolve o bloco para a lista encadeada de blocos livres |
| **Uso ideal** | Micro-tarefas de milissegundos | Kernel real, carregamento de arquivos ELF e processos contínuos |

O `LockedHeap` do crate `linked_list_allocator` armazena os metadados (tamanho e ponteiro para o próximo bloco livre) **dentro dos próprios espaços livres da RAM**, sem precisar de memória auxiliar externa.
