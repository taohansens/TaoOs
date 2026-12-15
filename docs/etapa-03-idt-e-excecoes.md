# Etapa 3 — IDT 64-bits e Captura de Exceções de CPU

**Arquivos principais:**
- `guest_rust/src/idt.rs`
- `guest_rust/src/main.rs`

---

## 1. Por que precisamos da IDT?

Quando a CPU encontra um erro grave — como acessar um endereço de memória não mapeado (**Page Fault `#PF`**), dividir por zero (**`#DE`**) ou executar uma instrução inválida (**`#UD`**) — ela consulta a **IDT (*Interrupt Descriptor Table*)** para saber qual função do Kernel tratará o erro.

Sem uma IDT carregada:
1. Ocorre a exceção inicial (ex.: `#PF`).
2. A CPU tenta ler a IDT e falha → gera um **Double Fault (`#DF`, vetor 8)**.
3. A CPU tenta chamar o vetor 8 na IDT e falha novamente → gera um **Triple Fault**.
4. O processador reinicia/desliga imediatamente (`VcpuExit::Shutdown` no KVM), sem deixar pista alguma do erro.

---

## 2. Estrutura de uma `IdtEntry` em 64-bits

A tabela possui **256 entradas**, cada uma com **16 bytes** (`#[repr(C, packed)]`):
- `offset_low` (`u16`), `offset_mid` (`u16`), `offset_high` (`u32`): endereço de 64-bits da função *handler*.
- `selector` (`u16`): `0x08` (índice 1 da GDT — *Kernel Code Segment 64-bit*).
- `type_attr` (`u8`): `0x8E` (*Present = 1*, *DPL = 00*, *Interrupt Gate = 0xE* — desabilita interrupções mascaráveis ao entrar).
- `ist` (`u8`) e `zero` (`u32`): zerados.

Registramos a tabela na CPU com a instrução `lidt` apontando para um `IdtDescriptor` (`limit` + `base`).

---

## 3. Stubs em `global_asm!` (100% Rust Stable)

Em `x86_64`, quando uma exceção acontece, a CPU empilha automaticamente o contexto na stack:
- **Sem Error Code** (`#DE` vetor 0, `#UD` vetor 6): empilha `SS, RSP, RFLAGS, CS, RIP`.
- **Com Error Code** (`#DF` vetor 8, `#GP` vetor 13, `#PF` vetor 14): empilha `SS, RSP, RFLAGS, CS, RIP, ErrorCode`.

Para não depender da feature instável `abi_x86_interrupt` (Rust Nightly), escrevemos *stubs* mínimos em `global_asm!`:
- Nos vetores sem *error code*, o stub faz `push 0` para igualar o layout da pilha.
- Empilha o número do vetor e salta para `isr_common`.
- `isr_common` passa `rdi = rsp` (apontando para a struct `ExceptionFrame`), alinha a stack em 16 bytes (`and rsp, -16` conforme ABI System V) e chama `tao_exception_handler`.

No caso de **Page Fault (`#PF`, vetor 14)**, o handler lê também o registrador **`CR2`**, que contém exatamente o endereço virtual que causou a falha de página.
