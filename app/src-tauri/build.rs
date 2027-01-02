use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
}

fn main() {
    // 版本戳要跟着提交和未提交改动走：只盯 HEAD 时，同一分支上提交不会触发重算（2026-12-15 查到 143 条记录全是旧号）。
    for p in ["../../.git/HEAD", "../../.git/index", "../../.git/refs/heads", "../../.git/packed-refs", "src", "../src"] {
        println!("cargo:rerun-if-changed={p}");
    }
    let rev = git(&["rev-parse", "--short", "HEAD"]).filter(|s| !s.is_empty()).unwrap_or_else(|| "dev".into());
    // 有未提交的已跟踪改动就加 +dirty，评测和历史对比时一眼能看出不是干净构建。
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    let rev = if dirty { format!("{rev}+dirty") } else { rev };
    let built = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    println!("cargo:rustc-env=VALLEY_GIT_REV={rev}");
    println!("cargo:rustc-env=VALLEY_BUILD_UNIX={built}");
    // 没装媒体组件的 Windows（N 版）没有这两个 DLL：用到录音纪要时才加载，不能挡住整个程序启动。
    for dll in ["mfplat.dll", "mfreadwrite.dll"] {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    tauri_build::build()
}
