//! 结合芯片各核最高频率与 Linux `Cpus_allowed_list` 动态挑选推理绑核与有效线程数。
//! 独立于 Android FFI，可在主机 `cargo test` 上直接回归测试。

/// 解析 Linux `/proc/self/status` 中的 `Cpus_allowed_list`（如 `0-3,6-7`）。
pub fn parse_cpu_list(raw: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for part in raw.trim().split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((a, b)) = part.split_once('-') {
            if let (Ok(start), Ok(end)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
                if start <= end && end - start < 256 {
                    out.extend(start..=end);
                }
            }
        } else if let Ok(cpu) = part.parse::<usize>() {
            out.push(cpu);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// 结合硬件核心频率与当前内核 cpuset 允许的核心集合，挑出本次推理要绑定的核心与有效线程数：
/// - 正常允许全部 8 核时：取最高频的 `max_threads` 颗大核（天玑 9500 为 `cpu4..7`），返回 `(cores, 4)`；
/// - 若被系统 cpuset 限制（如后台仅允许 `cpu0-3` 或 `cpu0-1`）：只从当前允许的核心里选，
///   并把有效线程数压到 `allowed.len().min(max_threads)`，杜绝 `sched_setaffinity` 返回 `EINVAL`
///   以及超订核心导致的 `ggml_barrier` 忙等雪崩。
pub fn pick_active_cores(
    all_freqs: &[(usize, u64)],
    allowed: &[usize],
    max_threads: usize,
) -> (Vec<usize>, usize) {
    let max_threads = max_threads.max(1);
    let mut pool: Vec<(usize, u64)> = if allowed.is_empty() {
        all_freqs.to_vec()
    } else {
        all_freqs
            .iter()
            .copied()
            .filter(|(id, _)| allowed.binary_search(id).is_ok())
            .collect()
    };
    if pool.is_empty() {
        if allowed.is_empty() {
            return (Vec::new(), max_threads);
        }
        let eff = allowed.len().clamp(1, max_threads);
        let cores = if allowed.len() <= eff { allowed.to_vec() } else { Vec::new() };
        return (cores, eff);
    }
    let eff = pool.len().clamp(1, max_threads);
    let min_f = pool.iter().map(|&(_, f)| f).min().unwrap_or(0);
    let max_f = pool.iter().map(|&(_, f)| f).max().unwrap_or(0);
    // 频率高的优先，同频取编号更大的核（大核/超大核通常在更高编号）。
    pool.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    if pool.len() <= eff || max_f <= min_f {
        return (pool.into_iter().map(|(id, _)| id).collect(), eff);
    }
    (pool.into_iter().take(eff).map(|(id, _)| id).collect(), eff)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dimensity_9500() -> Vec<(usize, u64)> {
        vec![
            (0, 2_700_000),
            (1, 2_700_000),
            (2, 2_700_000),
            (3, 2_700_000),
            (4, 3_500_000),
            (5, 3_500_000),
            (6, 3_500_000),
            (7, 4_210_000),
        ]
    }

    #[test]
    fn parses_linux_cpu_lists() {
        assert_eq!(parse_cpu_list("0-7\n"), vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(parse_cpu_list("0-2,4,6-7"), vec![0, 1, 2, 4, 6, 7]);
        assert_eq!(parse_cpu_list("5"), vec![5]);
        assert_eq!(parse_cpu_list(""), Vec::<usize>::new());
    }

    #[test]
    fn picks_top_four_big_cores_when_unrestricted() {
        let allowed = parse_cpu_list("0-7");
        let (cores, eff) = pick_active_cores(&dimensity_9500(), &allowed, 4);
        assert_eq!(eff, 4);
        assert_eq!(cores, vec![7, 6, 5, 4]);
    }

    #[test]
    fn adapts_to_background_cpuset_without_oversubscription() {
        let freqs = dimensity_9500();
        let (cores4, eff4) = pick_active_cores(&freqs, &parse_cpu_list("0-3"), 4);
        assert_eq!(eff4, 4);
        assert_eq!(cores4, vec![3, 2, 1, 0]);

        let (cores2, eff2) = pick_active_cores(&freqs, &parse_cpu_list("0-1"), 4);
        assert_eq!(eff2, 2);
        assert_eq!(cores2, vec![1, 0]);

        let (cores3, eff3) = pick_active_cores(&freqs, &parse_cpu_list("0,4,7"), 4);
        assert_eq!(eff3, 3);
        assert_eq!(cores3, vec![7, 4, 0]);
    }

    #[test]
    fn falls_back_cleanly_when_sysfs_freqs_missing() {
        let (cores, eff) = pick_active_cores(&[], &parse_cpu_list("0-1"), 4);
        assert_eq!(eff, 2);
        assert_eq!(cores, vec![0, 1]);
    }
}
