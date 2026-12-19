use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::ptr::{read_volatile, write_volatile};
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{icmp, tcp};
use smoltcp::time::Instant;
use smoltcp::wire::{EthernetAddress, Icmpv4Packet, Icmpv4Repr, IpAddress, IpCidr, Ipv4Address};

const VIRTIO_MMIO_BASE: usize = 0xD000_0000;
const QUEUE_SIZE: usize = 16;
const BUF_SIZE: usize = 2048;
const VIRTIO_NET_HDR_SIZE: usize = 12;

const VIRTQ_DESC_F_WRITE: u16 = 2;

#[repr(C, align(16))]
#[derive(Copy, Clone, Default)]
struct VirtqDesc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[repr(C, align(2))]
struct VirtqAvail {
    flags: u16,
    idx: u16,
    ring: [u16; QUEUE_SIZE],
}

#[repr(C, align(4))]
#[derive(Copy, Clone, Default)]
struct VirtqUsedElem {
    id: u32,
    len: u32,
}

#[repr(C, align(4))]
struct VirtqUsed {
    flags: u16,
    idx: u16,
    ring: [VirtqUsedElem; QUEUE_SIZE],
}

struct Virtqueue {
    descs: Box<[VirtqDesc; QUEUE_SIZE]>,
    avail: Box<VirtqAvail>,
    used: Box<VirtqUsed>,
    buffers: Vec<Box<[u8; BUF_SIZE]>>,
    last_used_idx: u16,
    next_tx_desc: usize,
}

impl Virtqueue {
    fn new(is_rx: bool) -> Self {
        let mut descs = Box::new([VirtqDesc::default(); QUEUE_SIZE]);
        let mut avail = Box::new(VirtqAvail {
            flags: 0,
            idx: 0,
            ring: [0; QUEUE_SIZE],
        });
        let used = Box::new(VirtqUsed {
            flags: 0,
            idx: 0,
            ring: [VirtqUsedElem::default(); QUEUE_SIZE],
        });
        let mut buffers = Vec::with_capacity(QUEUE_SIZE);
        for i in 0..QUEUE_SIZE {
            let mut buf = Box::new([0u8; BUF_SIZE]);
            let buf_addr = buf.as_mut_ptr() as u64;
            descs[i] = VirtqDesc {
                addr: buf_addr,
                len: BUF_SIZE as u32,
                flags: if is_rx { VIRTQ_DESC_F_WRITE } else { 0 },
                next: 0,
            };
            if is_rx {
                avail.ring[i] = i as u16;
            }
            buffers.push(buf);
        }
        if is_rx {
            avail.idx = QUEUE_SIZE as u16;
        }
        Self {
            descs,
            avail,
            used,
            buffers,
            last_used_idx: 0,
            next_tx_desc: 0,
        }
    }
}

#[inline]
unsafe fn mmio_read32(offset: usize) -> u32 {
    read_volatile((VIRTIO_MMIO_BASE + offset) as *const u32)
}

#[inline]
unsafe fn mmio_write32(offset: usize, val: u32) {
    write_volatile((VIRTIO_MMIO_BASE + offset) as *mut u32, val);
}

#[inline]
unsafe fn mmio_read8(offset: usize) -> u8 {
    read_volatile((VIRTIO_MMIO_BASE + offset) as *const u8)
}

pub struct VirtioNetDriver {
    mac: [u8; 6],
    rx_q: Virtqueue,
    tx_q: Virtqueue,
}

impl VirtioNetDriver {
    pub fn init() -> Option<Self> {
        unsafe {
            let magic = mmio_read32(0x000);
            let version = mmio_read32(0x004);
            let dev_id = mmio_read32(0x008);
            if magic != 0x7472_6976 || version != 2 || dev_id != 1 {
                return None;
            }

            mmio_write32(0x070, 0);
            mmio_write32(0x070, 1 | 2); // ACKNOWLEDGE | DRIVER
            mmio_write32(0x024, 0);
            mmio_write32(0x020, 1 << 5); // MAC
            mmio_write32(0x024, 1);
            mmio_write32(0x020, 1 << 0); // VERSION_1
            mmio_write32(0x070, 1 | 2 | 8); // FEATURES_OK

            let mut mac = [0u8; 6];
            for i in 0..6 {
                mac[i] = mmio_read8(0x100 + i);
            }

            let rx_q = Virtqueue::new(true);
            let tx_q = Virtqueue::new(false);

            Self::setup_queue(0, &rx_q);
            Self::setup_queue(1, &tx_q);

            mmio_write32(0x070, 1 | 2 | 8 | 4); // DRIVER_OK
            mmio_write32(0x050, 0);

            Some(Self { mac, rx_q, tx_q })
        }
    }

