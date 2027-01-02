//! 用系统自带的 Media Foundation 读各种音视频、把录完的 WAV 压成 m4a，不另带编解码库。
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use windows::core::HSTRING;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use super::cut::RATE;

type Result<T> = std::result::Result<T, String>;
fn bad(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct Session(bool);
impl Session {
    fn open() -> Result<Self> {
        unsafe {
            // 这两个 DLL 是延迟加载的，缺了还去调会直接崩，先看在不在。
            use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
            for dll in [windows::core::w!("mfplat.dll"), windows::core::w!("mfreadwrite.dll")] {
                LoadLibraryExW(dll, None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|_| "这台电脑没装 Windows 媒体组件，先在「可选功能」里装上媒体功能包")?;
            }
            let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            MFStartup(MF_VERSION, MFSTARTUP_LITE).map_err(bad)?;
            Ok(Self(com))
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            if self.0 {
                CoUninitialize();
            }
        }
    }
}

/// 一块一块接着来的声音转成 16 kHz：每块都带着前后一点上下文算，接缝处不会咔哒响。
pub struct Resampler {
    rate: u32,
    frame: usize,
    buf: Vec<f32>,
}
const BEFORE: usize = 5;
impl Resampler {
    pub fn new(rate: u32) -> Self {
        let frame = (rate / 100).max(1) as usize;
        Self { rate, frame, buf: vec![0.0; frame * BEFORE] }
    }

    pub fn push(&mut self, pcm: &[f32]) -> Vec<f32> {
        if self.rate == RATE as u32 {
            return pcm.to_vec();
        }
        self.buf.extend_from_slice(pcm);
        self.pull(1)
    }

    fn pull(&mut self, after: usize) -> Vec<f32> {
        const OUT: usize = RATE / 100;
        let have = self.buf.len() / self.frame;
        if have <= BEFORE + after {
            return Vec::new();
        }
        let n = have - BEFORE - after;
        let mut out = crate::audio::resample(&self.buf[..have * self.frame], self.rate);
        out.resize(have * OUT, 0.0);
        self.buf.drain(..n * self.frame);
        out[BEFORE * OUT..(BEFORE + n) * OUT].to_vec()
    }

    pub fn finish(mut self) -> Vec<f32> {
        if self.rate == RATE as u32 {
            return Vec::new();
        }
        let pad = (self.frame - self.buf.len() % self.frame) % self.frame;
        self.buf.extend(std::iter::repeat_n(0.0, pad));
        self.pull(0)
    }
}

/// 读出音轨，转成 16 kHz 单声道，一块一块交给 [each]。
pub fn decode(path: &Path, mut each: impl FnMut(&[f32]) -> Result<()>) -> Result<()> {
    let _s = Session::open()?;
    let none = |_| "这个文件里没有能读的声音".to_string();
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None).map_err(none)?;
        let audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).map_err(none)?;
        reader.SetStreamSelection(audio, true).map_err(none)?;
        let want = MFCreateMediaType().map_err(bad)?;
        want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(bad)?;
        want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).map_err(bad)?;
        want.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(bad)?;
        reader.SetCurrentMediaType(audio, None, &want).map_err(none)?;
        let got = reader.GetCurrentMediaType(audio).map_err(none)?;
        let rate = got.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).map_err(none)?;
        let channels = got.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).map_err(none)?.max(1) as usize;
        let mut rs = Resampler::new(rate);
        loop {
            let (mut flags, mut sample) = (0u32, None);
            reader.ReadSample(audio, 0, None, Some(&mut flags), None, Some(&mut sample)).map_err(|e| format!("文件读到一半坏了：{e}"))?;
            if let Some(s) = sample {
                let buf = s.ConvertToContiguousBuffer().map_err(bad)?;
                let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
                buf.Lock(&mut p, None, Some(&mut n)).map_err(bad)?;
                let bytes = std::slice::from_raw_parts(p, n as usize);
                let mono: Vec<f32> = bytes
                    .chunks_exact(2 * channels)
                    .map(|f| f.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).sum::<f32>() / channels as f32)
                    .collect();
                let _ = buf.Unlock();
                each(&rs.push(&mono))?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        each(&rs.finish())
    }
}

