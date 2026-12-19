/// Dispositivo VirtIO-Net MMIO (VirtIO v2) no Host, operando Zero-Copy na RAM do Guest.
/// Endereço físico MMIO: 0xD000_0000 .. 0xD000_1000.
pub const VIRTIO_MMIO_BASE: u64 = 0xD000_0000;
pub const VIRTIO_MMIO_SIZE: u64 = 0x1000;

const VIRTIO_NET_HDR_SIZE: usize = 12;

#[repr(C)]
#[derive(Copy, Clone)]
struct VirtqDesc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[derive(Default)]
struct QueueState {
    num: u16,
    ready: bool,
    desc_addr: u64,
    avail_addr: u64,
    used_addr: u64,
    last_avail_idx: u16,
}

#[derive(PartialEq, Eq)]
enum TcpClientState {
    Idle,
    SynSent,
    Established,
    Done,
}

pub struct VirtioNetHost {
    device_features_sel: u32,
    driver_features_sel: u32,
    queue_sel: u32,
    status: u32,
    interrupt_status: u32,
    queues: [QueueState; 2], // 0 = RX, 1 = TX
    mac: [u8; 6],
    /// Buffer de resposta (frames Ethernet completos sem cabeçalho VirtIO) prontos para injetar na fila RX
    pending_rx: std::collections::VecDeque<Vec<u8>>,
    tcp_state: TcpClientState,
    tcp_seq: u32,
    tcp_ack: u32,
    guest_listening: bool,
    pub quiet: bool,
    pub tx_packets: usize,
    pub rx_packets: usize,
}

impl VirtioNetHost {
    pub fn new(quiet: bool) -> Self {
        Self {
            device_features_sel: 0,
            driver_features_sel: 0,
            queue_sel: 0,
            status: 0,
            interrupt_status: 0,
            queues: [QueueState::default(), QueueState::default()],
            mac: [0x52, 0x54, 0x00, 0x12, 0x34, 0x56],
            pending_rx: std::collections::VecDeque::new(),
            tcp_state: TcpClientState::Idle,
            tcp_seq: 0x1000_0001,
            tcp_ack: 0,
            guest_listening: false,
            quiet,
            tx_packets: 0,
            rx_packets: 0,
        }
    }

    #[allow(dead_code)]
    pub fn enqueue_rx_frame(&mut self, frame: Vec<u8>) {
        self.pending_rx.push_back(frame);
    }

    pub fn mmio_read(&self, offset: u64, data: &mut [u8]) {
        let val: u32 = match offset {
            0x000 => 0x7472_6976, // Magic "virt"
            0x004 => 2,           // Version 2 (Modern VirtIO-MMIO)
            0x008 => 1,           // DeviceID 1 = Network Card
            0x00C => 0x554D_4551, // VendorID "QEMU"
            0x010 => {
                // DeviceFeatures: bit 5 (MAC) na palavra 0, bit 0 (VERSION_1) na palavra 1
                if self.device_features_sel == 0 {
                    1 << 5
                } else if self.device_features_sel == 1 {
                    1 << 0
                } else {
                    0
                }
            }
            0x034 => 32, // QueueNumMax
            0x044 => {
                let q = self.queue_sel as usize;
                if q < 2 && self.queues[q].ready { 1 } else { 0 }
            }
            0x060 => self.interrupt_status,
            0x070 => self.status,
            0x0FC => 1, // ConfigGeneration
            0x100..=0x105 => {
                let idx = (offset - 0x100) as usize;
                if data.len() == 1 {
                    data[0] = self.mac[idx];
                    return;
                }
                self.mac[idx] as u32
            }
            _ => 0,
        };

        let bytes = val.to_le_bytes();
        let n = data.len().min(4);
        data[..n].copy_from_slice(&bytes[..n]);
    }

