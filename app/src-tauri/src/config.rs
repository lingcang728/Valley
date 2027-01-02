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

/// 按前台应用匹配整理风格的规则。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AppStyleRule {
    pub name: String,
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub style: valley_text::polish::PolishStyle,
}

pub fn default_app_rules() -> Vec<AppStyleRule> {
    use valley_text::polish::PolishStyle;
    let list = |names: &[&str]| names.iter().map(|s| (*s).to_string()).collect();
    vec![
        AppStyleRule {
            name: "编程与 Agent 指令".into(),
            apps: list(&["Cursor", "Code", "Windsurf", "WindowsTerminal", "claude", "codex", "idea64"]),
            style: PolishStyle::Agent,
        },
        AppStyleRule {
            name: "即时聊天".into(),
            apps: list(&["Weixin", "WeChat", "QQ", "Telegram", "Discord"]),
            style: PolishStyle::Chat,
        },
        AppStyleRule {
            name: "文档与正式写作".into(),
            apps: list(&["Obsidian", "Notion", "WINWORD", "Feishu"]),
            style: PolishStyle::Formal,
        },
    ]
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub mode: Mode,
    pub trigger: Trigger,
    /// 按前台应用自动切换整理风格（不改动 system 前缀，保持缓存命中）。
    pub app_styles_enabled: bool,
    pub app_rules: Vec<AppStyleRule>,
    /// 说话键：一组虚拟键码（区分左右），全部按下时触发。
    pub talk_keys: Vec<u32>,
    /// 粘贴上一条。
    pub paste_keys: Vec<u32>,
    /// 处理中按 Esc：直接用识别原文。
    pub esc_raw: bool,
    pub shake_ball: bool,
    /// 麦克风名字，空 = 系统默认。
    pub mic: String,
    /// 手动改词自动记住并在胶囊弹出「已将 X 改为 Y」+「撤销」。
    pub learn: bool,
    pub keep_history: bool,
    /// 记剪贴板历史；和配对的手机互通（复制的文字和图片两边都能用）。
    pub clip_history: bool,
    pub clip_sync: bool,
    /// 手机发来的文件放哪（空 = 下载\Valley）、多少小时后自动删（0 = 不删）。
    pub inbox_dir: String,
    pub inbox_hours: u32,
    /// 手机通知弹到电脑上；手机那边也要开。
    pub phone_notes: bool,
    /// 开机登录后自动在托盘启动（写当前用户的 Run 注册表项）。
    pub autostart: bool,
    /// Typeless 开关（与 `typeless_mode` 保持同步，供历史同步与旧配置兼容）。
    pub typeless: bool,
    /// 与 Typeless 的协同模式。旧配置缺少此字段时按 `typeless` 自动推导为 `shadow` / `off`。
    pub typeless_mode: Option<TypelessMode>,
    /// 只读同步本机 Typeless 历史到历史页 / 洞察页做对照，跟着「保存听写历史」和 Typeless 总开关走。
    /// 「Typeless 当老师」2026-12-15 删了（一天 12 次双录就地修 0 处），旧配置里的 teacher / compare_only 字段读的时候忽略。
    pub sync_typeless: bool,
    /// 深度润色用的 OpenAI 兼容端点。
    pub api_base: String,
    pub api_key: String,
    pub api_model: String,
    /// 云端识别（千问）：平时不用 / 本地太慢才用 / 一直用。没填 Key 时等于不用。
    pub cloud_when: valley_text::cloud_asr::When,
    pub cloud_key: String,
    /// 短话松键后等这么久还没出字就启动云端，长话自动放宽。
    pub cloud_after_ms: u64,
    /// 识别运行库目录和模型文件，空着就用 runtime 里的默认值（见 engine::default_paths）。换模型或挪了运行库时填绝对路径，不用重新编译。
    pub asr_runtime: String,
    pub asr_model: String,
    /// 同步用的身份：所属人和这台设备，第一次启动正式版时生成（`ensure_identity`）。以后跨端同步时其他设备沿用同一个所属人。
    pub owner_id: String,
    pub device_id: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: Mode::Deep,
            trigger: Trigger::Toggle,
            app_styles_enabled: true,
            app_rules: default_app_rules(),
            talk_keys: vec![VK_LCONTROL, VK_LMENU],
            paste_keys: vec![VK_LCONTROL, VK_RSHIFT, VK_V],
            esc_raw: true,
            shake_ball: true,
            mic: String::new(),
            learn: true,
            keep_history: true,
            clip_history: true,
            clip_sync: true,
            inbox_dir: String::new(),
            inbox_hours: 12,
            phone_notes: true,
            autostart: true,
            typeless: true,
            typeless_mode: None,
            sync_typeless: true,
            api_base: "https://api.deepseek.com".into(),
            api_key: String::new(),
            api_model: "deepseek-flash".into(),
            cloud_when: Default::default(),
            cloud_key: String::new(),
            cloud_after_ms: valley_text::cloud_asr::AFTER_MS,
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

    /// 云端识别的设置，不带热词；热词发送前再从词典取。
    pub fn cloud(&self) -> valley_text::cloud_asr::CloudAsr {
        valley_text::cloud_asr::CloudAsr {
            when: self.cloud_when,
            key: self.cloud_key.clone(),
            after_ms: self.cloud_after_ms,
            ..Default::default()
        }
    }

    pub fn api_ready(&self) -> bool {
        self.deep_api().ready()
    }

    pub fn typeless_mode(&self) -> TypelessMode {
        self.typeless_mode.unwrap_or(if self.typeless { TypelessMode::Shadow } else { TypelessMode::Off })
    }

    /// 按前台进程名匹配整理风格预设（不区分大小写，忽略 `.exe` 后缀，严格全名匹配防误伤）。
    pub fn style_for_app(&self, focus_app: &str) -> valley_text::polish::PolishStyle {
        use valley_text::polish::PolishStyle;
        if !self.app_styles_enabled {
            return PolishStyle::General;
        }
        let clean = |s: &str| {
            let low = s.trim().to_ascii_lowercase();
            low.strip_suffix(".exe").unwrap_or(&low).to_string()
        };
        let norm = clean(focus_app);
        if norm.is_empty() {
            return PolishStyle::General;
        }
        for rule in &self.app_rules {
            if rule.apps.iter().any(|a| {
                let target = clean(a);
                !target.is_empty() && norm == target
            }) {
                return rule.style;
            }
        }
        PolishStyle::General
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

/// 存盘的 Key 前面带这个记号，后面是加密后的十六进制。
const SEALED: &str = "dpapi:";

/// 存盘前把 Key 加密，只有这台电脑的这个 Windows 账户解得开。
fn sealed(mut c: Config) -> Result<Config, String> {
    for key in [&mut c.api_key, &mut c.cloud_key] {
        if !key.is_empty() {
            let b = crate::lan::protect(key.as_bytes(), true).map_err(|_| "Key 没能加密，先不保存")?;
            *key = SEALED.to_string() + &b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        }
    }
    Ok(c)
}

/// 读出来解开。旧版存的是明文，原样用；解不开（从别的电脑拷来的）就当没填。
fn unsealed(mut c: Config) -> Config {
    for key in [&mut c.api_key, &mut c.cloud_key] {
        if let Some(hex) = key.strip_prefix(SEALED) {
            let bytes: Option<Vec<u8>> = (0..hex.len() / 2).map(|i| hex.get(i * 2..i * 2 + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
            *key = bytes.and_then(|b| crate::lan::protect(&b, false).ok()).and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
        }
    }
    c
}

/// 盘上还有没加密的 Key。
fn plain_on_disk() -> bool {
    let v: serde_json::Value = std::fs::read(dir().join("config.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    ["api_key", "cloud_key"].iter().any(|k| v[*k].as_str().is_some_and(|s| !s.is_empty() && !s.starts_with(SEALED)))
}

/// 全新安装（没有 config.json）默认不和 Typeless 协同；已有设置沿用原来的默认值。
fn load(dir: &std::path::Path) -> Config {
    match std::fs::read(dir.join("config.json")) {
        Ok(b) => serde_json::from_slice(&b).map(unsealed).unwrap_or_default(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Config { typeless_mode: Some(TypelessMode::Off), ..Config::default() }
        }
        Err(_) => Config::default(),
    }
}

/// 程序启动时调用一次：记住数据目录，读出已有设置。
pub fn init(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let mut c = load(&dir);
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
    let bytes = serde_json::to_vec_pretty(&sealed(c.clone())?).map_err(|e| e.to_string())?;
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
/// 旧版留下的明文 Key 也在这时加密存回去。
/// config.json 存在但读不出来时不写，免得用默认设置盖掉它。
/// 不放进 `init`：黄金回放和 `--pipeline` 也调 `init`，不能往词典快照目录里写设置。
pub fn ensure_identity() -> Result<(), String> {
    let mut c = get();
    if !c.owner_id.is_empty() && !c.device_id.is_empty() && !plain_on_disk() {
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

/// 山谷要用的外部文件（识别运行库和模型）所在的 runtime 目录。
/// 顺序：环境变量 VALLEY_ASSETS → 程序旁边的 runtime（正式版 app/release/runtime 是指向项目 runtime 的链接）→ 编译时的项目目录（只在那里真有引擎时用）。
/// 别人电脑上没有编译时的目录，这时返回程序旁边的 runtime，点「下载」就把引擎装到那里。
/// 这样项目文件夹改名或移动后，正式版照样找得到模型。
pub fn assets_root() -> PathBuf {
    if let Some(p) = std::env::var_os("VALLEY_ASSETS") {
        // 旧约定：VALLEY_ASSETS 指向 transcribe.cpp 目录。
        let p = PathBuf::from(p);
        return if p.ends_with("transcribe.cpp") { p.parent().map(PathBuf::from).unwrap_or(p) } else { p };
    }
    let project = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("runtime");
    match std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("runtime"))) {
        Some(beside) => pick_runtime(beside, project),
        None => project,
    }
}

fn pick_runtime(beside: PathBuf, project: PathBuf) -> PathBuf {
    let has_engine = |p: &PathBuf| p.join("transcribe.cpp").is_dir();
    if !has_engine(&beside) && has_engine(&project) { project } else { beside }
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
    fn typeless_switch_defaults_on_and_stops_history_import() {
        use super::TypelessMode;
        // 旧配置没有 typeless_mode 字段：默认开（shadow），导入跟着「保存听写历史」。
        let mut c: super::Config = serde_json::from_str(r#"{"keep_history":true}"#).unwrap();
        c.normalize();
        assert!(c.typeless && c.sync_typeless);
        assert_eq!(c.typeless_mode(), TypelessMode::Shadow);
        let mut c: super::Config = serde_json::from_str(r#"{"keep_history":true,"typeless":false}"#).unwrap();
        c.normalize();
        assert!(!c.sync_typeless);
        assert_eq!(c.typeless_mode(), TypelessMode::Off);
        let mut c: super::Config = serde_json::from_str(r#"{"keep_history":true,"typeless_mode":"both"}"#).unwrap();
        c.normalize();
        assert!(c.typeless && c.sync_typeless);
        assert_eq!(c.typeless_mode(), TypelessMode::Both);
    }

    #[test]
    fn installed_copy_never_falls_back_to_a_missing_build_path() {
        let dir = tempfile::tempdir().unwrap();
        let (beside, project) = (dir.path().join("app/runtime"), dir.path().join("src/runtime"));
        assert_eq!(super::pick_runtime(beside.clone(), project.clone()), beside);
        std::fs::create_dir_all(project.join("transcribe.cpp")).unwrap();
        assert_eq!(super::pick_runtime(beside.clone(), project.clone()), project);
        std::fs::create_dir_all(beside.join("transcribe.cpp")).unwrap();
        assert_eq!(super::pick_runtime(beside.clone(), project), beside);
    }

    #[test]
    fn fresh_install_leaves_typeless_alone_but_old_config_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = super::load(dir.path());
        c.normalize();
        assert!(!c.typeless && !c.sync_typeless);
        std::fs::write(dir.path().join("config.json"), "{}").unwrap();
        let mut c = super::load(dir.path());
        c.normalize();
        assert!(c.typeless);
    }

    #[test]
    fn keys_are_sealed_on_disk_and_old_plain_ones_still_work() {
        use super::*;
        let c = Config { api_key: "sk-一".into(), ..Config::default() };
        let disk = sealed(c.clone()).unwrap();
        assert!(disk.api_key.starts_with(SEALED) && !disk.api_key.contains("sk-") && disk.cloud_key.is_empty());
        assert_eq!(unsealed(disk).api_key, "sk-一");
        assert_eq!(unsealed(c).api_key, "sk-一");
        assert_eq!(unsealed(Config { api_key: "dpapi:zz".into(), ..Config::default() }).api_key, "");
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

    #[test]
    fn style_for_app_matches_exact_process_names_case_insensitively() {
        use valley_text::polish::PolishStyle;
        let mut c = super::Config::default();
        assert_eq!(c.style_for_app("Cursor.exe"), PolishStyle::Agent);
        assert_eq!(c.style_for_app("code"), PolishStyle::Agent);
        assert_eq!(c.style_for_app("Weixin.exe"), PolishStyle::Chat);
        assert_eq!(c.style_for_app("OBSIDIAN.EXE"), PolishStyle::Formal);
        assert_eq!(c.style_for_app("OpenCode.exe"), PolishStyle::General);
        assert_eq!(c.style_for_app("notepad.exe"), PolishStyle::General);
        c.app_styles_enabled = false;
        assert_eq!(c.style_for_app("Cursor.exe"), PolishStyle::General);
    }
}
