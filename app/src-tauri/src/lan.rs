//! 单手机局域网直连。仅在配对窗口或已有配对时监听，限本机私网同网段。
//! - TLS 1.3 证书由二维码固定；短期票据仅能换一次独立设备密钥。
//! - 局域网自动发现（已配对时）：同时提供 UDP 38471 匿名探测与 mDNS `_valley._tcp.local.`（UDP 5353），
//!   仅携带由证书指纹派生的匿名 16 字节标签，绝不广播设备名、用户名或任何内容。
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tauri::{AppHandle, Emitter};
use valley_store::sync::lan::{Delta, Replica};

const PORT: u16 = 38471;
const MDNS_PORT: u16 = 5353;
const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_SERVICE: &str = "_valley._tcp.local.";
const UDP_PROBE: &[u8; 4] = b"VL1?";
const UDP_REPLY: &[u8; 4] = b"VL1!";
const UDP_ANNOUNCE: &[u8; 4] = b"VL1@";
pub(crate) const MAX: usize = 24 * 1024 * 1024;
const EXPIRES: Duration = Duration::from_secs(180);

#[derive(Serialize, Deserialize)]
struct Identity {
    cert: Vec<u8>,
    key: Vec<u8>,
    peer: String,
    #[serde(default)]
    last: i64,
}
struct State {
    id: Identity,
    tls: Arc<rustls::ServerConfig>,
    ticket: Option<(String, Instant)>,
}
static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static SERVER_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();
static DISCOVERY_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();
static LISTENING: AtomicBool = AtomicBool::new(false);
static ANNOUNCE_REQ: AtomicBool = AtomicBool::new(false);
static GOODBYE_REQ: AtomicBool = AtomicBool::new(false);
type Result<T> = std::result::Result<T, String>;

/// 由证书 SHA-256 指纹派生的匿名发现标签（与手机端 `LanDiscovery.discoveryTag` 严格一致）。
/// 手机端仅存有 `pin = Base64(SHA-256(cert_der))`，因此升级后旧配对无需重扫即可自动发现。
pub(crate) fn discovery_tag(cert_der: &[u8]) -> [u8; 16] {
    let pin = Sha256::digest(cert_der);
    let mut h = Sha256::new();
    h.update(b"valley-lan-discovery-v1:");
    h.update(pin);
    let digest = h.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

fn tag_hex8(tag: &[u8; 16]) -> String {
    let mut s = String::with_capacity(16);
    for b in &tag[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// 用当前 Windows 账户加密（[seal]）或解开。换一台电脑、换一个账户都解不开。
pub(crate) fn protect(data: &[u8], seal: bool) -> Result<Vec<u8>> {
    use windows::Win32::{Foundation::{LocalFree,HLOCAL}, Security::Cryptography::*};
    let src = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut dest = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &src,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dest,
            )
        } else {
            CryptUnprotectData(
                &src,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dest,
            )
        };
        if ok.is_err() {
            return Err("无法读取或保存本机配对凭据".into());
        }
        let bytes = std::slice::from_raw_parts(dest.pbData, dest.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(dest.pbData.cast())));
        Ok(bytes)
    }
}

fn path() -> std::path::PathBuf {
    crate::config::dir().join("lan-device.dat")
}

fn persist(id: &Identity) -> Result<()> {
    let bytes = protect(&serde_json::to_vec(id).map_err(|e| e.to_string())?, true)?;
    let mut temp =
        tempfile::NamedTempFile::new_in(crate::config::dir()).map_err(|e| e.to_string())?;
    temp.write_all(&bytes).map_err(|e| e.to_string())?;
    temp.persist(path()).map_err(|e| e.to_string())?;
    Ok(())
}

fn load() -> Result<Identity> {
    if path().exists() {
        let encrypted = std::fs::read(path()).map_err(|e| e.to_string())?;
        return serde_json::from_slice(&protect(&encrypted, false)?).map_err(|e| e.to_string());
    }
    let cert = rcgen::generate_simple_self_signed(vec!["valley.local".into()])
        .map_err(|e| e.to_string())?;
    Ok(Identity {
        cert: cert.cert.der().to_vec(),
        key: cert.key_pair.serialize_der(),
        peer: String::new(),
        last: 0,
    })
}

fn is_virtual_iface(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    [
        "vethernet",
        "wsl",
        "hyper-v",
        "docker",
        "tailscale",
        "clash",
        "mihomo",
        "meta",
        "wintun",
        "zerotier",
        "vmware",
        "virtualbox",
        "npcap",
        "loopback",
        "tun",
        "tap",
        "wireguard",
    ]
    .iter()
    .any(|k| low.contains(k))
}