    pub unsafe fn mmio_write(&mut self, offset: u64, data: &[u8], mem_ptr: *mut u8) {
        let mut buf = [0u8; 4];
        let n = data.len().min(4);
        buf[..n].copy_from_slice(&data[..n]);
        let val = u32::from_le_bytes(buf);

        match offset {
            0x014 => self.device_features_sel = val,
            0x024 => self.driver_features_sel = val,
            0x030 => self.queue_sel = val,
            0x038 => {
                let q = self.queue_sel as usize;
                if q < 2 {
                    self.queues[q].num = val as u16;
                }
            }
            0x044 => {
                let q = self.queue_sel as usize;
                if q < 2 {
                    self.queues[q].ready = val != 0;
                }
            }
            0x050 => {
                // QueueNotify: Guest avisou que colocou buffers na fila `val`
                if val == 1 {
                    self.process_tx(mem_ptr);
                    self.flush_rx(mem_ptr);
                } else if val == 0 {
                    if self.guest_listening && self.tcp_state == TcpClientState::Idle {
                        self.tcp_seq = 0x1000_0001;
                        self.tcp_ack = 0;
                        let syn = build_tcp_packet(
                            self.mac,
                            self.tcp_seq,
                            0,
                            0x02, // SYN
                            &[],
                        );
                        self.tcp_seq = self.tcp_seq.wrapping_add(1);
                        self.pending_rx.push_back(syn);
                        self.tcp_state = TcpClientState::SynSent;
                    }
                    self.flush_rx(mem_ptr);
                }
            }
            0x054 => {
                // Sinaliza que o Guest abriu um socket TCP em listen()
                self.guest_listening = val != 0;
            }
            0x064 => self.interrupt_status &= !val,
            0x070 => self.status = val,
            0x080 => {
                let q = self.queue_sel as usize;
                if q < 2 {
                    self.queues[q].desc_addr = (self.queues[q].desc_addr & !0xFFFF_FFFF) | (val as u64);
                }
            }
            0x084 => {
                let q = self.queue_sel as usize;
                if q < 2 {
                    self.queues[q].desc_addr = (self.queues[q].desc_addr & 0xFFFF_FFFF) | ((val as u64) << 32);
                }
            }
            0x090 => {
                let q = self.queue_sel as usize;
                if q < 2 {
                    self.queues[q].avail_addr = (self.queues[q].avail_addr & !0xFFFF_FFFF) | (val as u64);
                }
            }
            0x094 => {
                let q = self.queue_sel as usize;
                if q < 2 {
                    self.queues[q].avail_addr = (self.queues[q].avail_addr & 0xFFFF_FFFF) | ((val as u64) << 32);
                }
            }
            0x0A0 => {
                let q = self.queue_sel as usize;
                if q < 2 {
                    self.queues[q].used_addr = (self.queues[q].used_addr & !0xFFFF_FFFF) | (val as u64);
                }
            }
            0x0A4 => {
                let q = self.queue_sel as usize;
                if q < 2 {
                    self.queues[q].used_addr = (self.queues[q].used_addr & 0xFFFF_FFFF) | ((val as u64) << 32);
                }
            }
            _ => {}
        }
    }