    unsafe fn setup_queue(idx: u32, q: &Virtqueue) {
        mmio_write32(0x030, idx);
        mmio_write32(0x038, QUEUE_SIZE as u32);

        let desc_addr = q.descs.as_ptr() as u64;
        let avail_addr = (&*q.avail as *const VirtqAvail) as u64;
        let used_addr = (&*q.used as *const VirtqUsed) as u64;

        mmio_write32(0x080, desc_addr as u32);
        mmio_write32(0x084, (desc_addr >> 32) as u32);
        mmio_write32(0x090, avail_addr as u32);
        mmio_write32(0x094, (avail_addr >> 32) as u32);
        mmio_write32(0x0A0, used_addr as u32);
        mmio_write32(0x0A4, (used_addr >> 32) as u32);
        mmio_write32(0x044, 1);
    }
}

pub struct VirtioRxToken<'a> {
    q: &'a mut Virtqueue,
    desc_idx: u16,
    frame_len: usize,
}

impl<'a> RxToken for VirtioRxToken<'a> {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let buf = &mut self.q.buffers[self.desc_idx as usize];
        let payload_len = self.frame_len.saturating_sub(VIRTIO_NET_HDR_SIZE);
        let res = f(&mut buf[VIRTIO_NET_HDR_SIZE..VIRTIO_NET_HDR_SIZE + payload_len]);

        unsafe {
            let avail_idx = read_volatile(&self.q.avail.idx);
            let slot = (avail_idx as usize) % QUEUE_SIZE;
            write_volatile(&mut self.q.avail.ring[slot], self.desc_idx);
            write_volatile(&mut self.q.avail.idx, avail_idx.wrapping_add(1));
            mmio_write32(0x050, 0);
        }
        res
    }
}

pub struct VirtioTxToken<'a> {
    q: &'a mut Virtqueue,
}

impl<'a> TxToken for VirtioTxToken<'a> {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let desc_idx = self.q.next_tx_desc;
        self.q.next_tx_desc = (self.q.next_tx_desc + 1) % QUEUE_SIZE;

        let buf = &mut self.q.buffers[desc_idx];
        buf[..VIRTIO_NET_HDR_SIZE].fill(0);
        let res = f(&mut buf[VIRTIO_NET_HDR_SIZE..VIRTIO_NET_HDR_SIZE + len]);

        unsafe {
            self.q.descs[desc_idx].len = (VIRTIO_NET_HDR_SIZE + len) as u32;
            let avail_idx = read_volatile(&self.q.avail.idx);
            let slot = (avail_idx as usize) % QUEUE_SIZE;
            write_volatile(&mut self.q.avail.ring[slot], desc_idx as u16);
            write_volatile(&mut self.q.avail.idx, avail_idx.wrapping_add(1));
            mmio_write32(0x050, 1);
        }
        res
    }
}

impl Device for VirtioNetDriver {
    type RxToken<'a> = VirtioRxToken<'a> where Self: 'a;
    type TxToken<'a> = VirtioTxToken<'a> where Self: 'a;

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = 1500;
        caps
    }

    fn receive(&mut self, _timestamp: Instant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let used_idx = unsafe { read_volatile(&self.rx_q.used.idx) };
        if self.rx_q.last_used_idx == used_idx {
            return None;
        }
        let slot = (self.rx_q.last_used_idx as usize) % QUEUE_SIZE;
        let elem = unsafe { read_volatile(&self.rx_q.used.ring[slot]) };
        self.rx_q.last_used_idx = self.rx_q.last_used_idx.wrapping_add(1);

        let rx = VirtioRxToken {
            q: &mut self.rx_q,
            desc_idx: elem.id as u16,
            frame_len: elem.len as usize,
        };
        let tx = VirtioTxToken { q: &mut self.tx_q };
        Some((rx, tx))
    }

    fn transmit(&mut self, _timestamp: Instant) -> Option<Self::TxToken<'_>> {
        Some(VirtioTxToken { q: &mut self.tx_q })
    }
}

// =========================================================================
// Estado Global de Rede + Tabela de Sockets POSIX (fd >= 3) para Ring 3
// =========================================================================

struct SocketEntry {
    handle: SocketHandle,
    bound_port: u16,
}

struct NetState {
    dev: VirtioNetDriver,
    iface: Interface,
    sockets: SocketSet<'static>,
    fd_table: Vec<Option<SocketEntry>>, // fd = índice + 3
    tick_ms: i64,
}

