//! 识别前后的声音处理：长口述按停顿切段、轻声增强、有没有人声、单段识别的重试、重复循环塌陷。
//! 输入都是 f32 单声道样本，桌面端和安卓端共用。

use std::time::Instant;

// ------------------------------------------------------------------ 长口述停顿切段

pub const SEGMENT_SECONDS: usize = 35;
/// 什么时候可以切段，单位都是 20 毫秒的帧。
#[derive(Debug, Clone, Copy)]
pub struct Cuts {
    /// 超过这么长才开始找停顿。
    pub segment: usize,
    /// 超过这么长，短停顿也切。
    pub soft: usize,
    /// 超过这么长，没有停顿也切在最安静处。
    pub hard: usize,
}

impl Cuts {
    pub const DESKTOP: Cuts = Cuts { segment: SEGMENT_SECONDS * 50, soft: 40 * 50, hard: 46 * 50 };
    /// 2026-12-24 bench_ls200 100 条长录音四组单变量对照定为 28/34/40 秒：
    /// 12/16/20 整理后 cer_core 40.49%（落后桌面 3.79 pp）；28/34/40 降至 37.45%（距桌面 0.75 pp，专名命中率 90.40%），
    /// 真实分布中位尾段等待仅 +0.67s，兼顾准确率与等待时间。
    pub const PHONE: Cuts = Cuts { segment: 28 * 50, soft: 34 * 50, hard: 40 * 50 };

    pub const fn from_secs(segment: usize, soft: usize, hard: usize) -> Self {
        Self { segment: segment * 50, soft: soft * 50, hard: hard * 50 }
    }
}

/// 后一段多带 1.2 秒前一段的末尾。
pub const OVERLAP_FRAMES: usize = 60;

/// 停麦后尾段同样带上前一段末尾的样本数（原采样率）。
pub fn overlap_samples(rate: u32) -> usize {
    OVERLAP_FRAMES * (rate as usize / 50).max(1)
}

/// 超过 35 秒回看最近 10 秒找连续停顿切段，留给两边充足静音防切字：
/// - 35..=40s：要求 23 帧（460ms）清晰长停顿；
/// - 40..=46s：连续快语速未出现长停顿时，放宽到 12 帧（240ms）自然换气停顿；
/// - > 46s：仍有明确语音起伏但无换气停顿时，切在最近 10 秒内最安静的 8 帧（160ms）谷底，
///   避免拖成 75~80 秒巨段导致停麦后尾段识别久等。
pub fn should_cut_frames(dbs: &[f32]) -> Option<usize> {
    cut_frames(dbs, Cuts::DESKTOP)
}

pub fn cut_frames(dbs: &[f32], cuts: Cuts) -> Option<usize> {
    const PAUSE: usize = 23;
    const SOFT_PAUSE: usize = 12;
    const VALLEY_WIN: usize = 8;
    let n = dbs.len();
    if n <= cuts.segment { return None; }
    let mut sorted = dbs[n - cuts.segment..].to_vec();
    sorted.sort_unstable_by(f32::total_cmp);
    let voice = sorted[cuts.segment * 9 / 10];
    let mut floor = sorted[cuts.segment / 10];
    // 连续说话时，唯一的停顿可能连总长的 2% 都不到。
    if voice - floor < 6.0 { floor = sorted[PAUSE - 1]; }
    if voice - floor < 6.0 && voice > -80.0 { return None; }
    let threshold = (floor + ((voice - floor) * 0.25).min(5.0)).max(-80.0);
    let need_pause = if n > cuts.soft { SOFT_PAUSE } else { PAUSE };
    let win_start = n - 500;
    let mut end = n;
    for i in (win_start..n).rev() {
        if dbs[i] > threshold {
            end = i;
        } else if end - i >= need_pause {
            let start = dbs[win_start..i].iter().rposition(|&v| v > threshold)
                .map_or(win_start, |j| win_start + j + 1);
            return Some((start + end) / 2);
        }
    }
    if n > cuts.hard {
        let mut best_idx = win_start;
        let mut sum: f32 = dbs[win_start..win_start + VALLEY_WIN].iter().sum();
        let mut best_sum = sum;
        for i in (win_start + 1)..=(n - VALLEY_WIN) {
            sum += dbs[i + VALLEY_WIN - 1] - dbs[i - 1];
            if sum < best_sum {
                best_sum = sum;
                best_idx = i;
            }
        }
        return Some(best_idx + VALLEY_WIN / 2);
    }
    None
}

/// 兼容单测和外部调用：直接从原始样本检测切段点。
pub fn should_cut_segment(raw: &[f32], rate: u32) -> Option<usize> {
    cut_segment(raw, rate, Cuts::DESKTOP)
}