    unsafe fn process_tx(&mut self, mem_ptr: *mut u8) {
        let (ready, q_num, desc_addr, avail_addr, used_addr, mut last_avail) = {
            let q = &self.queues[1];
            (q.ready, q.num, q.desc_addr, q.avail_addr, q.used_addr, q.last_avail_idx)
        };
        if !ready || q_num == 0 {
            return;
        }
        let avail_idx_ptr = mem_ptr.add(avail_addr as usize + 2) as *const u16;
        let avail_idx = core::ptr::read_volatile(avail_idx_ptr);

        while last_avail != avail_idx {
            let ring_slot = (last_avail % q_num) as usize;
            let desc_idx_ptr = mem_ptr.add(avail_addr as usize + 4 + ring_slot * 2) as *const u16;
            let desc_idx = core::ptr::read_volatile(desc_idx_ptr);

            let desc_ptr = mem_ptr.add(desc_addr as usize) as *const VirtqDesc;
            let desc = core::ptr::read_volatile(desc_ptr.add(desc_idx as usize));

            let pkt_ptr = mem_ptr.add(desc.addr as usize);
            let total_len = desc.len as usize;
            if total_len > VIRTIO_NET_HDR_SIZE {
                let eth_frame = core::slice::from_raw_parts(
                    pkt_ptr.add(VIRTIO_NET_HDR_SIZE),
                    total_len - VIRTIO_NET_HDR_SIZE,
                );
                self.tx_packets += 1;
                if let Some(reply) = self.handle_gateway_packet(eth_frame) {
                    self.pending_rx.push_back(reply);
                }
            }

            // Devolve descritor para a Used Ring da fila TX
            let used_idx_ptr = mem_ptr.add(used_addr as usize + 2) as *mut u16;
            let used_idx = core::ptr::read_volatile(used_idx_ptr);
            let used_elem_ptr = mem_ptr.add(used_addr as usize + 4 + ((used_idx % q_num) as usize) * 8) as *mut u32;
            core::ptr::write_volatile(used_elem_ptr, desc_idx as u32);
            core::ptr::write_volatile(used_elem_ptr.add(1), 0);
            core::ptr::write_volatile(used_idx_ptr, used_idx.wrapping_add(1));

            last_avail = last_avail.wrapping_add(1);
        }
        self.queues[1].last_avail_idx = last_avail;
    }

    pub unsafe fn flush_rx(&mut self, mem_ptr: *mut u8) {
        let q = &mut self.queues[0];
        if !q.ready || q.num == 0 {
            return;
        }
        let avail_idx_ptr = mem_ptr.add(q.avail_addr as usize + 2) as *const u16;
        let avail_idx = core::ptr::read_volatile(avail_idx_ptr);

        while !self.pending_rx.is_empty() && q.last_avail_idx != avail_idx {
            let frame = self.pending_rx.pop_front().unwrap();
            let ring_slot = (q.last_avail_idx % q.num) as usize;
            let desc_idx_ptr = mem_ptr.add(q.avail_addr as usize + 4 + ring_slot * 2) as *const u16;
            let desc_idx = core::ptr::read_volatile(desc_idx_ptr);

            let desc_ptr = mem_ptr.add(q.desc_addr as usize) as *const VirtqDesc;
            let desc = core::ptr::read_volatile(desc_ptr.add(desc_idx as usize));

            let dst_ptr = mem_ptr.add(desc.addr as usize);
            let write_len = (VIRTIO_NET_HDR_SIZE + frame.len()).min(desc.len as usize);
            core::ptr::write_bytes(dst_ptr, 0, VIRTIO_NET_HDR_SIZE);
            core::ptr::copy_nonoverlapping(
                frame.as_ptr(),
                dst_ptr.add(VIRTIO_NET_HDR_SIZE),
                write_len - VIRTIO_NET_HDR_SIZE,
            );

            let used_idx_ptr = mem_ptr.add(q.used_addr as usize + 2) as *mut u16;
            let used_idx = core::ptr::read_volatile(used_idx_ptr);
            let used_elem_ptr = mem_ptr.add(q.used_addr as usize + 4 + ((used_idx % q.num) as usize) * 8) as *mut u32;
            core::ptr::write_volatile(used_elem_ptr, desc_idx as u32);
            core::ptr::write_volatile(used_elem_ptr.add(1), write_len as u32);
            core::ptr::write_volatile(used_idx_ptr, used_idx.wrapping_add(1));

            q.last_avail_idx = q.last_avail_idx.wrapping_add(1);
            self.rx_packets += 1;
        }
    }
}

