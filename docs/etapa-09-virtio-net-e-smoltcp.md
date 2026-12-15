# Etapa 9 — `VirtIO-Net` (MMIO) e Pilha TCP/IP (`smoltcp`)

**Arquivos principais:**
- `host/src/setup64.rs` (Mapeamento MMIO em `0xD000_0000`)
- `host/src/virtio_net.rs` (Controlador VirtIO-MMIO v2 + Gateway User-Space `10.0.2.2`)
- `guest_rust/Cargo.toml` (`feature = "net"` modular com `smoltcp`)
- `guest_rust/src/virtio_net.rs` (Driver `VirtioNetDriver` + Virtqueues RX/TX + ARP/ICMP Ping)

---

## 1. Por que `VirtIO-MMIO` em `0xD000_0000`?

Em vez de emular um barramento PCI completo, microVMs modernas (como o Firecracker) usam **VirtIO-MMIO**:
- Mapeamos o endereço físico `0xD000_0000` na tabela de paginação (`PDPT[3]` → `PD_MMIO[128]`) com flags *Uncacheable* (`0x9B`).
- Como `0xD000_0000` não está na região de RAM registrada no KVM, qualquer `read_volatile`/`write_volatile` do Guest nesse endereço dispara um **`VcpuExit::MmioRead`** ou **`VcpuExit::MmioWrite`** direto para o processo Host em Rust.

---

## 2. Virtqueues (Anéis Zero-Copy RX e TX)

O driver aloca no Heap do Guest duas filas circulares (*Virtqueues*):
- **Fila `0` (RX)**: 16 buffers DMA de 2 KB onde o Host deposita pacotes recebidos.
- **Fila `1` (TX)**: 16 buffers DMA de 2 KB onde o Guest escreve frames Ethernet (precedidos por 12 bytes de `virtio_net_hdr`) e notifica o Host escrevendo `1` no registrador `QueueNotify` (`0x050`).

---

## 3. Pilha TCP/IP Própria (`smoltcp`) e Gateway sem Linux

- O **TaoOS** executa sua própria pilha de rede em Rust `no_std` (`smoltcp`) com IP **`10.0.2.15/24`** e MAC **`52:54:00:12:34:56`**.
- O Host atua como **Switch/Gateway Virtual em User-Space (`10.0.2.2`)**, respondendo ARP e ICMP Echo Reply diretamente pela memória compartilhada da Virtqueue, sem `tap0`, sem `iptables` e sem `sudo`.
- O recurso é **100% modular**: compilando o `guest_rust` com `--no-default-features`, toda a pilha de rede é removida para alvos embarcados offline.
