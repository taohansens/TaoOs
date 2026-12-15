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
    pub tx_packets: usize,
    pub rx_packets: usize,
}

impl VirtioNetHost {
    pub fn new() -> Self {
        Self {
            device_features_sel: 0,
            driver_features_sel: 0,
            queue_sel: 0,
            status: 0,
            interrupt_status: 0,
            queues: [QueueState::default(), QueueState::default()],
            mac: [0x52, 0x54, 0x00, 0x12, 0x34, 0x56],
            pending_rx: std::collections::VecDeque::new(),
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
                    self.flush_rx(mem_ptr);
                }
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
        let q = &mut self.queues[1];
        if !q.ready || q.num == 0 {
            return;
        }
        let avail_idx_ptr = mem_ptr.add(q.avail_addr as usize + 2) as *const u16;
        let avail_idx = core::ptr::read_volatile(avail_idx_ptr);

        while q.last_avail_idx != avail_idx {
            let ring_slot = (q.last_avail_idx % q.num) as usize;
            let desc_idx_ptr = mem_ptr.add(q.avail_addr as usize + 4 + ring_slot * 2) as *const u16;
            let desc_idx = core::ptr::read_volatile(desc_idx_ptr);

            let desc_ptr = mem_ptr.add(q.desc_addr as usize) as *const VirtqDesc;
            let desc = core::ptr::read_volatile(desc_ptr.add(desc_idx as usize));

            let pkt_ptr = mem_ptr.add(desc.addr as usize);
            let total_len = desc.len as usize;
            if total_len > VIRTIO_NET_HDR_SIZE {
                let eth_frame = core::slice::from_raw_parts(
                    pkt_ptr.add(VIRTIO_NET_HDR_SIZE),
                    total_len - VIRTIO_NET_HDR_SIZE,
                );
                self.tx_packets += 1;
                if let Some(reply) = handle_gateway_packet(eth_frame, self.mac) {
                    self.pending_rx.push_back(reply);
                }
            }

            // Devolve descritor para a Used Ring da fila TX
            let used_idx_ptr = mem_ptr.add(q.used_addr as usize + 2) as *mut u16;
            let used_idx = core::ptr::read_volatile(used_idx_ptr);
            let used_elem_ptr = mem_ptr.add(q.used_addr as usize + 4 + ((used_idx % q.num) as usize) * 8) as *mut u32;
            core::ptr::write_volatile(used_elem_ptr, desc_idx as u32);
            core::ptr::write_volatile(used_elem_ptr.add(1), 0);
            core::ptr::write_volatile(used_idx_ptr, used_idx.wrapping_add(1));

            q.last_avail_idx = q.last_avail_idx.wrapping_add(1);
        }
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
/// Responde ARP e ICMP Echo Request (Ping) do TaoOS em nanossegundos, sem passar pelo Linux!
fn handle_gateway_packet(eth: &[u8], guest_mac: [u8; 6]) -> Option<Vec<u8>> {
    if eth.len() < 14 {
        return None;
    }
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
            reply[14..20].copy_from_slice(&eth[14..20]); // HTYPE, PTYPE, HLEN, PLEN
            reply[20..22].copy_from_slice(&[0x00, 0x02]); // Reply
            reply[22..28].copy_from_slice(&host_mac);
            reply[28..32].copy_from_slice(&host_ip);
            reply[32..38].copy_from_slice(&guest_mac);
            reply[38..42].copy_from_slice(&eth[28..32]);
            return Some(reply);
        }
    }

    // 2. IPv4 (0x0800) -> ICMP Echo Request (proto 1, type 8)
    if ethertype == 0x0800 && eth.len() >= 34 {
        let proto = eth[23];
        let dst_ip = &eth[30..34];
        if proto == 1 && dst_ip == host_ip && eth.len() >= 42 && eth[34] == 8 {
            let mut reply = eth.to_vec();
            reply[0..6].copy_from_slice(&guest_mac);
            reply[6..12].copy_from_slice(&host_mac);
            reply[26..30].copy_from_slice(&host_ip);
            reply[30..34].copy_from_slice(&eth[26..30]);
            // Recalcula checksum IPv4
            reply[24] = 0;
            reply[25] = 0;
            let ip_csum = internet_checksum(&reply[14..34]);
            reply[24..26].copy_from_slice(&ip_csum.to_be_bytes());
            // ICMP Echo Reply (type = 0)
            reply[34] = 0;
            reply[36] = 0;
            reply[37] = 0;
            let icmp_csum = internet_checksum(&reply[34..]);
            reply[36..38].copy_from_slice(&icmp_csum.to_be_bytes());
            return Some(reply);
        }
    }

    None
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
