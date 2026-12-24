//! 单手机直连。仅在配对窗口或已有配对时监听，限本机私网同网段。
//! TLS 1.3 证书由二维码固定；短期票据仅能换一次独立设备密钥。
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tauri::{AppHandle, Emitter};
use valley_store::sync::lan::{Delta, Replica};

const PORT: u16 = 38471;
const MAX: usize = 24 * 1024 * 1024;
const EXPIRES: Duration = Duration::from_secs(180);
#[derive(Serialize, Deserialize)]
struct Identity {
    cert: Vec<u8>,
    key: Vec<u8>,
    peer: String,
}
struct State {
    id: Identity,
    tls: Arc<rustls::ServerConfig>,
    ticket: Option<(String, Instant)>,
    last: i64,
}
static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static LISTENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
type Result<T> = std::result::Result<T, String>;

fn protect(data: &[u8], seal: bool) -> Result<Vec<u8>> {
    use std::ptr::null;
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let src = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut dest = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &src,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dest,
            )
        } else {
            CryptUnprotectData(
                &src,
                std::ptr::null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dest,
            )
        };
        if ok == 0 {
            return Err("无法读取或保存本机配对凭据".into());
        }
        let bytes = std::slice::from_raw_parts(dest.pbData, dest.cbData as usize).to_vec();
        LocalFree(dest.pbData.cast());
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
    })
}
fn interfaces() -> Vec<if_addrs::Ifv4Addr> {
    let mut v: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) if a.ip.is_private() && a.netmask != Ipv4Addr::UNSPECIFIED => {
                Some(a)
            }
            _ => None,
        })
        .collect();
    v.sort_by_key(|a| if a.ip.octets()[0] == 192 { 0 } else { 1 });
    v
}
fn local(peer: Ipv4Addr) -> bool {
    peer.is_private()
        && interfaces().iter().any(|a| {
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
    let _ = STATE.set(Mutex::new(State {
        id,
        tls: Arc::new(tls),
        ticket: None,
        last: 0,
    }));
    std::thread::spawn(move || {
        use std::sync::atomic::Ordering::Release;
        let mut listener = None;
        loop {
            if !state().is_ok_and(|s| active(&s)) {
                listener = None;
                LISTENING.store(false, Release);
                std::thread::park_timeout(Duration::from_millis(800));
                continue;
            }
            if listener.is_none() {
                if let Ok(l) = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT)) {
                    if l.set_nonblocking(true).is_ok() {
                        listener = Some(l);
                        LISTENING.store(true, Release);
                    }
                }
            }
            if let Some(Ok((sock, std::net::SocketAddr::V4(addr)))) =
                listener.as_ref().map(TcpListener::accept)
            {
                if local(*addr.ip()) {
                    let _ = serve(&app, sock);
                }
            } else {
                std::thread::sleep(Duration::from_millis(if listener.is_some() {
                    70
                } else {
                    1200
                }));
            }
        }
    });
}

fn send(w: &mut impl Write, value: &impl Serialize) -> Result<()> {
    let data = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if data.len() > MAX {
        return Err("本次直连数据过大".into());
    }
    w.write_all(&(data.len() as u32).to_be_bytes())
        .and_then(|_| w.write_all(&data))
        .and_then(|_| w.flush())
        .map_err(|e| e.to_string())
}
fn receive<T: serde::de::DeserializeOwned>(r: &mut impl Read, max: usize) -> Result<T> {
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
                return Err("配对码已失效".into());
            }
            s.ticket = None;
            let next = format!("{}{}", crate::config::new_id(), crate::config::new_id());
            let previous = std::mem::replace(&mut s.id.peer, next);
            if let Err(e) = persist(&s.id) {
                s.id.peer = previous;
                return Err(e);
            }
            s.last = 0;
        } else if !verify(&s.id.peer, &hello.peer) {
            return Err("设备未配对".into());
        }
        s.id.peer.clone()
    };
    send(
        &mut stream,
        &serde_json::json!({"ok":true,"peer":if pairing {peer.as_str()} else {""}}),
    )?;
    if pairing {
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
        state()?.last = valley_store::now_ms();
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
        last: s.last,
        listening: LISTENING.load(std::sync::atomic::Ordering::Acquire),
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
    s.last = 0;
    Ok(())
}
#[tauri::command]
pub fn lan_cancel() -> Result<()> {
    state()?.ticket = None;
    Ok(())
}

fn pair_png() -> Result<Vec<u8>> {
    let ips: Vec<_> = interfaces()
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
    #[test]
    fn device_secret_is_sealed_for_current_user() {
        let bytes = super::protect(b"lan-roundtrip", true).unwrap();
        assert_eq!(super::protect(&bytes, false).unwrap(), b"lan-roundtrip");
    }
}
