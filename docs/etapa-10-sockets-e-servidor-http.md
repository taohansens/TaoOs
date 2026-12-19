# Etapa 10 — Sockets POSIX em User-Space e Servidor HTTP TCP em Ring 3

**Arquivos principais:**
- `guest_rust/src/virtio_net.rs` (`NET_STATE`, tabela de sockets `fd >= 3`, `sock_socket`/`bind`/`listen`/`accept`/`recv`/`send`/`close`)
- `guest_rust/src/syscall.rs` (Syscalls Linux `0`, `1`, `3`, `41`, `43`, `44`, `45`, `49`, `50`, `54`)
- `host/src/virtio_net.rs` (Cliente TCP/HTTP em User-Space falando com `10.0.2.15:80`)
- `user_http/main.c` (Servidor HTTP padrão em C usando `<sys/socket.h>`)

---

## 1. Como um `socket()` em Ring 3 chega até o `VirtIO-Net`?

No Linux, todo socket aberto por um programa é apenas um **File Descriptor (`fd`)**:
- `fd = 0, 1, 2`: `stdin`, `stdout` e `stderr` (direcionados ao `COM1`).
- `fd >= 3`: Sockets TCP gerenciados pelo **TaoOS** sobre `smoltcp::socket::tcp::Socket`.

Quando o programa `user_http.elf` em Ring 3 executa código C POSIX padrão:
1. **`socket(AF_INET, SOCK_STREAM, 0)` (syscall `41`)** → aloca um `tcp::Socket` na `SocketSet` do `smoltcp` e retorna `fd = 3`.
2. **`bind(fd, &addr)` (syscall `49`)** → lê a porta `sin_port` (*big-endian*) da `struct sockaddr_in`.
3. **`listen(fd, 4)` (syscall `50`)** → coloca o socket `smoltcp` em estado `Listen(80)`.
4. **`accept(fd, ...)` (syscall `43`)** → faz polling na fila `VirtIO-Net` até completar o **3-way handshake TCP (`SYN` → `SYN+ACK` → `ACK`)** com o Host.
5. **`read(cli)` / `write(cli)` (syscalls `0` e `1`)** → leem a requisição `GET /api/status HTTP/1.1` e enviam `HTTP/1.1 200 OK` com JSON diretamente pela Virtqueue TX!
6. **`close(cli)` (syscall `3`)** → fecha o socket enviando `FIN` TCP.

---

## 2. Benchmark Real Observado (`user_http.elf` + `VirtIO-Net` TCP)

| Cenário | Resultado Medido |
| :--- | :--- |
| **1 MicroVM (com logs seriais COM1)** | **10,45 ms** (`10.455 µs`) |
| **500 MicroVMs simultâneas (`500 / 500`)** | **2.042,76 ms** (~2,04 s wall-clock) |
| **Throughput (500 VMs)** | **245 VMs/segundo** |
| **Melhor Caso / Média / Pior Caso (500 VMs)** | **50,5 ms / 500,6 ms / 653,4 ms** |

