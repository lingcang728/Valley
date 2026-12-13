//! 设置：存在 %APPDATA%\local.valley.voice\config.json，主进程是唯一的读写方。
//! 设置窗口通过 get_config / set_config 读写；热键、模式、麦克风都从这里取。

use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

pub const VK_LCONTROL: u32 = 0xA2;
pub const VK_LMENU: u32 = 0xA4;
pub const VK_RSHIFT: u32 = 0xA1;
pub const VK_V: u32 = 0x56;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    /// faithful 忠实听写 / tidy 自然整理（本地 Qwen3.5-4B）/ deep 深度润色（文本 API）
    pub mode: String,
    /// toggle：按一下开始、再按一下结束；hold：按住说话、松开结束
    pub trigger: String,
    /// 说话键：一组虚拟键码（区分左右），全部按下时触发。
    pub talk_keys: Vec<u32>,
    /// 粘贴上一条。
    pub paste_keys: Vec<u32>,
    /// 处理中按 Esc：直接用识别原文。
    pub esc_raw: bool,
    pub shake_ball: bool,
    pub rewrite_selection: bool,
    /// 麦克风名字，空 = 系统默认。
    pub mic: String,
    /// 有名字带 Relay 的输入设备时总是用它。
    pub pin_relay: bool,
    /// 纠错学习：上屏后观察输入框里的改动。
    pub learn: bool,
    /// 深度润色用的 OpenAI 兼容端点。
    pub api_base: String,
    pub api_key: String,
    pub api_model: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: "faithful".into(),
            trigger: "toggle".into(),
            talk_keys: vec![VK_LCONTROL, VK_LMENU],
            paste_keys: vec![VK_LCONTROL, VK_RSHIFT, VK_V],
            esc_raw: true,
            shake_ball: true,
            rewrite_selection: true,
            mic: String::new(),
            pin_relay: true,
            learn: true,
            api_base: String::new(),
            api_key: String::new(),
            api_model: String::new(),
        }
    }
}

impl Config {
    pub fn api_ready(&self) -> bool {
        !self.api_base.trim().is_empty() && !self.api_model.trim().is_empty()
    }
}

static DIR: OnceLock<PathBuf> = OnceLock::new();
static CURRENT: OnceLock<RwLock<Config>> = OnceLock::new();

fn cell() -> &'static RwLock<Config> {
    CURRENT.get_or_init(|| RwLock::new(Config::default()))
}

/// 程序启动时调用一次：记住数据目录，读出已有设置。
pub fn init(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let c = std::fs::read(dir.join("config.json")).ok().and_then(|b| serde_json::from_slice::<Config>(&b).ok()).unwrap_or_default();
    let _ = DIR.set(dir);
    *cell().write().unwrap() = c;
}

pub fn dir() -> PathBuf {
    DIR.get().cloned().unwrap_or_else(std::env::temp_dir)
}

pub fn get() -> Config {
    cell().read().unwrap().clone()
}

/// 学词每次检查只需这个开关，避免重复复制快捷键、设备名和 API 凭据。
pub fn learning_enabled() -> bool {
    cell().read().unwrap().learn
}

/// 把前端发来的部分字段合进当前设置并存盘，返回合并后的设置。
pub fn patch(p: serde_json::Value) -> Result<Config, String> {
    let mut v = serde_json::to_value(get()).map_err(|e| e.to_string())?;
    if let (Some(o), Some(pp)) = (v.as_object_mut(), p.as_object()) {
        for (k, val) in pp {
            o.insert(k.clone(), val.clone());
        }
    }
    let c: Config = serde_json::from_value(v).map_err(|e| format!("设置格式不对：{e}"))?;
    let bytes = serde_json::to_vec_pretty(&c).map_err(|e| e.to_string())?;
    std::fs::write(dir().join("config.json"), bytes).map_err(|e| format!("设置写不进去：{e}"))?;
    *cell().write().unwrap() = c.clone();
    Ok(c)
}

/// 山谷要用的外部文件（识别运行库、llama.cpp、润色模型）所在的 runtime 目录。打包时可通过 VALLEY_ASSETS 覆盖。
pub fn assets_root() -> PathBuf {
    if let Some(p) = std::env::var_os("VALLEY_ASSETS") {
        // 旧约定：VALLEY_ASSETS 指向 transcribe.cpp 目录。
        let p = PathBuf::from(p);
        return if p.ends_with("transcribe.cpp") { p.parent().map(PathBuf::from).unwrap_or(p) } else { p };
    }
    // Never look up DLLs on the build machine's path in a distributed executable.
    let exe = std::env::current_exe().expect("cannot locate Valley executable");
    runtime_for_exe(&exe)
}

fn runtime_for_exe(exe: &std::path::Path) -> PathBuf {
    let dir = exe.parent().expect("executable has no parent");
    let sibling = dir.join("runtime");
    if !sibling.is_dir() {
        // A source build normally lives at app/src-tauri/target/{debug,release}/valley.exe.
        if let Some(target) = dir.parent() {
            if target.ends_with("app/src-tauri/target") {
                if let Some(repo) = target.ancestors().nth(3) {
                    if repo.join("app/src-tauri/Cargo.toml").is_file() {
                        return repo.join("runtime");
                    }
                }
            }
        }
    }
    sibling
}

#[cfg(test)]
mod tests {
    use super::runtime_for_exe;
    use std::fs;

    #[test]
    fn setup_and_source_builds_resolve_their_own_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let install = root.join("Valley");
        let source = root.join("app/src-tauri");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("Cargo.toml"), "").unwrap();
        assert_eq!(runtime_for_exe(&install.join("valley.exe")), install.join("runtime"));
        let release = source.join("target/release");
        let exe = release.join("valley.exe");
        assert_eq!(runtime_for_exe(&exe), root.join("runtime"));
        fs::create_dir_all(release.join("runtime")).unwrap();
        assert_eq!(runtime_for_exe(&exe), release.join("runtime"));
    }
}
