# Etapa 5 — ELF64 Loader e `sys_brk` (Carregando Programas Externos)

**Arquivos principais:**
- `user_app/` (programa User-Space compilado separadamente como ELF64 estático)
- `guest_rust/src/elf.rs`
- `guest_rust/src/syscall.rs`
- `guest_rust/src/main.rs`
- `host/src/main.rs`

---

## 1. O que é um arquivo ELF64?

No Linux (e na maioria dos sistemas Unix), executáveis não são binários "crus" (*flat*). Eles usam o formato **ELF (*Executable and Linkable Format*)**, que contém metadados dizendo ao kernel exatamente onde colocar cada parte do programa na memória:
- **ELF Header (`Elf64Ehdr`, 64 bytes)**: Começa com os *magic bytes* `\x7FELF`, confirma arquitetura (`EM_X86_64 = 0x3E`), tipo (`ET_EXEC = 2`), endereço inicial (`e_entry`) e onde fica a tabela de *Program Headers* (`e_phoff`, `e_phnum`).
- **Program Headers (`Elf64Phdr`, 56 bytes cada)**: Descrevem os segmentos do executável. Os segmentos do tipo **`PT_LOAD` (`1`)** são os que devem ser carregados na memória:
  - `p_offset` e `p_filesz`: onde estão os bytes no arquivo (`.text`, `.rodata`, `.data`).
  - `p_vaddr`: endereço virtual de destino na memória.
  - `p_memsz`: tamanho total na memória. Se `p_memsz > p_filesz`, a diferença corresponde à seção **`.bss`** (variáveis globais não-inicializadas), que o kernel **obrigatoriamente zera**!

---

## 2. Como o TaoOS carrega o `user_app` (`elf.rs`)

1. O **Host** lê o arquivo ELF64 compilado (`user_app/target/x86_64-unknown-none/release/user_app`) e o injeta em `0x2000000` (marca dos **32 MB**), gravando seu tamanho em `0x1FFFFF8`.
2. O **TaoOS** chama `elf::load_elf(0x2000000, elf_len)`:
   - Valida `\x7FELF`, 64-bits, `ET_EXEC` e `x86_64`.
   - Verifica se cada segmento `PT_LOAD` está dentro da faixa segura de User-Space (`0x2400000 .. 0x4000000` — **36 MB a 64 MB**), impedindo que um ELF malicioso sobrescreva o kernel!
   - Copia `p_filesz` bytes para `p_vaddr` e zera `p_memsz - p_filesz` bytes da `.bss`.
   - Calcula o `brk_start` alinhando o final do último segmento para cima em múltiplos de 4 KB (`4096` bytes).
3. Por fim, o Kernel configura `set_program_break(loaded.brk_start)` e salta para `loaded.entry` em **Ring 3** via `iretq`.

---

## 3. Heap dinâmico em User-Space: `sys_brk` (Syscall `12`)

Programas reais (como alocadores em C/Rust e o próprio V8 do Node.js) pedem memória dinâmica ao kernel usando **`brk`** (`12`) ou **`mmap`** (`9`).
No `tao_syscall_handler`, implementamos `sys_brk(addr)`:
- Se `addr == 0`, retorna o endereço atual do *program break* (`CURRENT_BRK`).
- Se `addr` estiver dentro dos limites válidos (`brk_start .. BRK_MAX`), avança `CURRENT_BRK` e retorna o novo topo, liberando mais memória de Heap para o processo em Ring 3!
