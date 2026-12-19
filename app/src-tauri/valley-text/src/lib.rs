//! 山谷 Valley 的文字处理包：识别之后、交付之前的纯文字步骤。
//! 不依赖 Tauri、`windows`、窗口、热键、UIA，也不放全局单例，电脑端、评测和以后的安卓端共用。

pub mod text;
pub mod dict;
pub mod guard;
pub mod phonetic;
pub mod pipeline;
pub mod polish;
pub mod screen;