fn all_private_interfaces() -> Vec<(String, if_addrs::Ifv4Addr)> {
    let mut v: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) if a.ip.is_private() && a.netmask != Ipv4Addr::UNSPECIFIED => {
                Some((i.name, a))
            }
            _ => None,
        })
        .collect();
    v.sort_by_key(|(name, a)| {
        let virt = if is_virtual_iface(name) { 1u8 } else { 0u8 };
        let home = if a.ip.octets()[0] == 192 { 0u8 } else { 1u8 };
        (virt, home, a.ip)
    });
    v
}

fn advertise_interfaces() -> Vec<if_addrs::Ifv4Addr> {
    let all = all_private_interfaces();
    let phys: Vec<_> = all
        .iter()
        .filter(|(name, _)| !is_virtual_iface(name))
        .map(|(_, a)| a.clone())
        .collect();
    if !phys.is_empty() {
        phys
    } else {
        all.into_iter().map(|(_, a)| a).collect()
    }
}

fn local(peer: Ipv4Addr) -> bool {
    peer.is_private()
        && all_private_interfaces().iter().any(|(_, a)| {
            let mask = u32::from(a.netmask);
            u32::from(a.ip) & mask == u32::from(peer) & mask
        })
}

fn state() -> Result<std::sync::MutexGuard<'static, State>> {
    STATE
        .get()
        .ok_or("直连服务尚未就绪")?
        .lock()
        .map_err(|_| "直连服务不可用".into())
}

fn active(s: &State) -> bool {
    !s.id.peer.is_empty()
        || s.ticket
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() < EXPIRES)
}

fn paired_tag() -> Option<[u8; 16]> {
    let s = state().ok()?;
    if s.id.peer.is_empty() {
        return None;
    }
    Some(discovery_tag(&s.id.cert))
}

fn wake_threads() {
    if let Some(t) = SERVER_THREAD.get() {
        t.unpark();
    }
    if let Some(t) = DISCOVERY_THREAD.get() {
        t.unpark();
    }
}

pub fn start(app: AppHandle) {
    let Ok(id) = load() else { return };
    let Ok(builder) = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13]) else {
        return;
    };
    let Ok(tls) = builder.with_no_client_auth().with_single_cert(
        vec![id.cert.clone().into()],
        rustls::pki_types::PrivatePkcs8KeyDer::from(id.key.clone()).into(),
    ) else {
        return;
    };
    let initially_paired = !id.peer.is_empty();
    let _ = STATE.set(Mutex::new(State {
        id,
        tls: Arc::new(tls),
        ticket: None,
    }));
    if initially_paired {
        ANNOUNCE_REQ.store(true, Ordering::Release);
    }

    let tcp_handle = std::thread::Builder::new()
        .name("valley-lan-tcp".into())
        .spawn(move || {
            let mut listener = None;
            loop {
                if !state().is_ok_and(|s| active(&s)) {
                    listener = None;
                    LISTENING.store(false, Ordering::Release);
                    std::thread::park_timeout(Duration::from_millis(800));
                    continue;
                }
                if listener.is_none() {
                    if let Ok(l) = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT)) {
                        if l.set_nonblocking(true).is_ok() {
                            listener = Some(l);
                            LISTENING.store(true, Ordering::Release);
                        }
                    }
                }
                if let Some(Ok((sock, SocketAddr::V4(addr)))) =
                    listener.as_ref().map(TcpListener::accept)
                {
                    if local(*addr.ip()) {
                        use std::sync::atomic::{AtomicUsize, Ordering};
                        static ACTIVE: AtomicUsize = AtomicUsize::new(0);
                        struct Permit;
                        impl Drop for Permit {
                            fn drop(&mut self) { ACTIVE.fetch_sub(1,Ordering::Relaxed); }
                        }
                        if ACTIVE.try_update(Ordering::Relaxed,Ordering::Relaxed,|n| (n<6).then_some(n+1)).is_ok() {
                            let permit = Permit;
                            let app = app.clone();
                            let _ = std::thread::Builder::new().name("valley-lan-peer".into()).spawn(move || {
                                let _permit = permit;
                                let _ = serve(&app,sock);
                            });
                        }
                    }
                } else {
                    std::thread::park_timeout(Duration::from_millis(if listener.is_some() {
                        70
                    } else {
                        1200
                    }));
                }
            }
        });
    if let Ok(h) = tcp_handle {
        let _ = SERVER_THREAD.set(h.thread().clone());
    }

    let disc_handle = std::thread::Builder::new()
        .name("valley-lan-discovery".into())
        .spawn(discovery_loop);
    if let Ok(h) = disc_handle {
        let _ = DISCOVERY_THREAD.set(h.thread().clone());
    }
}