pub fn cut_segment(raw: &[f32], rate: u32, cuts: Cuts) -> Option<usize> {
    if rate == 0 {
        return None;
    }
    let frame_len = (rate as usize / 50).max(1);
    let n_frames = raw.len() / frame_len;
    let mut dbs = Vec::with_capacity(n_frames);
    for i in 0..n_frames {
        let f = &raw[i * frame_len..(i + 1) * frame_len];
        let rms = (f.iter().map(|x| x * x).sum::<f32>() / f.len() as f32).sqrt();
        dbs.push(20.0 * rms.max(1e-6).log10());
    }
    cut_frames(&dbs, cuts).map(|cf| (cf * frame_len).min(raw.len()))
}

// ------------------------------------------------------------------ 轻声语音增强管线（16 kHz）

#[derive(Debug, Clone)]
pub struct PreparedAudio {
    pub pcm: Vec<f32>,
    pub gain_db: f32,
    pub speech_db: f32,
    pub floor_db: f32,
}

/// 二阶 Butterworth 高通滤波器（fc = 75 Hz @ 16 kHz）：
/// 滤除直流偏置、50/60 Hz 电流声、桌面震动、喷麦低频冲击和风扇低频嗡鸣，完全保留人声基频与轻声辅音细节。
fn highpass_75hz(pcm: &[f32], out: &mut Vec<f32>) {
    // 1. 先扣全局 DC 均值，避免滤波器起振瞬态
    let mean = (pcm.iter().map(|&x| x as f64).sum::<f64>() / pcm.len() as f64) as f32;
    // 2. 二阶 Butterworth 高通 (fc=75Hz, fs=16000Hz, Q=1/sqrt(2))
    let w0 = 2.0 * std::f64::consts::PI * 75.0 / 16000.0;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / std::f64::consts::SQRT_2;
    let a0 = 1.0 + alpha;
    let b0 = ((1.0 + cos_w0) * 0.5 / a0) as f32;
    let b1 = (-(1.0 + cos_w0) / a0) as f32;
    let b2 = b0;
    let a1 = (-2.0 * cos_w0 / a0) as f32;
    let a2 = ((1.0 - alpha) / a0) as f32;

    let (mut x1, mut x2, mut y1, mut y2) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for &raw in pcm {
        let x0 = raw - mean;
        let y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;
        out.push(y0);
    }
}

/// 软拐点透明限幅器：|x| <= 0.82 完全线性无失真，高于 0.82 平滑压缩到 0.98 以内，防爆音削波。
#[inline]
fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.82;
    const HEADROOM: f32 = 0.16; // 0.82 + 0.16 = 0.98
    let a = x.abs();
    if a <= KNEE {
        x
    } else {
        x.signum() * (KNEE + HEADROOM * ((a - KNEE) / HEADROOM).tanh())
    }
}

