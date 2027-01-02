//! 云端识别（阿里千问 `qwen-audio-4-asr`），桌面和安卓共用。用户自己填 API Key。
//! 两种用法：`Always` 每段都走云端；`Auto` 平时用本地，松手后超过 `after_ms` 还没认出来才把整段录音发出去，谁先好用谁。
//! 已经认出来、只是整理慢时不发录音，见 [`CloudAsr::grace`]。
//! 云端的字不经过 DeepSeek，只做词典替换。

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::speech::{cut_segment, decode_piece_mode, overlap_samples, Cuts, Decoded};

pub const MODEL: &str = "qwen-audio-4-asr";
/// 写进历史 `asr_backend` 的标识。
pub const BACKEND: &str = "cloud_qwen";
const URL: &str = "https://cn-beijing.maas.qianwenaiapi.com/api/v1/services/aigc/multimodal-generation/generation";
const RATE: u32 = 16_000;
/// 连接被掐断时一共试几次。
const TRIES: u32 = 3;
/// 长录音切成一分钟左右并行识别：接口单次不超过 10 MB，切开也更快。
const CHUNK: Cuts = Cuts::from_secs(45, 60, 75);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase", from = "String")]
pub enum When {
    /// 只用本地
    Off,
    /// 本地太慢才用云端
    #[default]
    Auto,
    /// 一直用云端
    Always,
}

impl From<String> for When {
    fn from(s: String) -> Self {
        match s.as_str() {
            "off" => When::Off,
            "always" => When::Always,
            _ => When::Auto,
        }
    }
}

/// `after_ms` 的默认值：按近 7 天真实耗时回放，再往上调就会有句子等过用户的耐心线。
pub const AFTER_MS: u64 = 1_800;

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct CloudAsr {
    pub when: When,
    pub key: String,
    /// 松手后等这么久还没出字就启动云端。这是短话的时限，长话见 [`CloudAsr::patience`]。
    pub after_ms: u64,
    /// 词典专名，作为热词一起发。
    #[serde(skip)]
    pub vocab: Vec<String>,
    /// 测试用：换掉接口地址。
    #[serde(skip)]
    pub url: Option<String>,
}

impl CloudAsr {
    pub fn always(&self) -> bool {
        self.when == When::Always && self.ready()
    }

    pub fn fallback(&self) -> bool {
        self.when == When::Auto && self.ready()
    }

    /// 说得越长，人越愿意等：3 秒以内的话用 `after_ms`，之后每多说一秒放宽 80 毫秒，到 30 秒封顶。
    /// 依据是 2027-01-02 用户本人的忍受度测试：短话 2.3 秒开始急，30 秒的话 5.3 秒才急，球上换字能多忍约 1 秒。
    pub fn patience(&self, audio: Duration) -> Duration {
        let extra = audio.as_millis().clamp(3_000, 30_000) as u64 - 3_000;
        Duration::from_millis(self.after_ms + extra * 80 / 1_000)
    }

    /// 到了 [`CloudAsr::patience`] 时本地已经认完、只差 DeepSeek 整理：再等这么久，还没好就交付识别原话。
    /// 取时限的一半（短话 0.9 秒，30 秒以上约 2 秒），总等待落在用户「觉得卡住」之前。
    /// 2027-01-02 用电脑 1529 条历史回放：约 2% 会改用原话。
    pub fn grace(&self, audio: Duration) -> Duration {
        self.patience(audio) / 2
    }

    fn ready(&self) -> bool {
        !self.key.trim().is_empty()
    }

    /// 识别一段 16 kHz 单声道录音，返回文字和耗时。没有人声的录音返回空串。
    pub fn transcribe(&self, pcm: &[f32]) -> Result<(String, u64), String> {
        let started = Instant::now();
        let seconds = pcm.len() as u64 / RATE as u64;
        // 不写 near_field 时服务端按会议室远场处理，近处说的话有时整段没有标点（2027-01-02，30 条真实录音里 7 条）。
        let mut parameters = json!({ "format": "wav", "sample_rate": RATE.to_string(), "acoustic_scene": "near_field" });
        if !self.vocab.is_empty() {
            parameters["vocabulary"] = self.vocab.iter().map(|w| (w.clone(), json!(3))).collect::<serde_json::Map<_, _>>().into();
        }
        let data = format!("data:audio/wav;base64,{}", base64::engine::general_purpose::STANDARD.encode(wav(pcm)));
        let body = json!({
            "model": MODEL,
            "input": { "messages": [{ "role": "user", "content": [{ "type": "input_audio", "input_audio": { "data": data } }] }] },
            "parameters": parameters,
        });
        let send = || -> Result<(u16, serde_json::Value), ureq::Error> {
            let mut resp = agent()
                .post(self.url.as_deref().unwrap_or(URL))
                .config()
                .http_status_as_error(false)
                .timeout_connect(Some(Duration::from_secs(3)))
                .timeout_global(Some(Duration::from_millis(8_000 + seconds * 150)))
                .build()
                .header("Authorization", &format!("Bearer {}", self.key.trim()))
                .send_json(&body)?;
            Ok((resp.status().as_u16(), resp.body_mut().read_json().unwrap_or_default()))
        };
        // 2027-01-02 实测约五分之一的请求会在 0.2～0.8 秒内被掐断连接，马上重发就好；真断网时三次也很快报完。
        let mut tries = 1;
        let (status, reply) = loop {
            match send() {
                Ok(got) => break got,
                Err(e) if tries < TRIES && !matches!(e, ureq::Error::Timeout(_)) => tries += 1,
                Err(e) => return Err(network_error(e)),
            }
        };
        // 没听到字时服务端回的是 400，不是空串。
        if reply["message"].as_str().is_some_and(|m| m.contains("NO_WORDS")) {
            return Ok((String::new(), started.elapsed().as_millis() as u64));
        }
        if status != 200 {
            return Err(http_error(status, reply["code"].as_str().unwrap_or_default()));
        }
        match reply["text"].as_str() {
            Some(text) => Ok((text.trim().to_string(), started.elapsed().as_millis() as u64)),
            None => Err("云端返回的格式不对".into()),
        }
    }

