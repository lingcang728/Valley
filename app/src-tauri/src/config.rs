//! 设置：存在 %APPDATA%\local.valley.voice\config.json，主进程是唯一的读写方。
//! 设置窗口通过 get_config / set_config 读写；热键、模式、麦克风都从这里取。

use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};

pub const VK_LCONTROL: u32 = 0xA2;
pub const VK_LMENU: u32 = 0xA4;
pub const VK_RSHIFT: u32 = 0xA1;
pub const VK_V: u32 = 0x56;

/// 听写模式。`config.json` 和前端里是 "deep" / "faithful"。
/// 只剩这两种：本地整理 2026-12-15 删了，旧配置里的 tidy、rewrite 和其它未知值都当整理。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase", from = "String")]
pub enum Mode {
    /// 整理（云端文本 API）
    #[default]
    Deep,
    /// 忠实听写（纯本地）
    Faithful,
}

impl From<String> for Mode {
    fn from(s: String) -> Self {
        if s == "faithful" { Mode::Faithful } else { Mode::Deep }
    }
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Deep => "deep",
            Mode::Faithful => "faithful",
        }
    }
}

/// 说话键怎么用。`config.json` 和前端里是 "toggle" / "hold"，未知值当 toggle。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase", from = "String")]
pub enum Trigger {
    /// 按一下开始、再按一下结束
    #[default]
    Toggle,
    /// 按住说话、松开结束
    Hold,
}

impl From<String> for Trigger {
    fn from(s: String) -> Self {
        if s == "hold" { Trigger::Hold } else { Trigger::Toggle }
    }
}

/// 与 Typeless 的协同方式：
/// - `off`：仅用山谷（不共用说话键、不干预其界面与粘贴、不自动后台同步）
/// - `shadow`：隐藏跟录（共用说话键，隐藏其录音条并在山谷胶囊左侧显示小圆点，拦下其重复粘贴）
/// - `both`：同时显示（共用说话键，不隐藏其录音条、不拦粘贴，两边同时可见）
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TypelessMode {
    Off,
    Shadow,
    Both,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub mode: Mode,
    pub trigger: Trigger,
    /// 说话键：一组虚拟键码（区分左右），全部按下时触发。
    pub talk_keys: Vec<u32>,
    /// 粘贴上一条。
    pub paste_keys: Vec<u32>,
    /// 处理中按 Esc：直接用识别原文。
    pub esc_raw: bool,
    pub shake_ball: bool,
    /// 麦克风名字，空 = 系统默认。
    pub mic: String,
    /// 纠错学习：上屏后观察输入框里的改动。
    pub learn: bool,
    pub keep_history: bool,
    /// 开机登录后自动在托盘启动（写当前用户的 Run 注册表项）。
    pub autostart: bool,
    /// 主动开启后共用快捷键，同步本机历史（与 `typeless_mode` 保持同步）。
    pub typeless: bool,
    /// 与 Typeless 的协同模式。旧配置缺少此字段时按 `typeless` 自动推导为 `shadow` / `off`。
    pub typeless_mode: Option<TypelessMode>,
    /// 只读同步本机 Typeless 历史到历史页 / 洞察页做对照，跟着「保存听写历史」和 Typeless 总开关走。
    pub sync_typeless: bool,
    /// 深度润色用的 OpenAI 兼容端点。
    pub api_base: String,
    pub api_key: String,
    pub api_model: String,
    /// 识别运行库目录和模型文件，空着就用 runtime 里的默认值（见 engine::default_paths）。换模型或挪了运行库时填绝对路径，不用重新编译。
    pub asr_runtime: String,
    pub asr_model: String,
    /// 同步用的身份：所属人和这台设备，第一次启动正式版时生成（`ensure_identity`）。以后配对时手机沿用同一个所属人。
    pub owner_id: String,
    pub device_id: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: Mode::Deep,
            trigger: Trigger::Toggle,
            talk_keys: vec![VK_LCONTROL, VK_LMENU],
            paste_keys: vec![VK_LCONTROL, VK_RSHIFT, VK_V],
            esc_raw: true,
            shake_ball: true,
            mic: String::new(),
            learn: true,
            keep_history: true,
            autostart: true,
            typeless: false,
            typeless_mode: None,
            sync_typeless: false,
            api_base: "https://api.deepseek.com".into(),
            api_key: String::new(),
            api_model: "deepseek-flash".into(),
            asr_runtime: String::new(),
            asr_model: String::new(),
            owner_id: String::new(),
            device_id: String::new(),
        }
    }
}

impl Config {
    /// 整理用的接口配置。
    pub fn deep_api(&self) -> valley_text::polish::DeepApi {
        valley_text::polish::DeepApi { base: self.api_base.clone(), key: self.api_key.clone(), model: self.api_model.clone() }
    }

    pub fn api_ready(&self) -> bool {
        self.deep_api().ready()
    }

    pub fn typeless_mode(&self) -> TypelessMode {
        self.typeless_mode.unwrap_or(if self.typeless { TypelessMode::Shadow } else { TypelessMode::Off })
    }

