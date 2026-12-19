# 山谷 Valley 0.1.0 Preview 2

### 在 Windows 上试第一句话

1. 下载 **Valley_0.1.0-preview.2_x64-setup.exe**，安装后进入「听写 → 模式」或「设置 → 关于 → 识别模型」。
2. 点「下载」，等待显示绿色勾勾即可使用。模型约 1.64 GB，另需运行库。要求 Windows 10/11 x64、支持 CUDA 12 的 NVIDIA 显卡和兼容驱动。
3. 选择「忠实听写」，在记事本按左 Ctrl + 左 Alt 开始说话，再按一次结束。要处理改口和分段，切换到「整理」并填写自己的 DeepSeek API Key。API 按用量计费。

### 这一版

- 本机 Cohere Transcribe 2.0 识别，支持个人词典、更正学习、历史查找和用量洞察。
- 可选只读导入本机 Typeless 历史，跟录默认关闭。开启后可用[两个记事本演示](https://github.com/lingcang728/Valley/blob/v0.1.0-preview.2/docs/compare.md)，左边山谷，右边 Typeless。
- 旧版的本地 Qwen 整理和选区改写已经移除。升级前先备份配置和词典。请检查现有端点、模型和模式。旧模式可能切换到云端「整理」。

### 隐私和限制

「整理」会把转写、候选词和相关前台窗口文字发送给配置的服务。API Key 明文存放在本机。历史与登录自启动默认打开。若只需离线听写，请选择「忠实听写」并确认其他录音软件已退出。

此为预发布版。安装包未签名。跟录、窗口定位和粘贴受记事本、目标程序和 Typeless 版本影响。请先用无敏感内容的示例试用。没有速度或准确率排名。

[安装与排障](https://github.com/lingcang728/Valley/blob/v0.1.0-preview.2/docs/runtime.md) · [隐私说明](https://github.com/lingcang728/Valley/blob/v0.1.0-preview.2/docs/privacy.md) · [源码](https://github.com/lingcang728/Valley/tree/v0.1.0-preview.2)

Use the x64 setup executable, download the recognition components under 听写 → 模式, then select 忠实听写 for local dictation. Optional cleanup sends the transcript, candidate terms and window text to your configured API. [English instructions](https://github.com/lingcang728/Valley/blob/v0.1.0-preview.2/README.en.md).
