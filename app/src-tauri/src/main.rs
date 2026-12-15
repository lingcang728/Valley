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
    // 评测脚本复用生产护栏（见 polish::guard_stdin）。
    if args.get(1).is_some_and(|a| a == "--guard") {
        valley_lib::polish::guard_stdin();
        return;
    }
    // 同一个程序带 --engine 启动就是推理进程（见 engine.rs）。
    if args.get(1).is_some_and(|a| a == "--engine") && args.len() >= 4 {
        valley_lib::engine::serve(std::path::Path::new(&args[2]), std::path::Path::new(&args[3]));
        return;
    }
    valley_lib::run();
}