/// Switch/Gateway Virtual em User-Space no Host (10.0.2.2, MAC 52:54:00:00:00:01)
/// Responde ARP, ICMP Ping e simula cliente HTTP TCP real contra 10.0.2.15:80
impl VirtioNetHost {
    fn handle_gateway_packet(&mut self, eth: &[u8]) -> Option<Vec<u8>> {
        if eth.len() < 14 {
            return None;
        }
        let guest_mac = self.mac;
        let host_mac = [0x52, 0x54, 0x00, 0x00, 0x00, 0x01];
        let host_ip = [10, 0, 2, 2];
        let ethertype = u16::from_be_bytes([eth[12], eth[13]]);

        // 1. ARP (0x0806)
        if ethertype == 0x0806 && eth.len() >= 42 {
            let oper = u16::from_be_bytes([eth[20], eth[21]]);
            let target_ip = &eth[38..42];
            if oper == 1 && target_ip == host_ip {
                let mut reply = vec![0u8; 42];
                reply[0..6].copy_from_slice(&guest_mac);
                reply[6..12].copy_from_slice(&host_mac);
                reply[12..14].copy_from_slice(&[0x08, 0x06]);
                reply[14..20].copy_from_slice(&eth[14..20]);
                reply[20..22].copy_from_slice(&[0x00, 0x02]);
                reply[22..28].copy_from_slice(&host_mac);
                reply[28..32].copy_from_slice(&host_ip);
                reply[32..38].copy_from_slice(&guest_mac);
                reply[38..42].copy_from_slice(&eth[28..32]);
                return Some(reply);
            }
        }

        // 2. IPv4 (0x0800)
        if ethertype == 0x0800 && eth.len() >= 34 {
            let proto = eth[23];
            let dst_ip = &eth[30..34];

            // ICMP Echo Request (proto 1, type 8)
            if proto == 1 && dst_ip == host_ip && eth.len() >= 42 && eth[34] == 8 {
                let mut reply = eth.to_vec();
                reply[0..6].copy_from_slice(&guest_mac);
                reply[6..12].copy_from_slice(&host_mac);
                reply[26..30].copy_from_slice(&host_ip);
                reply[30..34].copy_from_slice(&eth[26..30]);
                reply[24] = 0;
                reply[25] = 0;
                let ip_csum = internet_checksum(&reply[14..34]);
                reply[24..26].copy_from_slice(&ip_csum.to_be_bytes());
                reply[34] = 0;
                reply[36] = 0;
                reply[37] = 0;
                let icmp_csum = internet_checksum(&reply[34..]);
                reply[36..38].copy_from_slice(&icmp_csum.to_be_bytes());
                return Some(reply);
            }

            // TCP (proto 6) vindo de 10.0.2.15:80 -> 10.0.2.2:54321
            if proto == 6 && dst_ip == host_ip && eth.len() >= 54 {
                let src_port = u16::from_be_bytes([eth[34], eth[35]]);
                let dst_port = u16::from_be_bytes([eth[36], eth[37]]);
                if src_port == 80 && dst_port == 54321 {
                    let seq = u32::from_be_bytes([eth[38], eth[39], eth[40], eth[41]]);
                    let flags = eth[47];
                    let data_off = ((eth[46] >> 4) as usize) * 4;
                    let ip_total_len = u16::from_be_bytes([eth[16], eth[17]]) as usize;
                    let tcp_payload_start = 34 + data_off;
                    let eth_end = (14 + ip_total_len).min(eth.len());

                    // RST -> porta ainda não estava ouvindo, reseta para tentar no próximo accept()
                    if (flags & 0x04) != 0 {
                        self.tcp_state = TcpClientState::Idle;
                        return None;
                    }

                    // SYN+ACK recebido -> responde ACK + HTTP GET!
                    if self.tcp_state == TcpClientState::SynSent && (flags & 0x12) == 0x12 {
                        self.tcp_ack = seq.wrapping_add(1);
                        self.tcp_state = TcpClientState::Established;
                        let http_req = b"GET /api/status HTTP/1.1\r\nHost: taoos\r\nConnection: close\r\n\r\n";
                        let pkt = build_tcp_packet(
                            guest_mac,
                            self.tcp_seq,
                            self.tcp_ack,
                            0x18, // PSH + ACK
                            http_req,
                        );
                        self.tcp_seq = self.tcp_seq.wrapping_add(http_req.len() as u32);
                        return Some(pkt);
                    }

                    // Dados HTTP recebidos do TaoOS!
                    if self.tcp_state == TcpClientState::Established && eth_end > tcp_payload_start {
                        let payload = &eth[tcp_payload_start..eth_end];
                        self.tcp_ack = seq.wrapping_add(payload.len() as u32);
                        if !self.quiet {
                            if let Ok(s) = core::str::from_utf8(payload) {
                                println!("\n[Host Net] Resposta HTTP recebida do TaoOS (via VirtIO-Net TCP):\n{}", s);
                            }
                        }
                        if (flags & 0x01) != 0 {
                            self.tcp_ack = self.tcp_ack.wrapping_add(1);
                            self.tcp_state = TcpClientState::Done;
                        }
                        return Some(build_tcp_packet(
                            guest_mac,
                            self.tcp_seq,
                            self.tcp_ack,
                            0x10, // ACK
                            &[],
                        ));
                    }

                    // FIN recebido do Guest
                    if (flags & 0x01) != 0 && self.tcp_state == TcpClientState::Established {
                        self.tcp_ack = seq.wrapping_add(1);
                        self.tcp_state = TcpClientState::Done;
                        return Some(build_tcp_packet(
                            guest_mac,
                            self.tcp_seq,
                            self.tcp_ack,
                            0x11, // FIN + ACK
                            &[],
                        ));
                    }
                }
            }
        }

        None
    }
}

