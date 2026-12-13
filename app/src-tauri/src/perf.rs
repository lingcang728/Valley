//! 非界面、离线的热路径基准。只用合成波形和项目自带词表，不打开设备或用户配置。
//! cargo test --release --lib perf::hot_paths -- --ignored --nocapture --test-threads=1
use crate::{audio, dict, polish::guard};
use std::hint::black_box;
use std::time::Instant;

#[test]
#[ignore = "simulate a busy worker without running a model"]
fn cancel_dispatch() {
    use crate::{Ev, Finishing};
    let (tx, events) = crossbeam_channel::unbounded();
    let (start, ready) = crossbeam_channel::bounded(0);
    let (stamp, sent) = crossbeam_channel::bounded(1);
    let (_sender, waiting) = crossbeam_channel::bounded::<()>(1);
    let mut delays = Vec::new();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while ready.recv().is_ok() {
                let now = Instant::now();
                tx.send(Ev::CapsuleCancel).unwrap();
                stamp.send(now).unwrap();
            }
        });
        let mut finish = Finishing { events: &events, esc_raw: false, raw: false };
        for _ in 0..101 {
            start.send(()).unwrap();
            assert!(finish.wait(&waiting, false).is_err());
            let end = Instant::now();
            delays.push(end.duration_since(sent.recv().unwrap()).as_nanos());
        }
        drop(start);
    });
    delays.sort_unstable();
    println!("cancel event to controller n=101 p50={}ns p95={}ns", delays[50], delays[95]);
}

fn measure<T>(label: &str, mut f: impl FnMut() -> T) {
    for _ in 0..3 {
        black_box(f());
    }
    let mut times = [0u128; 41];
    for elapsed in &mut times {
        let t = Instant::now();
        black_box(f());
        *elapsed = t.elapsed().as_nanos();
    }
    times.sort_unstable();
    println!("{label} p50={}ns p95={}ns", times[20], times[38]);
}

#[test]
#[ignore = "run separately on an idle machine"]
fn hot_paths() {
    for rate in [48000u32, 44100] {
        let input: Vec<f32> = (0..rate * 10)
            .map(|i| (i as f32 * 0.075).sin() * 0.05)
            .collect();
        let pcm = audio::resample(&input, rate);
        let hash = pcm
            .iter()
            .fold(0u64, |h, x| h.rotate_left(7) ^ x.to_bits() as u64);
        println!("{rate} samples={} hash={hash:016x}", pcm.len());
        measure(&format!("resample-{rate}"), || {
            audio::resample(black_box(&input), rate)
        });
        if rate == 48000 {
            measure("prepare-10s", || audio::prepare_for_asr(black_box(&pcm)));
        }
    }
    let source: serde_json::Value =
        serde_json::from_str(include_str!("../../src/data/starter-dictionary.json")).unwrap();
    let entries: Vec<_> = source["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| dict::AliasEntry {
            canonical: e["term"].as_str().unwrap().to_string(),
            aliases: Vec::new(),
        })
        .collect();
    let matcher = dict::Matcher::build(&entries);
    let mixed = "先检查 Cloud Atlas SoundRelay Liquid Class 和 Claude Code，再看 Deep Seek v4 flash、Typeles、Grok Build、Open API、GitHub、Windows Power Shell、Android Studio。";
    let (aliased, _) = matcher.apply(mixed);
    println!("candidates={:?}", matcher.candidates_for(&aliased, 12));
    measure("candidates-mixed", || {
        matcher.candidates_for(black_box(&aliased), 12)
    });
    let a: Vec<_> = mixed.repeat(2).chars().collect();
    let b: Vec<_> = aliased.repeat(2).chars().collect();
    measure("guard-diff", || {
        guard::edit_ops(black_box(&a), black_box(&b))
    });
    // 同文检查快于系统时钟分辨率，分开持有两份文本，按每批 100 次计时。
    let copy = mixed.to_owned();
    measure("guard-unchanged-100", || {
        for _ in 0..100 {
            black_box(guard::check_with_terms(
                black_box(mixed),
                black_box(&copy),
                &[],
                &[],
            ));
        }
    });
}