// ------------------------------------------------------------------ 匿名局域网发现（UDP 38471 + mDNS 5353）

fn build_udp_packet(magic: &[u8; 4], tag: &[u8; 16], port: u16) -> [u8; 22] {
    let mut out = [0u8; 22];
    out[0..4].copy_from_slice(magic);
    out[4..20].copy_from_slice(tag);
    out[20..22].copy_from_slice(&port.to_be_bytes());
    out
}

fn is_valid_udp_probe(buf: &[u8], expected_tag: &[u8; 16]) -> bool {
    buf.len() == 20
        && &buf[0..4] == UDP_PROBE
        && bool::from(buf[4..20].ct_eq(expected_tag))
}

fn encode_dns_name(out: &mut Vec<u8>, name: &str) {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            continue;
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
}

fn push_dns_rr(out: &mut Vec<u8>, name: &str, rtype: u16, class: u16, ttl: u32, rdata: &[u8]) {
    encode_dns_name(out, name);
    out.extend_from_slice(&rtype.to_be_bytes());
    out.extend_from_slice(&class.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(rdata);
}

/// 构造 RFC 6762 / 6763 匿名 DNS-SD 应答包：
/// - 实例名 `v-<16hex>._valley._tcp.local.`、主机名 `<16hex>.local.`，绝不包含电脑名或用户名；
/// - 将 PTR / SRV / TXT / A 全部放入 Answer，让手机 NsdManager 单包即完成解析。
pub(crate) fn build_mdns_response(tag: &[u8; 16], ips: &[Ipv4Addr], port: u16, ttl: u32) -> Vec<u8> {
    let hex = tag_hex8(tag);
    let instance = format!("v-{hex}.{MDNS_SERVICE}");
    let host = format!("{hex}.local.");
    let ancount = (3 + ips.len().min(5)) as u16;

    let mut pkt = Vec::with_capacity(256);
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ID = 0
    pkt.extend_from_slice(&0x8400u16.to_be_bytes()); // QR=1, AA=1
    pkt.extend_from_slice(&0u16.to_be_bytes()); // QDCOUNT
    pkt.extend_from_slice(&ancount.to_be_bytes()); // ANCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT

    // 1. PTR（共享记录，不设 cache-flush）
    let mut ptr_data = Vec::new();
    encode_dns_name(&mut ptr_data, &instance);
    push_dns_rr(&mut pkt, MDNS_SERVICE, 12, 0x0001, ttl, &ptr_data);

    // 2. SRV（独占记录，设 cache-flush）
    let mut srv_data = Vec::new();
    srv_data.extend_from_slice(&0u16.to_be_bytes()); // priority
    srv_data.extend_from_slice(&0u16.to_be_bytes()); // weight
    srv_data.extend_from_slice(&port.to_be_bytes());
    encode_dns_name(&mut srv_data, &host);
    push_dns_rr(&mut pkt, &instance, 33, 0x8001, ttl, &srv_data);

    // 3. TXT（空元数据，仅 1 字节 0x00）
    push_dns_rr(&mut pkt, &instance, 16, 0x8001, ttl, &[0u8]);

    // 4. A 记录（仅私网 IPv4）
    for ip in ips.iter().take(5) {
        push_dns_rr(&mut pkt, &host, 1, 0x8001, ttl, &ip.octets());
    }
    pkt
}

fn decode_dns_name(buf: &[u8], mut off: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut end_off = None;
    let mut jumps = 0u8;
    loop {
        if off >= buf.len() {
            return None;
        }
        let b = buf[off];
        if b == 0 {
            if end_off.is_none() {
                end_off = Some(off + 1);
            }
            break;
        }
        if b & 0xC0 == 0xC0 {
            if off + 1 >= buf.len() || jumps >= 8 {
                return None;
            }
            if end_off.is_none() {
                end_off = Some(off + 2);
            }
            let ptr = (((b & 0x3F) as usize) << 8) | (buf[off + 1] as usize);
            off = ptr;
            jumps += 1;
            continue;
        }
        let len = b as usize;
        off += 1;
        if off + len > buf.len() {
            return None;
        }
        let s = std::str::from_utf8(&buf[off..off + len]).ok()?;
        labels.push(s.to_ascii_lowercase());
        off += len;
    }
    let name = if labels.is_empty() {
        String::new()
    } else {
        format!("{}.", labels.join("."))
    };
    Some((name, end_off.unwrap_or(off)))
}

/// 检查收到的 mDNS 报文是否查询本机匿名服务；返回 `(是否命中, 是否请求单播回复)`。
fn match_mdns_query(buf: &[u8], tag: &[u8; 16]) -> (bool, bool) {
    if buf.len() < 12 || (buf[2] & 0x80) != 0 {
        return (false, false);
    }
    let qdcount = u16::from_be_bytes([buf[4], buf[5]]).min(16);
    let hex = tag_hex8(tag);
    let instance = format!("v-{hex}.{MDNS_SERVICE}");
    let host = format!("{hex}.local.");
    let mut off = 12usize;
    let mut matched = false;
    let mut unicast = false;
    for _ in 0..qdcount {
        let Some((name, next)) = decode_dns_name(buf, off) else {
            break;
        };
        if next + 4 > buf.len() {
            break;
        }
        let qclass = u16::from_be_bytes([buf[next + 2], buf[next + 3]]);
        off = next + 4;
        if name == MDNS_SERVICE || name == instance || name == host {
            matched = true;
            if (qclass & 0x8000) != 0 {
                unicast = true;
            }
        }
    }
    (matched, unicast)
}

fn bind_udp_discovery() -> Option<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).ok()?;
    let _ = sock.set_reuse_address(true);
    let _ = sock.set_broadcast(true);
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())
        .ok()?;
    let udp: UdpSocket = sock.into();
    let _ = udp.set_nonblocking(true);
    Some(udp)
}

