# Etapa 7 — Benchmark Real: Engine JavaScript ES2023 (`QuickJS`) no TaoOS

**Arquivos principais:**
- `user_js/main.c` e `user_js/build.sh`
- `guest_rust/src/syscall.rs` (`clock_gettime`, `gettimeofday`, `munmap`, `futex`, `rt_sig*`)
- `host/src/main.rs`

---

## 1. O Workload Real

Para validar o **TaoOS** com um binário grande e uma carga de trabalho real, compilamos a engine **QuickJS (ES2023)** estaticamente com `glibc` (`2.198.392 bytes` ≈ **2,1 MB**) e a carregamos em **Ring 3** via nosso ELF64 Loader.

O script JavaScript avaliado dentro da microVM:
1. Inicializa `JSRuntime` + `JSContext`.
2. Cria um array com **2.000 objetos** `{ id, cnpj, valor }`.
3. Soma todos os valores com `.reduce()`.
4. Serializa o resultado com `JSON.stringify()`.

---

## 2. Resultados Observados (KVM `x86_64`)

| Métrica | Valor Medido |
| :--- | :--- |
| **Tamanho do binário ELF64 (`user_js.elf`)** | **2.198.392 bytes (~2,1 MB)** |
| **Tempo interno do JavaScript (`clock_gettime`)** | **2,632 ms** (Init QuickJS + 2.000 objs + JSON) |
| **Tempo Total da MicroVM (Boot + ELF64 + JS + Serial + Exit)** | **13,471 ms** (`13.471 µs`) |

*(Nota: grande parte dos ~13,4 ms inclui a impressão byte a byte dos logs de boot no console serial `COM1`; sem logs seriais verbosos, o boot + carga + JS fica na casa de poucos milissegundos — ordens de grandeza mais rápido que subir um contêiner Docker com Node.js.)*
