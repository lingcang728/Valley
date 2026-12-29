#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "--sync-typeless") {
        let Some(root) = std::env::var_os("APPDATA") else { std::process::exit(1); };
        valley_lib::config::init(std::path::PathBuf::from(root).join("local.valley.voice"));
        match valley_lib::history::sync(true) {
            Ok(n) => println!("{n}"),
            Err(e) => { eprintln!("{e}"); std::process::exit(1); }
        }
        return;
    }
    if args.get(1).is_some_and(|a| a == "--audit-aliases") {
        use valley_text::dict::{WordsFile, check_dangerous_hard_alias};
        let path = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("local.valley.voice/words.json");
        let mut risk = Vec::new();
        if path.exists() {
            let file: WordsFile = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            for w in &file.words {
                for alias in &w.aliases {
                    if check_dangerous_hard_alias(alias, &w.canonical) {
                        risk.push((alias.clone(), w.canonical.clone()));
                    }
                }
            }
        }
        println!("{}", serde_json::to_string(&risk).unwrap());
        return;
    }
    // 屏幕取词诊断：等几秒让你切到要测的窗口，再读一次前台窗口（只打印统计）。
    if args.get(1).is_some_and(|a| a == "--screen-probe") {
        let wait = args.get(3).and_then(|a| a.to_str()).and_then(|a| a.parse().ok()).unwrap_or(0u64);
        std::thread::sleep(std::time::Duration::from_secs(wait));
        valley_lib::screen_probe(args.get(2).and_then(|a| a.to_str()).unwrap_or(""));
        return;
    }
    // 评测走和正式版同一份文字管线（见 polish::pipeline_stdin）。可选第二个参数是数据目录。
    if args.get(1).is_some_and(|a| a == "--pipeline") {
        let dir = match args.get(2) {
            Some(d) => std::path::PathBuf::from(d),
            None => match std::env::var_os("APPDATA") {
                Some(root) => std::path::PathBuf::from(root).join("local.valley.voice"),
                None => std::process::exit(1),
            },
        };
        valley_lib::polish::pipeline_stdin(dir);
        return;
    }
    // 同一个程序带 --engine 启动就是推理进程（见 engine.rs）。
    if args.get(1).is_some_and(|a| a == "--engine") && args.len() >= 4 {
        valley_lib::engine::serve(std::path::Path::new(&args[2]), std::path::Path::new(&args[3]));
        return;
    }
    valley_lib::run();
}
