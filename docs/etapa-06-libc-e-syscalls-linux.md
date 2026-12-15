# Etapa 6 — Compatibilidade com `libc` (Programa C Real com `printf` e `malloc`)

**Arquivos principais:**
- `user_c/main.c` e `user_c/build.sh`
- `guest_rust/src/main.rs` (`setup_linux_user_stack`)
- `guest_rust/src/syscall.rs` (`arch_prctl`, `mmap`, `writev`, `uname`, `getrandom`, `ioctl`, `exit_group`)

---

## 1. O que a `glibc` exige antes de chamar `main()`?

Quando você compila um simples `printf("Olá\n")` em C (`gcc -static`), o binário **não começa na sua função `main()`**. Ele começa no `_start` da `glibc` (`__libc_start_main`), que prepara todo o ambiente POSIX antes de chamar o seu código:

### A. Layout Inicial da Stack Linux (`setup_linux_user_stack`)
A `glibc` espera encontrar no topo da stack (`RSP`) uma estrutura exata definida pela ABI System V AMD64:
```text
[RSP + 0]  = argc (1)
[RSP + 8]  = argv[0] ("taoos-app\0")
[RSP + 16] = NULL
[RSP + 24] = envp (NULL)
[RSP + 32] = auxv: AT_PAGESZ (6) -> 4096
[RSP + 48] = auxv: AT_RANDOM (25) -> ponteiro para 16 bytes aleatórios (canary)
[RSP + 64] = auxv: AT_NULL (0) -> 0
```
Sem `AT_RANDOM` e `argc`/`argv`, a `glibc` falha imediatamente ao inicializar a proteção de stack (*stack canary*).

### B. Thread-Local Storage (`sys_arch_prctl` = `158` + `MSR_FS_BASE`)
A `glibc` guarda variáveis globais por thread (como `errno`) usando o registrador de segmento **`FS`**. Em `x86_64`, ela chama `arch_prctl(ARCH_SET_FS, addr)` (`0x1002`), e o kernel grava esse endereço na MSR **`IA32_FS_BASE` (`0xC0000100`)**.

### C. Syscalls de Inicialização e I/O
Implementamos no `tao_syscall_handler`:
- **`9` (`sys_mmap`)**: Aloca páginas anônimas zeradas na faixa `0x3000000..0x3F00000` (48–63 MB), usadas pelo `malloc()` para blocos grandes e arenas da `glibc`.
- **`16` (`sys_ioctl`)**: Retorna `-ENOTTY` (`-25`) para que `printf` saiba que o `COM1` não é um terminal interativo e faça buffering limpo.
- **`20` (`sys_writev`)**: Escreve múltiplos buffers (*scatter-gather I/O*) usados pelo `printf`.
- **`63` (`sys_uname`)**: Informa versão `"6.8.0-taoos"` e arquitetura `"x86_64"` (a `glibc` recusa kernels com versão menor que `3.2.0`).
- **`218` (`sys_set_tid_address`)**, **`273` (`sys_set_robust_list`)**, **`318` (`sys_getrandom` via `rdtsc`)**, **`334` (`sys_rseq` → `-ENOSYS`)** e **`231` (`sys_exit_group`)**.

### D. Lições Reais de Hardware e ABI Descobertas na Prática
1. **SSE/XMM obrigatório (`CR4.OSFXSR` e `CR0.MP` em `setup64.rs`)**: A `glibc` compilada com `-O2` usa instruções SSE logo no startup; sem `CR4 = 0x620` (`OSFXSR | OSXMMEXCPT`) e `CR0 = 0x80000033`, a CPU dispara `#UD` (*Invalid Opcode*).
2. **Preservação de Registradores na Syscall (`syscall_entry`)**: A ABI de syscall do Linux só permite alterar `RAX`, `RCX` e `R11`. Salvar e restaurar `RDI`, `RSI`, `RDX`, `R8`, `R9` e `R10` na stack do kernel evita corromper registradores da `glibc`.
3. **`RDX = 0` no `enter_ring3` (`rtld_fini`)**: Na ABI ELF `x86_64`, `_start` lê `RDX` como o ponteiro `rtld_fini`. Zerar `RDX` (`xor rdx, rdx`) antes do `iretq` garante que `__run_exit_handlers` encerre o processo com `exit(0)` limpo.