    /// 带静音判断和轻声增益的单段识别，和本地识别走同一套规则。失败不重试，好尽快退回本地。
    pub fn piece(&self, pcm: &[f32], live: bool) -> Result<Decoded, String> {
        let mut failed: Option<String> = None;
        decode_piece_mode(pcm, live, |input| {
            if let Some(e) = &failed {
                return Err(e.clone());
            }
            self.transcribe(input).inspect_err(|e| failed = Some(e.clone()))
        })
    }

    /// 识别整段录音。返回各段文字，以及这一段开头是否带着上一段的末尾。有一段失败就算整次失败，不能悄悄丢话。
    pub fn whole(&self, pcm: &[f32]) -> Result<Vec<(String, bool)>, String> {
        let chunks = chunks(pcm);
        let results: Vec<_> = std::thread::scope(|s| {
            let running: Vec<_> = chunks.iter().map(|&(from, end)| s.spawn(move || self.piece(&pcm[from..end], false))).collect();
            running.into_iter().map(|t| t.join().unwrap_or_else(|_| Err("云端识别线程已退出".into()))).collect()
        });
        let mut out = Vec::new();
        for (i, r) in results.into_iter().enumerate() {
            if let Decoded::Piece(p) = r? {
                out.push((p.text, i > 0));
            }
        }
        Ok(out)
    }

    /// 设置页「测试」：发一秒提示音，只看密钥和网络通不通，听不出字是正常的。
    pub fn probe(&self) -> Result<u64, String> {
        if !self.ready() {
            return Err("请先填写千问 API Key".into());
        }
        let tone: Vec<f32> = (0..RATE).map(|i| (i as f32 * 0.17).sin() * 0.1).collect();
        self.transcribe(&tone).map(|(_, ms)| ms)
    }
}

/// 每段的起止样本，后一段往前多带 1.2 秒。
fn chunks(pcm: &[f32]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while from < pcm.len() {
        // 只看够切一段的长度，免得每切一次都把剩下的全部重算一遍。
        let window = &pcm[from..pcm.len().min(from + 80 * RATE as usize)];
        let n = cut_segment(window, RATE, CHUNK).filter(|&n| n > 0).unwrap_or(window.len());
        out.push((from - overlap_samples(RATE).min(from), from + n));
        from += n;
    }
    out
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| ureq::Agent::config_builder().max_idle_age(Duration::from_secs(25)).build().into())
}

fn network_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(_) => "云端识别超时".into(),
        ureq::Error::ConnectionFailed | ureq::Error::HostNotFound | ureq::Error::Io(_) | ureq::Error::Tls(_) => "连不上云端".into(),
        other => format!("云端识别失败：{other}"),
    }
}

fn http_error(status: u16, code: &str) -> String {
    match status {
        _ if code.contains("Arrearage") => "千问账号欠费，充值后再试".into(),
        _ if code.contains("FreeTierOnly") => "千问免费额度用完了".into(),
        401 | 403 => "千问 API Key 无效或没有权限".into(),
        429 => "云端请求太频繁，请稍后再试".into(),
        _ if code.is_empty() => format!("云端识别失败（HTTP {status}）"),
        _ => format!("云端识别失败（{code}）"),
    }
}

