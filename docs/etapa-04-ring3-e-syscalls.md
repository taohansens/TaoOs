# Etapa 4 — Ring 3 (User-Space), TSS e `syscall` / `sysretq`

**Arquivos principais:**
- `host/src/setup64.rs`
- `guest_rust/src/syscall.rs`
- `guest_rust/src/main.rs`

---

## 1. Anéis de Privilégio (Ring 0 vs Ring 3)

Na arquitetura `x86_64`, existem níveis de privilégio chamados *Rings*:
- **Ring 0 (Kernel-Space)**: Acesso total ao hardware, registradores de controle (`CR0..CR4`), MSRs, `lidt`, `lgdt`, portas I/O (`in`/`out`) e `hlt`.
- **Ring 3 (User-Space)**: Modo restrito onde rodam aplicações normais. Tentar executar `hlt` ou `out` em Ring 3 dispara imediatamente um **General Protection Fault (`#GP`)**. A única forma de um programa em Ring 3 pedir algo ao sistema é via **`syscall`**.

---

## 2. Permissão `User` nas Page Tables (`setup64.rs`)

Mesmo que a CPU esteja em Ring 3, a MMU bloqueia acessos à memória se as tabelas de paginação não tiverem o bit **User/Supervisor (`U/S`, bit 2 = `0x04`)** ligado.
Atualizamos as flags de `0x03`/`0x83` para `0x07`/`0x87` em `PML4`, `PDPT` e `PD` para permitir execução e leitura/escrita em User-Space durante a fase inicial. *(Quando carregarmos binários ELF isolados, restringiremos a faixa do kernel de volta para `Supervisor-only`.)*

---

## 3. GDT com Descritores Ring 3 e TSS (`syscall.rs`)

Para suportar troca de privilégios e `syscall`/`sysretq`, o kernel carrega uma nova **GDT de 7 entradas**:

| Índice | Seletor | Descrição | DPL |
| :--- | :--- | :--- | :--- |
| 0 | `0x00` | Null Descriptor | - |
| 1 | `0x08` | Kernel Code 64-bit | 0 |
| 2 | `0x10` | Kernel Data | 0 |
| 3 | `0x18` (`0x1B` c/ RPL 3) | **User Data** | 3 |
| 4 | `0x20` (`0x23` c/ RPL 3) | **User Code 64-bit** | 3 |
| 5..6 | `0x28` | **TSS (16 bytes)** | 0 |

### Por que `User Data` vem antes de `User Code`?
Uma peculiaridade do hardware `x86_64`: ao executar `sysretq`, a CPU calcula automaticamente:
- `SS = (STAR[63:48] + 8) | 3` → cai no índice 3 (`User Data`)
- `CS = (STAR[63:48] + 16) | 3` → cai no índice 4 (`User Code 64-bit`)

### Por que precisamos do TSS (`ltr 0x28`)?
Se uma exceção (ex.: `#PF`) acontecer enquanto o código está em **Ring 3**, a CPU precisa trocar da stack do usuário para uma stack segura do Kernel antes de empilhar o `ExceptionFrame`. Ela lê esse endereço do campo **`TSS.rsp0`** (`0x200000`). Sem TSS, qualquer exceção em Ring 3 causa *Triple Fault*.

---

## 4. MSRs de `syscall` / `sysretq` e Troca de Stack

Configuramos quatro *Model-Specific Registers* (MSRs):
1. **`IA32_EFER` (`0xC0000080`)**: Liga o bit 0 (**`SCE`** — *System Call Extensions*).
2. **`IA32_STAR` (`0xC0000081`)**: `((0x13) << 48) | ((0x08) << 32)` definindo os seletores de Kernel e User.
3. **`IA32_LSTAR` (`0xC0000082`)**: Endereço da função `syscall_entry`.
4. **`IA32_FMASK` (`0xC0000084`)**: `0x200` (limpa o bit `IF` ao entrar no kernel).

### O detalhe crítico do `syscall_entry`
A instrução `syscall` salva `RIP` em `RCX` e `RFLAGS` em `R11`, mas **não troca o `RSP` automaticamente**!
Por isso, `syscall_entry` em `global_asm!`:
1. Salva o `RSP` do usuário e aponta `RSP` para `KERNEL_SYSCALL_STACK`.
2. Empilha `USER_RSP`, `RCX`, `R11` e os registradores *callee-saved*.
3. Converte os argumentos da ABI de Syscall Linux (`rax`, `rdi`, `rsi`, `rdx`) para a ABI C (`rdi`, `rsi`, `rdx`, `rcx`).
4. Chama `tao_syscall_handler` (implementando `1 = sys_write` e `60 = sys_exit`).
5. Restaura os registradores e retorna ao Ring 3 com `sysretq`.

---

## 5. Como o Kernel entra em Ring 3 (`iretq`)

Para realizar a primeira transição **Ring 0 → Ring 3**, usamos `enter_ring3()` montando manualmente um frame de interrupção na pilha e executando `iretq`:
```text
push 0x1B       ; User SS (0x18 | RPL 3)
push user_rsp   ; Stack de usuário (0x1800000)
push 0x202      ; RFLAGS (IF=1, bit 1=1)
push 0x23       ; User CS (0x20 | RPL 3)
push entry_rip  ; user_space_main
iretq
```
A CPU desempilha esses 5 valores, muda o nível de privilégio atual (`CPL`) para `3` e passa a executar `user_space_main()` isolado em User-Space.