static mut NET_STATE: Option<NetState> = None;

#[inline]
unsafe fn net_mut() -> Option<&'static mut NetState> {
    (&mut *core::ptr::addr_of_mut!(NET_STATE)).as_mut()
}

fn poll_net(net: &mut NetState) {
    net.tick_ms += 1;
    let ts = Instant::from_millis(net.tick_ms);
    net.iface.poll(ts, &mut net.dev, &mut net.sockets);
}

pub fn init_and_ping_test() {
    let mut dev = match VirtioNetDriver::init() {
        Some(d) => d,
        None => {
            serial_println!("[TaoOS Net] Dispositivo VirtIO-MMIO nao encontrado em 0xD0000000");
            return;
        }
    };

    serial_println!(
        "[TaoOS Net] VirtIO-Net MMIO inicializado! MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        dev.mac[0], dev.mac[1], dev.mac[2], dev.mac[3], dev.mac[4], dev.mac[5]
    );

    let hw_addr = EthernetAddress(dev.mac);
    let mut iface = Interface::new(Config::new(hw_addr.into()), &mut dev, Instant::from_millis(0));
    iface.update_ip_addrs(|addrs| {
        addrs.push(IpCidr::new(IpAddress::v4(10, 0, 2, 15), 24)).ok();
    });
    iface.routes_mut().add_default_ipv4_route(Ipv4Address::new(10, 0, 2, 2)).ok();

    let rx_buf = icmp::PacketBuffer::new(vec![icmp::PacketMetadata::EMPTY; 4], vec![0; 512]);
    let tx_buf = icmp::PacketBuffer::new(vec![icmp::PacketMetadata::EMPTY; 4], vec![0; 512]);
    let mut icmp_sock = icmp::Socket::new(rx_buf, tx_buf);
    icmp_sock.bind(icmp::Endpoint::Ident(0x1234)).unwrap();

    let mut sockets = SocketSet::new(vec![]);
    let icmp_handle = sockets.add(icmp_sock);

    let payload = b"TaoOS-Ping!";
    let mut sent = false;

    for tick in 0..20 {
        let ts = Instant::from_millis(tick * 10);
        iface.poll(ts, &mut dev, &mut sockets);

        let sock = sockets.get_mut::<icmp::Socket>(icmp_handle);
        if !sent && sock.can_send() {
            let repr = Icmpv4Repr::EchoRequest {
                ident: 0x1234,
                seq_no: 1,
                data: payload,
            };
            let pkt_buf = sock.send(repr.buffer_len(), IpAddress::v4(10, 0, 2, 2)).unwrap();
            let mut pkt = Icmpv4Packet::new_unchecked(pkt_buf);
            repr.emit(&mut pkt, &smoltcp::phy::ChecksumCapabilities::default());
            sent = true;
            serial_println!("[TaoOS Net] ICMP Echo Request enviado para 10.0.2.2...");
        }

        if sock.can_recv() {
            if let Ok((data, from)) = sock.recv() {
                let pkt = Icmpv4Packet::new_checked(data).unwrap();
                let repr = Icmpv4Repr::parse(&pkt, &smoltcp::phy::ChecksumCapabilities::default()).unwrap();
                if let Icmpv4Repr::EchoReply { seq_no, data, .. } = repr {
                    serial_println!(
                        "[TaoOS Net] PING OK! Resposta de {} (seq={}, payload={:?})",
                        from,
                        seq_no,
                        core::str::from_utf8(data).unwrap_or("?")
                    );
                    break;
                }
            }
        }
    }

    sockets.remove(icmp_handle);

    unsafe {
        *core::ptr::addr_of_mut!(NET_STATE) = Some(NetState {
            dev,
            iface,
            sockets,
            fd_table: Vec::new(),
            tick_ms: 200,
        });
    }
}

pub fn sock_socket() -> u64 {
    let net = match unsafe { net_mut() } {
        Some(n) => n,
        None => return (-19i64) as u64, // -ENODEV
    };
    let rx = tcp::SocketBuffer::new(vec![0; 4096]);
    let tx = tcp::SocketBuffer::new(vec![0; 4096]);
    let tcp_sock = tcp::Socket::new(rx, tx);
    let handle = net.sockets.add(tcp_sock);

    let idx = net.fd_table.len();
    net.fd_table.push(Some(SocketEntry {
        handle,
        bound_port: 0,
    }));
    (idx + 3) as u64
}