fn build_tcp_packet(guest_mac: [u8; 6], seq: u32, ack: u32, flags: u8, payload: &[u8]) -> Vec<u8> {
    let host_mac = [0x52, 0x54, 0x00, 0x00, 0x00, 0x01];
    let host_ip = [10u8, 0, 2, 2];
    let guest_ip = [10u8, 0, 2, 15];

    let tcp_len = 20 + payload.len();
    let ip_len = 20 + tcp_len;
    let mut pkt = vec![0u8; 14 + ip_len];

    // Ethernet
    pkt[0..6].copy_from_slice(&guest_mac);
    pkt[6..12].copy_from_slice(&host_mac);
    pkt[12..14].copy_from_slice(&[0x08, 0x00]);

    // IPv4
    pkt[14] = 0x45;
    pkt[16..18].copy_from_slice(&(ip_len as u16).to_be_bytes());
    pkt[22] = 64; // TTL
    pkt[23] = 6;  // TCP
    pkt[26..30].copy_from_slice(&host_ip);
    pkt[30..34].copy_from_slice(&guest_ip);
    let ip_csum = internet_checksum(&pkt[14..34]);
    pkt[24..26].copy_from_slice(&ip_csum.to_be_bytes());

    // TCP (10.0.2.2:54321 -> 10.0.2.15:80)
    pkt[34..36].copy_from_slice(&54321u16.to_be_bytes());
    pkt[36..38].copy_from_slice(&80u16.to_be_bytes());
    pkt[38..42].copy_from_slice(&seq.to_be_bytes());
    pkt[42..46].copy_from_slice(&ack.to_be_bytes());
    pkt[46] = 0x50; // Data offset = 5 (20 bytes)
    pkt[47] = flags;
    pkt[48..50].copy_from_slice(&65535u16.to_be_bytes()); // Window
    pkt[54..].copy_from_slice(payload);

    // TCP Pseudo-header + TCP Checksum
    let mut pseudo = Vec::with_capacity(12 + tcp_len);
    pseudo.extend_from_slice(&host_ip);
    pseudo.extend_from_slice(&guest_ip);
    pseudo.push(0);
    pseudo.push(6);
    pseudo.extend_from_slice(&(tcp_len as u16).to_be_bytes());
    pseudo.extend_from_slice(&pkt[34..]);
    let tcp_csum = internet_checksum(&pseudo);
    pkt[50..52].copy_from_slice(&tcp_csum.to_be_bytes());

    pkt
}

fn internet_checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut i = 0;
    while i + 1 < data.len() {
        sum += u16::from_be_bytes([data[i], data[i + 1]]) as u32;
        i += 2;
    }
    if i < data.len() {
        sum += (data[i] as u32) << 8;
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}