/// 16 kHz 单声道 16 位 WAV。
fn wav(pcm: &[f32]) -> Vec<u8> {
    let bytes = pcm.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for s in pcm {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// 假的千问服务，给桌面和安卓核心的测试用：每个请求等 `delay` 再回 `reply`。返回地址和收到的请求正文。
#[doc(hidden)]
pub fn fake_server(status: u16, reply: &str, delay: Duration) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (log, reply) = (seen.clone(), reply.to_string());
    std::thread::spawn(move || {
        for conn in server.incoming().flatten() {
            let (log, reply) = (log.clone(), reply.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(conn);
                let (mut head, mut len) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) < 3 {
                        break;
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        len = n.trim().parse().unwrap_or(0);
                    }
                    head += &line;
                }
                let mut body = vec![0; len];
                let _ = r.read_exact(&mut body);
                log.lock().unwrap().push(head + &String::from_utf8_lossy(&body));
                std::thread::sleep(delay);
                let _ = write!(
                    r.get_mut(),
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            });
        }
    });
    (url, seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(seconds: usize) -> Vec<f32> {
        (0..seconds * 16_000).map(|i| (i as f32 * 0.09).sin() * 0.2).collect()
    }

    fn at(url: String) -> CloudAsr {
        CloudAsr { when: When::Always, key: " k ".into(), vocab: vec!["VioRelay".into()], url: Some(url), ..Default::default() }
    }

    #[test]
    fn request_matches_the_documented_shape() {
        let (url, seen) = fake_server(200, r#"{"text":" 你好。 "}"#, Duration::ZERO);
        assert_eq!(at(url).transcribe(&voice(1)).unwrap().0, "你好。");
        let req = seen.lock().unwrap()[0].clone();
        assert!(req.to_lowercase().contains("authorization: bearer k\r\n"), "{}", &req[..300]);
        let body: serde_json::Value = serde_json::from_str(&req[req.find('{').unwrap()..]).unwrap();
        assert_eq!(body["model"], MODEL);
        assert_eq!(body["parameters"]["vocabulary"]["VioRelay"], 3);
        assert_eq!(body["parameters"]["acoustic_scene"], "near_field");
        let data = body["input"]["messages"][0]["content"][0]["input_audio"]["data"].as_str().unwrap();
        let wav = base64::engine::general_purpose::STANDARD.decode(data.strip_prefix("data:audio/wav;base64,").unwrap()).unwrap();
        assert_eq!(wav.len(), 44 + 32_000);
    }

    #[test]
    fn errors_say_what_to_fix_and_are_not_repeated() {
        let (url, seen) = fake_server(401, r#"{"code":"InvalidApiKey"}"#, Duration::ZERO);
        let Err(e) = at(url).piece(&voice(2), false) else { panic!() };
        assert!(e.contains("Key"), "{e}");
        assert_eq!(seen.lock().unwrap().len(), 1);
        let (url, _) = fake_server(400, r#"{"code":"Arrearage"}"#, Duration::ZERO);
        assert!(at(url).transcribe(&voice(1)).unwrap_err().contains("欠费"));
    }

    #[test]
    fn no_words_is_empty_and_a_dropped_connection_is_sent_again() {
        let (url, _) = fake_server(400, r#"{"code":"CLIENT_ERROR","message":"ASR_RESPONSE_HAVE_NO_WORDS"}"#, Duration::ZERO);
        assert!(at(url.clone()).probe().is_ok());
        assert!(at(url).whole(&voice(2)).unwrap().is_empty());
        // 前两次直接掐断，第三次才转给正常的服务。
        let (good, _) = fake_server(200, r#"{"text":"好"}"#, Duration::ZERO);
        let good = good.trim_start_matches("http://").trim_end_matches('/').to_string();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let flaky = format!("http://{}/", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for (i, conn) in server.incoming().flatten().enumerate() {
                if i < 2 {
                    continue;
                }
                let up = std::net::TcpStream::connect(&good).unwrap();
                let (mut a, mut b) = (conn.try_clone().unwrap(), up.try_clone().unwrap());
                std::thread::spawn(move || std::io::copy(&mut a, &mut b));
                let (mut up, mut conn) = (up, conn);
                let _ = std::io::copy(&mut up, &mut conn);
                let _ = conn.shutdown(std::net::Shutdown::Both);
            }
        });
        assert_eq!(at(flaky).transcribe(&voice(1)).unwrap().0, "好");
    }

    #[test]
    fn silence_never_leaves_the_device() {
        let (url, seen) = fake_server(200, r#"{"text":"幻听"}"#, Duration::ZERO);
        assert!(at(url).whole(&vec![0.0; 48_000]).unwrap().is_empty());
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn long_audio_is_split_without_gaps_and_stays_under_the_limit() {
        let pcm = voice(400);
        let parts = chunks(&pcm);
        assert!(parts.len() >= 5);
        assert_eq!((parts[0].0, parts.last().unwrap().1), (0, pcm.len()));
        for w in parts.windows(2) {
            assert!(w[1].0 < w[0].1, "{w:?}");
        }
        assert!(parts.iter().all(|(a, b)| b - a <= 82 * 16_000));
    }
}
