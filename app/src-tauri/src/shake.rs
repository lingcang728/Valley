//! 只累计折返幅度和时间。单向划过、一次回移和小幅抖动不会触发。
#[derive(Default)]
struct Axis {
    origin: i32,
    tip: i32,
    strokes: u8,
}

impl Axis {
    fn sample(&mut self, pos: i32, span: i32) -> bool {
        let forward = (self.tip - self.origin).signum();
        let delta = pos - self.tip;
        if self.strokes == 0 {
            if (pos - self.origin).abs() >= span {
                self.strokes = 1;
                self.tip = pos;
            }
        } else if delta.signum() == forward {
            self.tip = pos;
        } else if delta.abs() >= span {
            self.origin = self.tip;
            self.tip = pos;
            self.strokes += 1;
        }
        self.strokes >= 6
    }
}

#[derive(Default)]
pub(crate) struct Shake {
    axes: [Axis; 2],
    start: Option<u64>,
    last: u64,
    until: u64,
    span: i32,
}

impl Shake {
    pub fn ready(&self, now: u64) -> bool {
        now >= self.until && now.saturating_sub(self.last) >= 10
    }

    pub fn reset(&mut self) {
        self.start = None;
    }

    pub fn sample(&mut self, now: u64, pos: [i32; 2], dpi: impl FnOnce() -> u32) -> bool {
        if !self.ready(now) {
            return false;
        }
        if self.start.is_none_or(|s| now - s > 780) || now - self.last > 160 {
            self.start = Some(now);
            self.span = (88 * dpi().max(96) / 96) as i32;
            self.axes = pos.map(|p| Axis {
                origin: p,
                tip: p,
                strokes: 0,
            });
        }
        self.last = now;
        // 三个完整来回，每一程至少 88 个逻辑像素。
        let span = self.span;
        if self.axes[0].sample(pos[0], span) || self.axes[1].sample(pos[1], span) {
            self.until = now + 3500;
            self.reset();
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shake_requires_fast_reversals_and_has_cooldown() {
        for axis in 0..2 {
            for (path, dt, dpi, hits) in [
                ([0, 100, 200, 300, 400, 500, 600], 75, 96, 0),
                ([0, 75, 0, 75, 0, 75, 0], 75, 96, 0),
                ([0, 120, 0, 120, 0, 120, 0], 75, 144, 0),
                ([0, 150, 0, 150, 0, 4, 8], 75, 96, 0),
                ([0, 150, 0, 150, 0, 150, 0], 145, 96, 0),
                ([0, 150, 0, 150, 0, 150, 0], 75, 144, 1),
            ] {
                let mut s = Shake::default();
                let mut count = 0;
                for (i, value) in path.into_iter().enumerate() {
                    let mut point = [-500, -500];
                    point[axis] += value;
                    count += usize::from(s.sample(20 + i as u64 * dt, point, || dpi));
                }
                assert_eq!(count, hits);
                if count == 1 {
                    assert!(!s.ready(1000));
                }
            }
        }
    }
}