pub fn sock_bind(fd: u64, sockaddr_ptr: u64) -> u64 {
    let net = match unsafe { net_mut() } {
        Some(n) => n,
        None => return (-9i64) as u64,
    };
    let idx = (fd as usize).wrapping_sub(3);
    if idx >= net.fd_table.len() || net.fd_table[idx].is_none() {
        return (-9i64) as u64;
    }
    // struct sockaddr_in: sin_family (2B), sin_port (2B big-endian)
    let port_be = unsafe { *((sockaddr_ptr as *const u8).add(2) as *const u16) };
    let port = u16::from_be(port_be);
    net.fd_table[idx].as_mut().unwrap().bound_port = port;
    0
}

pub fn sock_listen(fd: u64) -> u64 {
    let net = match unsafe { net_mut() } {
        Some(n) => n,
        None => return (-9i64) as u64,
    };
    let idx = (fd as usize).wrapping_sub(3);
    let entry = match net.fd_table.get(idx).and_then(|e| e.as_ref()) {
        Some(e) => e,
        None => return (-9i64) as u64,
    };
    let port = entry.bound_port;
    let sock = net.sockets.get_mut::<tcp::Socket>(entry.handle);
    if sock.listen(port).is_err() {
        return (-22i64) as u64;
    }
    unsafe { mmio_write32(0x054, port as u32); }
    poll_net(net);
    0
}

pub fn sock_accept(fd: u64) -> u64 {
    let net = match unsafe { net_mut() } {
        Some(n) => n,
        None => return (-9i64) as u64,
    };
    let idx = (fd as usize).wrapping_sub(3);
    let handle = match net.fd_table.get(idx).and_then(|e| e.as_ref()) {
        Some(e) => e.handle,
        None => return (-9i64) as u64,
    };

    // Solicita ao Host (MMIO reg 0x050 = 0) para entregar conexões pendentes e faz polling até Established
    for _ in 0..5000 {
        unsafe { mmio_write32(0x050, 0); }
        poll_net(net);
        let sock = net.sockets.get_mut::<tcp::Socket>(handle);
        if sock.is_active() && sock.may_recv() {
            return fd;
        }
    }
    (-11i64) as u64 // -EAGAIN
}

pub fn sock_recv(fd: u64, buf: *mut u8, len: usize) -> u64 {
    let net = match unsafe { net_mut() } {
        Some(n) => n,
        None => return (-9i64) as u64,
    };
    let idx = (fd as usize).wrapping_sub(3);
    let handle = match net.fd_table.get(idx).and_then(|e| e.as_ref()) {
        Some(e) => e.handle,
        None => return (-9i64) as u64,
    };

    for _ in 0..2000 {
        unsafe { mmio_write32(0x050, 0); }
        poll_net(net);
        let sock = net.sockets.get_mut::<tcp::Socket>(handle);
        if sock.can_recv() {
            let dst = unsafe { core::slice::from_raw_parts_mut(buf, len) };
            return match sock.recv_slice(dst) {
                Ok(n) => n as u64,
                Err(_) => (-5i64) as u64,
            };
        }
        if !sock.may_recv() {
            return 0; // EOF
        }
    }
    0
}

pub fn sock_send(fd: u64, buf: *const u8, len: usize) -> u64 {
    let net = match unsafe { net_mut() } {
        Some(n) => n,
        None => return (-9i64) as u64,
    };
    let idx = (fd as usize).wrapping_sub(3);
    let handle = match net.fd_table.get(idx).and_then(|e| e.as_ref()) {
        Some(e) => e.handle,
        None => return (-9i64) as u64,
    };

    let src = unsafe { core::slice::from_raw_parts(buf, len) };
    let sock = net.sockets.get_mut::<tcp::Socket>(handle);
    let sent = match sock.send_slice(src) {
        Ok(n) => n,
        Err(_) => return (-32i64) as u64, // -EPIPE
    };
    for _ in 0..10 {
        poll_net(net);
    }
    sent as u64
}

pub fn sock_close(fd: u64) -> u64 {
    let net = match unsafe { net_mut() } {
        Some(n) => n,
        None => return (-9i64) as u64,
    };
    let idx = (fd as usize).wrapping_sub(3);
    if let Some(entry) = net.fd_table.get_mut(idx).and_then(|slot| slot.take()) {
        let sock = net.sockets.get_mut::<tcp::Socket>(entry.handle);
        sock.close();
        for _ in 0..10 {
            poll_net(net);
        }
        net.sockets.remove(entry.handle);
        0
    } else {
        (-9i64) as u64
    }
}
