#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    // 同一个程序带 --engine 启动就是推理进程（见 engine.rs）。
    if args.get(1).is_some_and(|a| a == "--engine") && args.len() >= 4 {
        valley_lib::engine::serve(std::path::Path::new(&args[2]), std::path::Path::new(&args[3]));
        return;
    }
    valley_lib::run();
}