/// 把 16 kHz 单声道语音整理到 Cohere 最佳声学工作区，专门解决轻声说话漏字与同音混淆：
/// 1. 75 Hz 高通去低频噪声与直流；
/// 2. 静音/纯平稳风扇噪声防幻觉闸门（返回 None 表示无有效语音）；
/// 3. 语音感知自适应响度归一化（目标 -18 dBFS，最高 +28 dB，保留底噪限制）+ 软拐点限幅；
/// 4. 首尾 160 ms 静音缓冲（含 8 ms 微淡入淡出防脉冲），显著改善 Conformer 句首/句尾辅音识别。
pub fn prepare_for_asr(pcm_16k: &[f32]) -> Option<PreparedAudio> {
    if pcm_16k.len() < 1600 {
        return None;
    }
    // 在最终送给识别器的缓冲区内处理，头尾各留 160ms。
    const PAD: usize = 2560;
    let mut padded = Vec::with_capacity(pcm_16k.len() + PAD * 2);
    padded.resize(PAD, 0.0);
    highpass_75hz(pcm_16k, &mut padded);
    let clean = &mut padded[PAD..];

    // 20 ms = 320 样本一帧
    const FRAME: usize = 320;
    let n_frames = clean.len() / FRAME;
    if n_frames == 0 {
        return None;
    }
    let mut dbs = Vec::with_capacity(n_frames);
    let mut peak = 0.0f32;
    for i in 0..n_frames {
        let f = &clean[i * FRAME..(i + 1) * FRAME];
        let mut sq = 0.0f32;
        for &s in f {
            peak = peak.max(s.abs());
            sq += s * s;
        }
        let rms = (sq / FRAME as f32).sqrt();
        dbs.push(20.0 * rms.max(1e-6).log10());
    }

    let mut sorted = dbs;
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let floor_db = sorted[((sorted.len() - 1) as f64 * 0.15).round() as usize];
    let p90_db = sorted[((sorted.len() - 1) as f64 * 0.90).round() as usize];

    // 静音与极低平坦底噪防幻觉闸门（轻声哪怕 -48 dBFS，只要比底噪高 6 dB 以上绝不误杀）
    if peak < 0.0006 {
        return None;
    }
    if p90_db < -54.0 && (p90_db - floor_db) < 3.5 {
        return None;
    }

    // 估算有效人声电平：优先取高出底噪 5 dB 的有声帧；若全段都在轻声说话则取能量最高的 35% 帧。
    let first = sorted.partition_point(|&d| d <= floor_db + 5.0);
    let start = if sorted.len() - first < 3 { sorted.len() * 65 / 100 } else { first };
    let active = &sorted[start..];
    let speech_db = active[active.len() * 60 / 100];

    // 目标人声 RMS -18 dBFS；只对偏轻声音提升，正常音量（>= -18 dBFS）不动；
    // 同时限制底噪抬升后不超过 -34 dBFS（底噪较高环境仍保证至少 6 dB 轻声补偿余量）。
    const TARGET_DB: f32 = -18.0;
    const MAX_GAIN_DB: f32 = 28.0;
    let raw_need = (TARGET_DB - speech_db).clamp(0.0, MAX_GAIN_DB);
    let noise_cap = (-34.0 - floor_db).clamp(6.0, MAX_GAIN_DB);
    let gain_db = if raw_need > 1.0 { raw_need.min(noise_cap) } else { 0.0 };

    if gain_db > 0.1 {
        let gain = 10.0f32.powf(gain_db / 20.0);
        for s in clean.iter_mut() {
            *s = soft_limit(*s * gain);
        }
    } else if peak > 0.98 {
        for s in clean.iter_mut() {
            *s = soft_limit(*s);
        }
    }

    // 首尾 8ms 微淡入淡出，消除截断爆点
    let fade = 128.min(clean.len() / 4);
    for i in 0..fade {
        let w = i as f32 / fade as f32;
        clean[i] *= w;
        let tail = clean.len() - 1 - i;
        clean[tail] *= w;
    }

    // 首尾各补 160 ms（2560 样本）静音缓冲，给 Conformer 编码器留出边界上下文
    padded.resize(padded.len() + PAD, 0.0);

    Some(PreparedAudio {
        pcm: padded,
        gain_db,
        speech_db,
        floor_db,
    })
}

/// Look at the original waveform too. A quiet but varying syllable should
/// survive the high-pass gate, while digital silence and flat noise stay silent.
pub fn possible_speech(raw: &[f32]) -> bool {
    let mut min = f32::INFINITY;
    let mut max = 0f32;
    let mut active = 0;
    for frame in raw.chunks(320) {
        let mean = frame.iter().sum::<f32>() / frame.len() as f32;
        let power = frame.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / frame.len() as f32;
        min = min.min(power);
        max = max.max(power);
        if power > 1e-8 { active += 1; }
    }
    active > 0 && (max > 1e-5 || max > 3.0 * min || raw.len() < 1600)
}

// ------------------------------------------------------------------ 单段识别

#[derive(Debug)]
pub struct Piece {
    pub text: String,
    pub ms: u64,
    pub gain_db: f32,
}

/// 一段音频识别后的结果。`Empty` 表示引擎健康跑完、确认没有可交付文字（静音、按键/鼠标声、呼吸声），
/// 与引擎真报错（`Err`）严格区分；`Deferred` 只用于录音中途实时切段时波形疑似有轻声但引擎空输出，
/// 留给停麦后的尾段再试一次（不推进切段游标）。
#[derive(Debug)]
pub enum Decoded {
    Piece(Piece),
    Empty,
    Deferred,
}

// Only an unambiguous silence may commit without a transcript. Keep the original
// samples available for a second pass when the conditioned signal was rejected.
pub fn decode_piece_mode(
    raw: &[f32],
    is_live_cut: bool,
    mut decode: impl FnMut(&[f32]) -> Result<(String, u64), String>,
) -> Result<Decoded, String> {
    if raw.is_empty() {
        return Ok(Decoded::Empty);
    }
    let prepared = prepare_for_asr(raw);
    if prepared.is_none() && !possible_speech(raw) {
        return Ok(Decoded::Empty);
    }
    let start = Instant::now();
    let mut confirmed_quiet_empty = false;
    if let Some(prep) = prepared {
        match decode(&prep.pcm) {
            Ok((text, ms)) => {
                if !text.trim().is_empty() {
                    return Ok(Decoded::Piece(Piece { text, ms, gain_db: prep.gain_db }));
                }
                // 增强后已经确认空输出，且电平很低（轻微按键/环境声，非大声削波失真）：
                // 不必再浪费几百毫秒跑一遍未增强的原始音频。
                if prep.speech_db < -38.0 && prep.gain_db > 0.0 {
                    confirmed_quiet_empty = true;
                }
            }
            Err(_) => {
                // 第一遍失败（超时/取消/进程退出）时仍保留一次原音兜底；原音也失败则由下面向上传播。
            }
        }
    }
    if !confirmed_quiet_empty {
        let (text, _) = decode(raw)?;
        if !text.trim().is_empty() {
            return Ok(Decoded::Piece(Piece {
                text,
                ms: start.elapsed().as_millis() as u64,
                gain_db: 0.0,
            }));
        }
    }
    if is_live_cut && possible_speech(raw) {
        return Ok(Decoded::Deferred);
    }
    Ok(Decoded::Empty)
}

