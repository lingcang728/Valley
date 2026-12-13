//! 可选的停顿切段。阈值与自适应底噪参考 Hex v3.8.1 的 pause_segmenter.rs，
//! 见 docs/licenses/hex-runtime.md。只建议切点，不裁音、不跳过 ASR。
//! 全部位置是设备原采样率下的绝对 20ms 帧号，丢弃已提交 PCM 不重置检测器。

const MIN_PIECE: usize = 5 * 50;
const LONG_PIECE: usize = 18 * 50;
const SHORT_GAP: usize = 24; // 480ms
const GAP: usize = 33; // ceil(650ms / 20ms)

#[derive(Default)]
pub(super) struct Detector {
    floor: Option<f64>,
    last_voice: usize,
    quiet: usize,
    candidate: Option<Pause>,
}

struct Pause {
    voice: usize,
    end: usize,
    len: usize,
}

impl Detector {
    pub fn push(&mut self, end: usize, level: f64) {
        // 底噪立刻下降，每秒最多上升 3dB。语音与明确的静音之间有个不切段的灰区；
        // 即使底噪飘高，也不把 -60dBFS 的轻声判为停顿。
        if !level.is_finite() {
            self.quiet = 0;
            return;
        }
        let floor = self.floor.map_or(level, |v| level.min(v + 0.06)).max(-90.);
        self.floor = Some(floor);
        if level > (floor + 4.).clamp(-76., -66.) {
            if level > (floor + 12.).max(-55.) || level > -40. {
                self.last_voice = end;
            }
            self.quiet = 0;
            return;
        }
        self.quiet += 1;
        if self.last_voice > 0 && self.quiet >= SHORT_GAP {
            self.candidate = Some(Pause {
                voice: self.last_voice,
                end,
                len: self.quiet,
            });
        }
    }

    pub fn boundary(&self, from: usize) -> Option<usize> {
        let pause = self.candidate.as_ref()?;
        if pause.voice <= from {
            return None;
        }
        // 锁定首次满足条件的那一帧，不能让回调块大小或控制线程的轮询相位移动切点。
        let start = pause.end - pause.len;
        let normal = (from + MIN_PIECE).max(start + GAP);
        let long = (from + LONG_PIECE).max(start + SHORT_GAP);
        let sealed = normal.min(long);
        (pause.end >= sealed).then_some(start + (sealed - start) / 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(levels: &[(usize, f64)]) -> Detector {
        let mut d = Detector::default();
        let mut at = 0;
        for &(duration, level) in levels {
            for _ in 0..duration {
                at += 1;
                d.push(at, level);
            }
        }
        d
    }

    #[test]
    fn dictation_thresholds_and_midpoint_padding() {
        assert_eq!(feed(&[(215, -20.), (34, -90.)]).boundary(0), None);
        assert_eq!(feed(&[(250, -20.), (32, -90.)]).boundary(0), None);
        let d = feed(&[(250, -20.), (33, -90.), (2, -20.)]);
        assert_eq!(d.boundary(0), Some(266));
        assert_eq!(d.boundary(266), None); // 同一段静音绝不提交两次
        assert_eq!(feed(&[(875, -20.), (24, -90.)]).boundary(0), None);
        assert_eq!(feed(&[(876, -20.), (24, -90.)]).boundary(0), Some(888));
        assert_eq!(feed(&[(876, -20.), (23, -90.)]).boundary(0), None);
    }

    #[test]
    fn continuous_quiet_speech_and_ambiguous_frames_do_not_make_a_pause() {
        assert_eq!(feed(&[(250, -24.), (1000, -62.)]).boundary(0), None);
        assert_eq!(
            feed(&[(250, -24.), (22, -90.), (1, -60.), (22, -90.)]).boundary(0),
            None
        );
        assert_eq!(feed(&[(600, -95.)]).boundary(0), None);
        assert_eq!(feed(&[(600, -42.)]).boundary(0), None);
    }
}