fn bind_mdns_socket(ifaces: &[if_addrs::Ifv4Addr]) -> Option<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).ok()?;
    let _ = sock.set_reuse_address(true);
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT).into())
        .ok()?;
    let _ = sock.set_multicast_ttl_v4(255);
    let _ = sock.set_multicast_loop_v4(false);
    for a in ifaces {
        let _ = sock.join_multicast_v4(&MDNS_ADDR, &a.ip);
    }
    let udp: UdpSocket = sock.into();
    let _ = udp.set_nonblocking(true);
    Some(udp)
}

fn send_announcements(
    udp: Option<&UdpSocket>,
    mdns: Option<&UdpSocket>,
    tag: &[u8; 16],
    ifaces: &[if_addrs::Ifv4Addr],
    ttl: u32,
) {
    let ips: Vec<Ipv4Addr> = ifaces.iter().map(|a| a.ip).collect();
    if ips.is_empty() {
        return;
    }
    if ttl > 0 {
        if let Some(u) = udp {
            let pkt = build_udp_packet(UDP_ANNOUNCE, tag, PORT);
            for a in ifaces {
                let bcast = Ipv4Addr::from(u32::from(a.ip) | !u32::from(a.netmask));
                let _ = u.send_to(&pkt, SocketAddrV4::new(bcast, PORT));
            }
        }
    }
    if let Some(m) = mdns {
        let pkt = build_mdns_response(tag, &ips, PORT, ttl);
        let dst = SocketAddrV4::new(MDNS_ADDR, MDNS_PORT);
        let sock = socket2::SockRef::from(m);
        for ip in &ips {
            let _ = sock.set_multicast_if_v4(ip);
            let _ = m.send_to(&pkt, dst);
        }
    }
}