/// 停麦后的尾段、整段短录音：引擎健康返回空串一律当作无人声（`Ok(None)`），绝不伪装成引擎报错。
pub fn decode_piece(
    raw: &[f32],
    decode: impl FnMut(&[f32]) -> Result<(String, u64), String>,
) -> Result<Option<Piece>, String> {
    match decode_piece_mode(raw, false, decode)? {
        Decoded::Piece(piece) => Ok(Some(piece)),
        Decoded::Empty | Decoded::Deferred => Ok(None),
    }
}

/// 应用层重复循环保护：
/// 1. 任何长度 2..=24 字符的连续重复 >= 3 次（如 `queenqueenqueen`、`这个这个这个这个`）立刻塌陷为 1 次；
/// 2. 长度 >= 5 的连续拉丁词无空格紧挨着重复 >= 2 次（如 `typresstypress`）塌陷为 1 次。
pub fn collapse_asr_loops(input: &str) -> String {
    let mut chars: Vec<char> = input.chars().collect();
    if chars.len() < 6 {
        return input.to_string();
    }
    // 1. 通用 3 次及以上循环塌陷（从长周期往短周期扫，先把整句/整词循环压扁）
    for period in (2..=24).rev() {
        if chars.len() < period * 3 {
            continue;
        }
        let mut out = Vec::with_capacity(chars.len());
        let mut i = 0;
        while i < chars.len() {
            if i + period * 3 <= chars.len()
                && chars[i..i + period] == chars[i + period..i + period * 2]
                && chars[i..i + period] == chars[i + period * 2..i + period * 3]
            {
                let pat = &chars[i..i + period];
                out.extend_from_slice(pat);
                let mut j = i + period;
                while j + period <= chars.len() && &chars[j..j + period] == pat {
                    j += period;
                }
                i = j;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        chars = out;
    }
    // 2. 拉丁字母无空格贴连重复 2 次（>= 5 字母，如 typresstypress → typress），不伤英文正常叠词
    for period in (5..=16).rev() {
        if chars.len() < period * 2 {
            continue;
        }
        let mut out = Vec::with_capacity(chars.len());
        let mut i = 0;
        while i < chars.len() {
            if i + period * 2 <= chars.len()
                && chars[i..i + period].iter().all(|c| c.is_ascii_alphabetic())
                && chars[i..i + period]
                    .iter()
                    .zip(&chars[i + period..i + period * 2])
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
            {
                let pat = &chars[i..i + period];
                out.extend_from_slice(pat);
                let mut j = i + period;
                while j + period <= chars.len()
                    && chars[j..j + period]
                        .iter()
                        .zip(pat)
                        .all(|(a, b)| a.eq_ignore_ascii_case(b))
                {
                    j += period;
                }
                i = j;
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        chars = out;
    }
    chars.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voiced(seconds: usize) -> Vec<f32> {
        (0..seconds * 16000).map(|i| (i as f32 * 0.09).sin() * 0.2).collect()
    }

    #[test]
    fn phone_cuts_at_the_pause_after_twenty_eight_seconds() {
        let mut pcm = voiced(32);
        pcm[27 * 16000..27 * 16000 + 9600].fill(0.0);
        assert_eq!(cut_segment(&pcm[..28 * 16000], 16000, Cuts::PHONE), None);
        assert_eq!(cut_segment(&pcm[..29 * 16000], 16000, Cuts::PHONE), Some(27 * 16000 + 4800));
        assert_eq!(cut_segment(&pcm, 16000, Cuts::DESKTOP), None);
    }

    #[test]
    fn phone_never_lets_a_segment_run_past_the_hard_cap() {
        let mut pcm = voiced(41);
        for (i, s) in pcm.iter_mut().enumerate() {
            *s *= 0.6 + 0.4 * ((i / 1600) % 3) as f32;
        }
        assert!(cut_segment(&pcm, 16000, Cuts::PHONE).is_some());
    }
}