    /// 选区改写的 rewrite_selection 和 pin_relay 字段已删，旧配置里有也会被忽略。旧模式名在 `Mode::from` 里映射。
    fn normalize(&mut self) {
        let mode = self.typeless_mode();
        self.typeless_mode = Some(mode);
        self.typeless = mode != TypelessMode::Off;
        self.sync_typeless = self.keep_history && self.typeless;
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
    let mut c = std::fs::read(dir.join("config.json")).ok().and_then(|b| serde_json::from_slice::<Config>(&b).ok()).unwrap_or_default();
    c.normalize();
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

/// 把前端发来的部分字段合进当前设置并存盘，返回合并后的设置。身份字段前端改不了。
pub fn patch(p: serde_json::Value) -> Result<Config, String> {
    let current = get();
    let mut v = serde_json::to_value(&current).map_err(|e| e.to_string())?;
    if let (Some(o), Some(pp)) = (v.as_object_mut(), p.as_object()) {
        for (k, val) in pp {
            if k != "owner_id" && k != "device_id" {
                o.insert(k.clone(), val.clone());
            }
        }
        if pp.contains_key("typeless") && !pp.contains_key("typeless_mode") {
            o.remove("typeless_mode");
        }
    }
    let mut c: Config = serde_json::from_value(v).map_err(|e| format!("设置格式不对：{e}"))?;
    c.normalize();
    save(&c)?;
    Ok(c)
}

fn save(c: &Config) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(c).map_err(|e| e.to_string())?;
    std::fs::write(dir().join("config.json"), bytes).map_err(|e| format!("设置写不进去：{e}"))?;
    *cell().write().unwrap() = c.clone();
    Ok(())
}

/// 随机编号（32 位十六进制），用作所属人、设备、学到的词的固定编号。
pub fn new_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("系统随机数不可用");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 正式版启动时调用：还没有所属人或设备编号就生成并存进 config.json。
/// config.json 存在但读不出来时不写，免得用默认设置盖掉它。
/// 不放进 `init`：黄金回放和 `--pipeline` 也调 `init`，不能往词典快照目录里写设置。
pub fn ensure_identity() -> Result<(), String> {
    let mut c = get();
    if !c.owner_id.is_empty() && !c.device_id.is_empty() {
        return Ok(());
    }
    let path = dir().join("config.json");
    if path.exists() && std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Config>(&b).ok()).is_none() {
        return Err("config.json 读不出来，先不生成设备编号".into());
    }
    if c.owner_id.is_empty() {
        c.owner_id = new_id();
    }
    if c.device_id.is_empty() {
        c.device_id = new_id();
    }
    save(&c)
}

/// （所属人，设备）。没生成过时是空串（只有评测工具会这样）。
pub fn identity() -> (String, String) {
    let c = cell().read().unwrap();
    (c.owner_id.clone(), c.device_id.clone())
}

/// 只使用明确的运行库目录，不回退到编译机器路径。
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
    #[test]
    fn old_modes_map_to_the_two_left() {
        use super::{Mode, Trigger};
        for (old, now) in [("tidy", Mode::Deep), ("deep", Mode::Deep), ("faithful", Mode::Faithful), ("rewrite", Mode::Deep)] {
            let mut c: super::Config = serde_json::from_str(&format!(r#"{{"mode":"{old}","rewrite_selection":false}}"#)).unwrap();
            c.normalize();
            assert_eq!(c.mode, now);
        }
        assert_eq!(super::Config::default().mode, Mode::Deep);
        // 存回去还是原来的字符串，前端和旧版读得懂。
        let c: super::Config = serde_json::from_str(r#"{"mode":"faithful","trigger":"hold"}"#).unwrap();
        assert_eq!(c.trigger, Trigger::Hold);
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!((v["mode"].as_str(), v["trigger"].as_str()), (Some("faithful"), Some("hold")));
    }

    #[test]
    fn typeless_switch_defaults_off_and_stops_history_import() {
        use super::TypelessMode;
        // 旧配置没有 typeless_mode 字段：默认关闭（off），导入跟着「保存听写历史」。
        let mut c: super::Config = serde_json::from_str(r#"{"keep_history":true}"#).unwrap();
        c.normalize();
        assert!(!c.typeless && !c.sync_typeless);
        assert_eq!(c.typeless_mode(), TypelessMode::Off);
        let mut c: super::Config = serde_json::from_str(r#"{"keep_history":true,"typeless":true}"#).unwrap();
        c.normalize();
        assert!(c.typeless && c.sync_typeless);
        assert_eq!(c.typeless_mode(), TypelessMode::Shadow);
        let mut c: super::Config = serde_json::from_str(r#"{"keep_history":true,"typeless_mode":"both"}"#).unwrap();
        c.normalize();
        assert!(c.typeless && c.sync_typeless);
        assert_eq!(c.typeless_mode(), TypelessMode::Both);
    }

    #[test]
    fn new_deepseek_config_requires_a_key() {
        let mut c = super::Config::default();
        assert_eq!(c.api_base, "https://api.deepseek.com");
        assert_eq!(c.api_model, "deepseek-flash");
        assert!(!c.api_ready());
        c.api_key = "example".into();
        assert!(c.api_ready());
    }

    #[test]
    fn ids_are_random_hex() {
        let (a, b) = (super::new_id(), super::new_id());
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