fn discovery_loop() {
    let mut udp_sock: Option<UdpSocket> = None;
    let mut mdns_sock: Option<UdpSocket> = None;
    let mut last_tag: Option<[u8; 16]> = None;
    let mut last_ips: Vec<Ipv4Addr> = Vec::new();
    let mut last_ip_check = Instant::now() - Duration::from_secs(60);
    let mut burst_left: u8 = 0;
    let mut next_burst = Instant::now();
    let mut buf = [0u8; 1500];

    loop {
        let current_tag = paired_tag();
        if GOODBYE_REQ.swap(false, Ordering::AcqRel) {
            if let Some(tag) = last_tag.take() {
                let ifaces = advertise_interfaces();
                send_announcements(udp_sock.as_ref(), mdns_sock.as_ref(), &tag, &ifaces, 0);
            }
        }

        let Some(tag) = current_tag else {
            udp_sock = None;
            mdns_sock = None;
            last_tag = None;
            last_ips.clear();
            burst_left = 0;
            std::thread::park_timeout(Duration::from_millis(800));
            continue;
        };

        let mut need_rebind_mdns = mdns_sock.is_none();
        if last_tag != Some(tag) || ANNOUNCE_REQ.swap(false, Ordering::AcqRel) {
            last_tag = Some(tag);
            burst_left = 3;
            next_burst = Instant::now();
            need_rebind_mdns = true;
        }
        if udp_sock.is_none() {
            udp_sock = bind_udp_discovery();
        }
        if last_ip_check.elapsed() >= Duration::from_secs(20) || need_rebind_mdns {
            last_ip_check = Instant::now();
            let ifaces = advertise_interfaces();
            let ips: Vec<Ipv4Addr> = ifaces.iter().map(|a| a.ip).collect();
            if ips != last_ips || mdns_sock.is_none() {
                last_ips = ips;
                mdns_sock = bind_mdns_socket(&ifaces);
                if burst_left == 0 && !last_ips.is_empty() {
                    burst_left = 2;
                    next_burst = Instant::now();
                }
            }
        }

        if burst_left > 0 && Instant::now() >= next_burst {
            let ifaces = advertise_interfaces();
            send_announcements(udp_sock.as_ref(), mdns_sock.as_ref(), &tag, &ifaces, 120);
            burst_left -= 1;
            next_burst = Instant::now() + Duration::from_millis(if burst_left == 2 { 1000 } else { 2000 });
        }

        let mut handled = false;
        if let Some(ref u) = udp_sock {
            while let Ok((n, SocketAddr::V4(src))) = u.recv_from(&mut buf) {
                handled = true;
                if local(*src.ip()) && is_valid_udp_probe(&buf[..n], &tag) {
                    let reply = build_udp_packet(UDP_REPLY, &tag, PORT);
                    let _ = u.send_to(&reply, src);
                }
            }
        }

        if let Some(ref m) = mdns_sock {
            while let Ok((n, SocketAddr::V4(src))) = m.recv_from(&mut buf) {
                handled = true;
                if !local(*src.ip()) {
                    continue;
                }
                let (matched, unicast) = match_mdns_query(&buf[..n], &tag);
                if matched {
                    let ifaces = advertise_interfaces();
                    let ips: Vec<Ipv4Addr> = ifaces.iter().map(|a| a.ip).collect();
                    if !ips.is_empty() {
                        let pkt = build_mdns_response(&tag, &ips, PORT, 120);
                        if unicast || src.port() != MDNS_PORT {
                            let _ = m.send_to(&pkt, src);
                        }
                        if !unicast && src.port() == MDNS_PORT {
                            let dst = SocketAddrV4::new(MDNS_ADDR, MDNS_PORT);
                            let sock = socket2::SockRef::from(m);
                            for ip in &ips {
                                let _ = sock.set_multicast_if_v4(ip);
                                let _ = m.send_to(&pkt, dst);
                            }
                        }
                    }
                }
            }
        }

        if !handled {
            std::thread::park_timeout(Duration::from_millis(120));
        }
    }
}

// ------------------------------------------------------------------ TLS 1.3 直连同步服务

pub(crate) fn send(w: &mut impl Write, value: &impl Serialize) -> Result<()> {
    let data = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if data.len() > MAX {
        return Err("本次直连数据过大".into());
    }
    w.write_all(&(data.len() as u32).to_be_bytes())
        .and_then(|_| w.write_all(&data))
        .and_then(|_| w.flush())
        .map_err(|e| e.to_string())
}

