# Etapa 1 — KVM Host, Long Mode 64-bits (64 MB) e Console Serial `COM1`

**Arquivos principais:**
- `host/src/main.rs`
- `host/src/setup64.rs`

---

## 1. O papel do Host (VMM) sobre o `/dev/kvm`

Um sistema operacional comum depende da BIOS/UEFI e de um bootloader (como GRUB) para sair do modo 16-bits (*Real Mode*), ativar o modo protegido e configurar a paginação antes de entrar em 64-bits (*Long Mode*).

No **TaoOS**, o processo Host em Rust atua como uma placa-mãe virtual usando a API do kernel Linux (`/dev/kvm` via `kvm-ioctls`):
1. **`Kvm::new()` + `create_vm()`**: Abre o hipervisor KVM no kernel Linux e cria uma máquina virtual isolada.
2. **`libc::mmap(..., MAP_ANONYMOUS | MAP_SHARED | MAP_NORESERVE)`**: Aloca 64 MB (`0x4000000` bytes) de memória virtual no Host que será a RAM física da VM.
   - A flag `MAP_NORESERVE` garante *overcommit* eficiente: o Linux só aloca páginas físicas reais quando a VM efetivamente lê ou escreve nelas.
3. **`vm.set_user_memory_region(...)`**: Registra esse bloco de 64 MB no slot `0` da VM a partir do endereço físico `0x0`.
4. **`vm.create_vcpu(0)`**: Cria uma CPU virtual (`vCPU`).

---

## 2. Por que precisamos injetar o `CPUID`?

Logo após `create_vcpu(0)`, chamamos:
```rust
let cpuid = kvm.get_supported_cpuid(kvm_bindings::KVM_MAX_CPUID_ENTRIES).unwrap();
vcpu.set_cpuid2(&cpuid).unwrap();
```
Em kernels Linux mais recentes, o KVM valida os bits de recursos da `vCPU` antes de aceitar alterações em registradores de controle (`KVM_SET_SREGS`). Sem `set_cpuid2`, a `vCPU` não anuncia suporte a `PAE` nem a `Long Mode` (`LM`), e o KVM recusa ativar o modo 64-bits com `EINVAL` (`Error(22)`).

---

## 3. Como funciona a Paginação 64-bits (`setup64.rs`)

No modo 64-bits (`IA-32e`), a MMU exige paginação ativa usando tabelas hierárquicas. Para manter simples e rápido, configuramos **Identity Mapping** (endereço virtual `==` endereço físico) de **64 MB** usando **Huge Pages de 2 MB**:

- **`PML4` em `0x1000`**: `PML4[0] = 0x2003` (aponta para a `PDPT` em `0x2000`; bits `0x3` = *Present | Read/Write*).
- **`PDPT` em `0x2000`**: `PDPT[0] = 0x3003` (aponta para a `PD` em `0x3000`).
- **`PD` em `0x3000`**: Loop de `0..32` preenchendo 32 entradas:
  ```rust
  *pd.add(i) = ((i as u64) * 0x200000) | 0x83;
  ```
  O bit `0x80` (*Page Size / PS*) diz à CPU que cada entrada da `PD` mapeia diretamente uma página contígua de **2 MB** (`0x200000` bytes), dispensando a 4ª tabela (`PT`). `32 × 2 MB = 64 MB`.

Em seguida, configuramos os registradores especiais (`sregs`):
- `CR3 = 0x1000` (endereço base da `PML4`)
- `CR4 = 0x20` (ativa `PAE` — *Physical Address Extension*)
- `EFER = 0x500` (ativa `LME` — *Long Mode Enable* e `LMA` — *Long Mode Active*)
- `CR0 = 0x80000001` (ativa `PG` — *Paging* e `PE` — *Protection Enable*)
- `RIP = 0x10000` (onde o `guest.bin` foi copiado) e `RSP = 0x200000` (topo da stack do kernel).

---

## 4. Porta Serial `COM1` (`0x3f8`) e `VMExit`

Quando o Guest executa a instrução privilegiada `out dx, al` com `dx = 0x3f8` (endereço padrão da porta serial `COM1` em hardware x86), o processador interrompe a execução da VM e devolve o controle ao Host (**`VMExit`**):
- O loop `vcpu.run()` recebe `VcpuExit::IoOut(0x3f8, data)`.
- O Host escreve `data` no `stdout` e faz `flush()`.
- Ao final da tarefa, o Guest dispara `out 0x99, 1` (`VcpuExit::IoOut(0x99, _)`) e executa `hlt` (`VcpuExit::Hlt`), encerrando a VM.
