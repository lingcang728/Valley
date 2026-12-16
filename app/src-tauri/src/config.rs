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
    /// 有名字带 Relay 的输入设备时总是用它。
    pub pin_relay: bool,
    /// 纠错学习：上屏后观察输入框里的改动。
    pub learn: bool,
    pub keep_history: bool,
    /// 开机登录后自动在托盘启动（写当前用户的 Run 注册表项）。
    pub autostart: bool,
    /// 只读同步本机 Typeless 历史到历史页 / 洞察页做对照，跟着「保存听写历史」走。
    /// 「Typeless 当老师」2026-12-15 删了（一天 12 次双录就地修 0 处），旧配置里的 teacher / compare_only 字段读的时候忽略。
    pub sync_typeless: bool,
    /// 深度润色用的 OpenAI 兼容端点。
    pub api_base: String,
    pub api_key: String,
    pub api_model: String,
    /// 识别运行库目录和模型文件，空着就用 runtime 里的默认值（见 engine::default_paths）。换模型或挪了运行库时填绝对路径，不用重新编译。
    pub asr_runtime: String,
    pub asr_model: String,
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
            pin_relay: true,
            learn: true,
            keep_history: true,
            autostart: true,
            sync_typeless: true,
            api_base: String::new(),
            api_key: String::new(),
            api_model: String::new(),
            asr_runtime: String::new(),
            asr_model: String::new(),
        }
    }
}

impl Config {
    /// 整理用的接口配置。
    pub fn deep_api(&self) -> valley_text::polish::DeepApi {
        valley_text::polish::DeepApi { base: self.api_base.clone(), key: self.api_key.clone(), model: self.api_model.clone() }
    }

    pub fn api_ready(&self) -> bool {
        !self.api_base.trim().is_empty() && !self.api_model.trim().is_empty()
    }

    /// 选区改写的 rewrite_selection 字段已删，旧配置里有也会被忽略。旧模式名在 `Mode::from` 里映射。
    fn normalize(&mut self) {
        self.sync_typeless = self.keep_history;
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

/// 把前端发来的部分字段合进当前设置并存盘，返回合并后的设置。
pub fn patch(p: serde_json::Value) -> Result<Config, String> {
    let mut v = serde_json::to_value(get()).map_err(|e| e.to_string())?;
    if let (Some(o), Some(pp)) = (v.as_object_mut(), p.as_object()) {
        for (k, val) in pp {
            o.insert(k.clone(), val.clone());
        }
    }
    let mut c: Config = serde_json::from_value(v).map_err(|e| format!("设置格式不对：{e}"))?;
    c.normalize();
    let bytes = serde_json::to_vec_pretty(&c).map_err(|e| e.to_string())?;
    std::fs::write(dir().join("config.json"), bytes).map_err(|e| format!("设置写不进去：{e}"))?;
    *cell().write().unwrap() = c.clone();
    Ok(c)
}

/// 山谷要用的外部文件（识别运行库和模型）所在的 runtime 目录。
/// 顺序：环境变量 VALLEY_ASSETS → 程序旁边的 runtime（正式版 app/release/runtime 是指向项目 runtime 的链接）→ 编译时的项目目录。
/// 这样项目文件夹改名或移动后，正式版照样找得到模型。
pub fn assets_root() -> PathBuf {
    if let Some(p) = std::env::var_os("VALLEY_ASSETS") {
        // 旧约定：VALLEY_ASSETS 指向 transcribe.cpp 目录。
        let p = PathBuf::from(p);
        return if p.ends_with("transcribe.cpp") { p.parent().map(PathBuf::from).unwrap_or(p) } else { p };
    }
    if let Some(beside) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("runtime"))) {
        if beside.join("transcribe.cpp").is_dir() {
            return beside;
        }
    }
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("runtime")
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
}