pub(crate) fn receive<T: serde::de::DeserializeOwned>(r: &mut impl Read, max: usize) -> Result<T> {
    let mut header = [0u8; 4];
    r.read_exact(&mut header).map_err(|e| e.to_string())?;
    let n = u32::from_be_bytes(header) as usize;
    if n == 0 || n > max {
        return Err("数据长度有误".into());
    }
    let mut bytes = vec![0; n];
    r.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

fn verify(a: &str, b: &str) -> bool {
    !a.is_empty() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

#[derive(Deserialize)]
struct Hello {
    #[serde(default)]
    ticket: String,
    #[serde(default)]
    peer: String,
    /// "" / "sync" 走原有同步；"asr" 走单段远程语音识别（只借电脑识别，不碰本机 UI/剪贴板）；"clip" 互通剪贴板历史；"minutes" 收手机录音、给回纪要；"send" 收手机分享来的文件；"link" 常驻连接；"note" 手机通知。
    #[serde(default)]
    op: String,
}

#[derive(Deserialize)]
struct AsrRequest {
    #[serde(default)]
    rate: u32,
    samples: usize,
    #[serde(default)]
    live: bool,
}

#[derive(Serialize)]
struct AsrReply {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default)]
    ms: u64,
    #[serde(default)]
    gain_db: f32,
    #[serde(default)]
    empty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

/// 手机发来一段 16 kHz 音频：直接交给本机常驻 CUDA Engine 队列，返回识别原文与耗时。
fn serve_asr<S: Read + Write>(stream: &mut S) -> Result<()> {
    let req: AsrRequest = receive(stream, 4096)?;
    let max_samples = 48_000usize * 90;
    if req.samples == 0 || req.samples > max_samples || !(8000..=48000).contains(&req.rate) {
        let _ = send(stream, &AsrReply {
            ok: false, text: None, ms: 0, gain_db: 0.0, empty: true,
            reason: Some("音频参数无效".into()),
        });
        return Ok(());
    }
    let mut raw = vec![0u8; req.samples * 2];
    stream.read_exact(&mut raw).map_err(|e| e.to_string())?;
    let mut pcm: Vec<f32> = raw
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
        .collect();
    if req.rate != 16000 {
        pcm = crate::audio::resample(&pcm, req.rate);
    }
    let t0 = Instant::now();
    static LAN_ASR_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = LAN_ASR_SEQ.fetch_add(1, Ordering::Relaxed);
    let decoder = crate::shared_decoder();
    let pending = decoder.submit(pcm, 16000, crate::engine::Style::Clean, [0, seq], req.live);
    let reply = match pending.rx.recv_timeout(Duration::from_millis(4500)) {
        Ok(Ok(valley_text::speech::Decoded::Piece(piece))) => AsrReply {
            ok: true,
            text: Some(piece.text),
            ms: t0.elapsed().as_millis() as u64,
            gain_db: piece.gain_db,
            empty: false,
            reason: None,
        },
        Ok(Ok(_)) => AsrReply {
            ok: true,
            text: Some(String::new()),
            ms: t0.elapsed().as_millis() as u64,
            gain_db: 0.0,
            empty: true,
            reason: None,
        },
        Ok(Err(e)) => AsrReply {
            ok: false, text: None, ms: t0.elapsed().as_millis() as u64, gain_db: 0.0, empty: true,
            reason: Some(e),
        },
        Err(_) => AsrReply {
            ok: false, text: None, ms: t0.elapsed().as_millis() as u64, gain_db: 0.0, empty: true,
            reason: Some("识别超时".into()),
        },
    };
    send(stream, &reply)?;
    Ok(())
}

fn serve(app: &AppHandle, sock: TcpStream) -> Result<()> {
    sock.set_nonblocking(false).map_err(|e| e.to_string())?;
    sock.set_nodelay(true).ok();
    sock.set_read_timeout(Some(Duration::from_secs(4)))
        .map_err(|e| e.to_string())?;
    sock.set_write_timeout(Some(Duration::from_secs(6)))
        .map_err(|e| e.to_string())?;
    let tls = rustls::ServerConnection::new(state()?.tls.clone()).map_err(|e| e.to_string())?;
    let mut stream = rustls::StreamOwned::new(tls, sock);
    let hello: Hello = receive(&mut stream, 512)?;
    let pairing = !hello.ticket.is_empty();
    let peer = {
        let mut s = state()?;
        if pairing {
            if !s
                .ticket
                .as_ref()
                .is_some_and(|(t, at)| at.elapsed() < EXPIRES && verify(t, &hello.ticket))
            {
                let _ = send(
                    &mut stream,
                    &serde_json::json!({"ok":false,"reason":"expired"}),
                );
                return Err("配对码已失效".into());
            }
            s.ticket = None;
            let next = format!("{}{}", crate::config::new_id(), crate::config::new_id());
            let previous = std::mem::replace(&mut s.id.peer, next);
            let prev_last = std::mem::replace(&mut s.id.last, 0);
            if let Err(e) = persist(&s.id) {
                s.id.peer = previous;
                s.id.last = prev_last;
                return Err(e);
            }
            ANNOUNCE_REQ.store(true, Ordering::Release);
            crate::phone::cut();
        } else if !verify(&s.id.peer, &hello.peer) {
            // TLS 1.3 证书已由客户端校验通过；当本机已替换配对或正处于新配对窗口时，告知旧凭据已解除配对。
            // （单纯调用 lan_forget 后会直接关闭监听端口以保持零暴露面。）
            let _ = send(
                &mut stream,
                &serde_json::json!({"ok":false,"reason":"unpaired"}),
            );
            return Err("设备未配对".into());
        }
        s.id.peer.clone()
    };
    send(
        &mut stream,
        &serde_json::json!({"ok":true,"peer":if pairing {peer.as_str()} else {""}}),
    )?;
    if hello.op == "probe" && !pairing { return Ok(()); }
    if hello.op == "asr" {
        if pairing {
            return Err("配对帧不支持 asr".into());
        }
        return serve_asr(&mut stream);
    }
    if hello.op == "clip" {
        if pairing {
            return Err("配对帧不支持 clip".into());
        }
        // 图片可能有十几兆，Wi-Fi 差的时候多等一会儿。
        stream.sock.set_read_timeout(Some(Duration::from_secs(10))).ok();
        return crate::clipboard::serve(app, &mut stream);
    }
    if hello.op == "minutes" {
        if pairing {
            return Err("配对帧不支持 minutes".into());
        }
        stream.sock.set_read_timeout(Some(Duration::from_secs(10))).ok();
        return crate::minutes::serve(&mut stream);
    }
    if matches!(hello.op.as_str(), "send" | "link" | "note") {
        if pairing {
            return Err("配对帧只能同步".into());
        }
        // 手机要先转 HEIC、写相册，多等一会儿。
        stream.sock.set_read_timeout(Some(Duration::from_secs(30))).ok();
        stream.sock.set_write_timeout(Some(Duration::from_secs(20))).ok();
        return match hello.op.as_str() {
            "send" => crate::phone::serve_send(app, &mut stream),
            "link" => crate::phone::serve_link(app, &mut stream),
            _ => crate::phone::serve_note(&mut stream),
        };
    }
    if pairing {
        wake_threads();
        let _ = app.emit("lan-state", lan_status()?);
    }
    let (owner, device) = crate::config::identity();
    let dir = crate::config::dir();
    let local = Replica {
        dir: &dir,
        owner: &owner,
        device: &device,
    };
    send(&mut stream, &local.manifest()?)?;
    let input: Delta = receive(&mut stream, MAX)?;
    if !verify(&state()?.id.peer, &peer) {
        return Err("配对已解除".into());
    }
    let (report, reply) = crate::dict::exchange_lan(&local, input)?;
    if report.words_changed {
        if let Ok(file) = crate::dict::get_words() {
            let _ = app.emit("words-updated", file);
        }
    }
    if report.history_changed {
        let _ = app.emit("history-changed", ());
    }
    send(&mut stream, &reply)?;
    if receive::<bool>(&mut stream, 16)? {
        let mut s = state()?;
        s.id.last = valley_store::now_ms();
        let _ = persist(&s.id);
        drop(s);
        let _ = app.emit("lan-state", lan_status()?);
    }
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct Status {
    paired: bool,
    last: i64,
    listening: bool,
}

#[tauri::command]
pub fn lan_status() -> Result<Status> {
    let s = state()?;
    Ok(Status {
        paired: !s.id.peer.is_empty(),
        last: s.id.last,
        listening: LISTENING.load(Ordering::Acquire),
    })
}

#[tauri::command]
pub fn lan_forget() -> Result<()> {
    let mut s = state()?;
    s.ticket = None;
    if path().exists() {
        std::fs::remove_file(path()).map_err(|e| e.to_string())?;
    }
    s.id.peer.clear();
    s.id.last = 0;
    crate::phone::cut();
    GOODBYE_REQ.store(true, Ordering::Release);
    drop(s);
    wake_threads();
    Ok(())
}

#[tauri::command]
pub fn lan_cancel() -> Result<()> {
    state()?.ticket = None;
    wake_threads();
    Ok(())
}

fn pair_png() -> Result<Vec<u8>> {
    let ips: Vec<_> = advertise_interfaces()
        .into_iter()
        .take(5)
        .map(|a| a.ip.to_string())
        .collect();
    if ips.is_empty() {
        return Err("请先连接局域网".into());
    }
    let ticket = crate::config::new_id();
    let pin = STANDARD.encode(Sha256::digest(&state()?.id.cert));
    let data = serde_json::json!({"valley":1,"hosts":ips,"pin":pin,"ticket":ticket});
    let qr = qrcode::QrCode::new(data.to_string()).map_err(|e| e.to_string())?;
    let w = (qr.width() + 8) * 10;
    let mut pixels = vec![255u8; w * w];
    for y in 0..qr.width() {
        for x in 0..qr.width() {
            if qr[(x, y)] == qrcode::Color::Dark {
                for dy in 0..10 {
                    let start = ((y + 4) * 10 + dy) * w + (x + 4) * 10;
                    pixels[start..start + 10].fill(0);
                }
            }
        }
    }
    let mut bytes = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut bytes, w as u32, w as u32);
        enc.set_color(png::ColorType::Grayscale);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&pixels).map_err(|e| e.to_string())?;
    }
    state()?.ticket = Some((ticket, Instant::now()));
    wake_threads();
    Ok(bytes)
}