/// 压成 96 kbps 的 m4a，一小时约 43 MB。AAC 编码器只收 44.1 / 48 kHz，所以先抬到 48 kHz。
pub fn encode(wav: &Path, out: &Path) -> Result<()> {
    let _s = Session::open()?;
    let mut src = WavReader::open(wav)?;
    unsafe {
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(out.as_os_str()), None, None).map_err(bad)?;
        let kind = |sub: &windows::core::GUID, per_sec: u32| -> windows::core::Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            t.SetGUID(&MF_MT_SUBTYPE, sub)?;
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 1)?;
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, per_sec)?;
            Ok(t)
        };
        let stream = writer.AddStream(&kind(&MFAudioFormat_AAC, 12_000).map_err(bad)?).map_err(bad)?;
        let pcm = kind(&MFAudioFormat_PCM, 96_000).map_err(bad)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2).map_err(bad)?;
        writer.SetInputMediaType(stream, &pcm, None).map_err(bad)?;
        writer.BeginWriting().map_err(bad)?;
        let (mut at, mut last) = (0i64, 0f32);
        loop {
            let chunk = src.read(RATE)?;
            if chunk.is_empty() {
                break;
            }
            let mut up = Vec::with_capacity(chunk.len() * 6);
            for &v in &chunk {
                for k in 1..=3 {
                    let x = last + (v - last) * k as f32 / 3.0;
                    up.extend_from_slice(&((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
                }
                last = v;
            }
            let buf = MFCreateMemoryBuffer(up.len() as u32).map_err(bad)?;
            let mut p = std::ptr::null_mut();
            buf.Lock(&mut p, None, None).map_err(bad)?;
            std::ptr::copy_nonoverlapping(up.as_ptr(), p, up.len());
            buf.Unlock().map_err(bad)?;
            buf.SetCurrentLength(up.len() as u32).map_err(bad)?;
            let sample = MFCreateSample().map_err(bad)?;
            sample.AddBuffer(&buf).map_err(bad)?;
            let long = chunk.len() as i64 * 10_000_000 / RATE as i64;
            sample.SetSampleTime(at).map_err(bad)?;
            sample.SetSampleDuration(long).map_err(bad)?;
            writer.WriteSample(stream, &sample).map_err(bad)?;
            at += long;
        }
        writer.Finalize().map_err(bad)
    }
}

// ------------------------------------------------------------------ 16 kHz 单声道 WAV

const HEAD: u64 = 44;

pub struct WavWriter {
    f: std::io::BufWriter<std::fs::File>,
    pub samples: usize,
}
impl WavWriter {
    pub fn create(path: &Path) -> Result<Self> {
        let mut f = std::fs::File::create(path).map_err(bad)?;
        // 长度先写成最大：中途断电也照样能从头读到尾。
        f.write_all(&head(u32::MAX - 36)).map_err(bad)?;
        Ok(Self { f: std::io::BufWriter::new(f), samples: 0 })
    }

    pub fn push(&mut self, pcm: &[f32]) -> Result<()> {
        for v in pcm {
            self.f.write_all(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).map_err(|_| "磁盘写不进去了")?;
        }
        self.samples += pcm.len();
        Ok(())
    }

    pub fn flush(&mut self) -> Result<()> {
        self.f.flush().map_err(|_| "磁盘写不进去了".into())
    }

    pub fn finish(mut self) -> Result<()> {
        self.flush()?;
        let f = self.f.get_mut();
        f.seek(SeekFrom::Start(0)).map_err(bad)?;
        f.write_all(&head((self.samples * 2) as u32)).map_err(bad)
    }
}

fn head(data: u32) -> [u8; HEAD as usize] {
    let mut h = [0u8; HEAD as usize];
    h[..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(data.saturating_add(36)).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&1u16.to_le_bytes());
    h[24..28].copy_from_slice(&(RATE as u32).to_le_bytes());
    h[28..32].copy_from_slice(&(RATE as u32 * 2).to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

/// 只读山谷自己写的那种 WAV，长度按文件大小算。
pub struct WavReader(std::io::BufReader<std::fs::File>);
impl WavReader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut f = std::io::BufReader::new(std::fs::File::open(path).map_err(|_| "录音文件不在了")?);
        f.seek(SeekFrom::Start(HEAD)).map_err(bad)?;
        Ok(Self(f))
    }
    pub fn skip(&mut self, samples: usize) -> Result<()> {
        self.0.seek(SeekFrom::Start(HEAD + samples as u64 * 2)).map(|_| ()).map_err(bad)
    }
    pub fn read(&mut self, n: usize) -> Result<Vec<f32>> {
        let mut b = Vec::with_capacity(n * 2);
        self.0.by_ref().take(n as u64 * 2).read_to_end(&mut b).map_err(bad)?;
        Ok(b.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect())
    }
}

pub fn samples(wav: &Path) -> usize {
    std::fs::metadata(wav).map(|m| m.len().saturating_sub(HEAD) as usize / 2).unwrap_or(0)
}

/// WAV 压成 m4a；压完时长对得上才删 WAV。
pub fn shrink(wav: &Path) -> Result<PathBuf> {
    let out = wav.with_extension("m4a");
    let part = wav.with_extension("part.m4a");
    let _ = std::fs::remove_file(&part);
    encode(wav, &part)?;
    let mut n = 0;
    decode(&part, |p| {
        n += p.len();
        Ok(())
    })?;
    let want = samples(wav);
    if n + RATE / 2 < want {
        let _ = std::fs::remove_file(&part);
        return Err("压缩后的录音不完整，先留着原来的".into());
    }
    std::fs::rename(&part, &out).map_err(bad)?;
    let _ = std::fs::remove_file(wav);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_resample_matches_one_shot() {
        for rate in [48_000u32, 44_100] {
            let x: Vec<f32> = (0..rate as usize * 2).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 0.5).collect();
            let whole = crate::audio::resample(&x, rate);
            let mut rs = Resampler::new(rate);
            let mut got: Vec<f32> = x.chunks(777).flat_map(|c| rs.push(c)).collect();
            got.extend(rs.finish());
            assert!(got.len().abs_diff(whole.len()) <= 320, "{} {}", got.len(), whole.len());
            let worst = got.iter().zip(&whole).skip(800).take(30_000).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst < 0.01, "{rate} {worst}");
        }
    }

    #[test]
    fn recording_survives_compression() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("a.wav");
        let mut w = WavWriter::create(&wav).unwrap();
        let x: Vec<f32> = (0..RATE * 3).map(|i| (i as f32 * 300.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.4).collect();
        w.push(&x).unwrap();
        w.finish().unwrap();
        let m4a = shrink(&wav).unwrap();
        assert!(!wav.exists());
        let mut back = Vec::new();
        decode(&m4a, |p| { back.extend_from_slice(p); Ok(()) }).unwrap();
        let rms = (back.iter().map(|v| v * v).sum::<f32>() / back.len() as f32).sqrt();
        assert!((rms - 0.28).abs() < 0.03, "{rms}");
        assert!(decode(&dir.path().join("none.mp3"), |_| Ok(())).is_err());
    }
}
