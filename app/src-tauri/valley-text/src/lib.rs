//! 山谷 Valley 的文字处理包：识别之后、交付之前的纯文字步骤。
//! 不依赖 Tauri、`windows`、窗口、热键、UIA，也不放全局单例，桌面端和评测共用。

pub mod cloud_asr;
pub mod handoff;
pub mod text;
pub mod dict;
pub mod guard;
pub mod learn;
pub mod phonetic;
pub mod pipeline;
pub mod polish;
pub mod rolling;
pub mod screen;
pub mod speech;
pub mod vocab_bias;