#[tauri::command]
pub fn lan_pair() -> Result<String> {
    Ok(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(pair_png()?)
    ))
}

pub fn export_pair(app: &AppHandle) -> Result<()> {
    use tauri::Manager;
    let file = app
        .path()
        .desktop_dir()
        .map_err(|e| e.to_string())?
        .join("山谷手机配对.png");
    std::fs::write(file, pair_png()?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_secret_is_sealed_for_current_user() {
        let bytes = super::protect(b"lan-roundtrip", true).unwrap();
        assert_eq!(super::protect(&bytes, false).unwrap(), b"lan-roundtrip");
    }

    #[test]
    fn discovery_packets_are_anonymous_and_validate_tag() {
        let cert = b"test-certificate-der-bytes";
        let tag = discovery_tag(cert);
        let hex = tag_hex8(&tag);
        assert_eq!(hex.len(), 16);

        let mut good_probe = [0u8; 20];
        good_probe[0..4].copy_from_slice(UDP_PROBE);
        good_probe[4..20].copy_from_slice(&tag);
        assert!(is_valid_udp_probe(&good_probe, &tag));

        let mut bad_probe = good_probe;
        bad_probe[19] ^= 0x01;
        assert!(!is_valid_udp_probe(&bad_probe, &tag));

        let reply = build_udp_packet(UDP_REPLY, &tag, PORT);
        assert_eq!(&reply[0..4], UDP_REPLY);
        assert_eq!(&reply[4..20], &tag);
        assert_eq!(u16::from_be_bytes([reply[20], reply[21]]), PORT);

        let mdns = build_mdns_response(&tag, &[Ipv4Addr::new(192, 168, 1, 88)], PORT, 120);
        // 核验包含服务名、匿名实例名、匿名主机名，且不包含本机计算机名或用户名
        assert!(mdns.windows(7).any(|w| w == b"_valley"));
        assert!(mdns.windows(hex.len()).any(|w| w == hex.as_bytes()));
        for env_key in ["COMPUTERNAME", "USERNAME"] {
            if let Ok(val) = std::env::var(env_key) {
                let low = val.to_ascii_lowercase();
                if low.len() >= 3 {
                    let hay = String::from_utf8_lossy(&mdns).to_ascii_lowercase();
                    assert!(
                        !hay.contains(&low),
                        "mDNS packet must never leak {env_key}"
                    );
                }
            }
        }
    }

    #[test]
    fn mdns_query_matcher_only_matches_valley_service_and_anonymous_names() {
        let tag = discovery_tag(b"cert-a");
        let other = discovery_tag(b"cert-b");
        let make_query = |qname: &str, unicast: bool| {
            let mut q = vec![0u8; 12];
            q[5] = 1; // QDCOUNT = 1
            encode_dns_name(&mut q, qname);
            q.extend_from_slice(&12u16.to_be_bytes());
            q.extend_from_slice(&(if unicast { 0x8001u16 } else { 0x0001u16 }).to_be_bytes());
            q
        };
        assert_eq!(match_mdns_query(&make_query(MDNS_SERVICE, true), &tag), (true, true));
        assert_eq!(
            match_mdns_query(&make_query(&format!("{}.local.", tag_hex8(&tag)), false), &tag),
            (true, false)
        );
        assert_eq!(
            match_mdns_query(&make_query(&format!("{}.local.", tag_hex8(&other)), false), &tag),
            (false, false)
        );
        assert_eq!(
            match_mdns_query(&make_query("_http._tcp.local.", false), &tag),
            (false, false)
        );
    }
}
