<p align="center"><strong>简体中文</strong> · <a href="README.en.md">English</a></p>
<p align="center"><img src="app/public/valley-icon-1024.png" width="86" alt=""></p>
<h1 align="center">山谷 Valley</h1>
<p align="center"><strong>在 Windows 上，说一句话，把它写进光标所在的地方。</strong></p>
<p align="center">
  <a href="https://github.com/lingcang728/Valley/releases/download/v0.1.0-preview.2/Valley_0.1.0-preview.2_x64-setup.exe"><strong>下载 Windows x64 安装包</strong></a>　·　<a href="https://github.com/lingcang728/Valley/releases/tag/v0.1.0-preview.2">版本说明与校验值</a>　·　<a href="docs/privacy.md">数据与隐私</a>
</p>
<p align="center"><img src="docs/media/capsule.gif" alt="录音胶囊，中间是随声音变化的波形，左侧取消，右侧完成。"></p>

在记事本、聊天框或代码编辑器里按一下 **左 Ctrl + 左 Alt**，说完再按一次。你可以保留原话，也可以让 DeepSeek 把改口、重复和分段整理好再写进去。

比如说「帮我把 GitHub 上的文档改一下，周四发，哦不，周五发，先别合并」。试试「整理」能否保留 **GitHub、周五、先别合并** 这三个关键信息。

## 第一次使用

需要 **Windows 10/11 x64、支持 CUDA 12 的 NVIDIA 显卡和兼容驱动**。识别用的是 Cohere Transcribe 2.0 标准版的混合量化模型。模型约 1.64 GB，运行库另计。首次下载需要联网。

1. 运行上面的安装包。打开山谷，在 **听写 → 模式** 或 **设置 → 关于 → 识别模型** 点 **下载**。已有组件会复用，下载完成后显示绿色勾勾。下载受限时可按[手动安装说明](docs/runtime.md)放置文件。
2. 先选 **忠实听写**。允许 Windows 桌面应用访问麦克风，点进记事本正文，用左 Ctrl + 左 Alt 试第一句。此模式无需账号和 API Key。
3. 需要整理时，切到 **整理**，填入自己的 [DeepSeek API Key](https://platform.deepseek.com/api_keys)，点 **测试连通**。新装已填好端点 `https://api.deepseek.com` 和模型 `deepseek-flash`。测试和整理可能产生 [API 费用](https://api-docs.deepseek.com/zh-cn/quick_start/pricing/)。

| 模式 | 写进输入框的内容 | 山谷发送到外部的内容 |
| --- | --- | --- |
| 忠实听写 | 尽量保留原话，处理部分口吃、语气词和词典别名 | 无，识别在本机完成 |
| 整理（默认） | 处理改口、重复和分段，结合当前窗口纠正专名 | 转写、相关候选词和最多 6000 字窗口上下文发送给 DeepSeek API |

山谷不把麦克风录音发给 DeepSeek。没有配置 Key 或整理失败时会提示并使用本机结果。处理敏感内容时请选「忠实听写」，并确认其他录音软件已停止。

## 用起来

- **改一次，记住写法。** 在原输入框里纠正听错的专名。山谷会尝试记住合适的更正，单字和有歧义的改动留在「词典 → 待确认」。在「试一句」里试试 `git hub 和 mark down`。
- **手离开键盘也能录。** 快速大幅晃动鼠标三个来回，点屏幕中央的球开始，再点完成，右键取消。按住波形可以拖动。
- **换了窗口也能找回文字。** 焦点变化时查看结果卡。左 Ctrl + 右 Shift + V 可再次粘贴上一条。说话键和按住说话可在「听写 → 快捷键」调整。
- **看用量。** 在「听写 → 模式 → 洞察」查看听写字数、时长、活跃天数和 DeepSeek 估算费用。实际扣费以服务商账单为准。

## 还在用 Typeless

山谷可以独立使用。需要保留原有工作习惯时，有两种选择。

- **只导入历史。** 在「听写 → 模式 → 历史记录」点「同步 Typeless」。山谷只读本机已完成的记录，支持搜索、复制。有原音时从原位置播放。不会迁移账号、订阅或个人词典。
- **两边一起录。** 在「设置 → 关于 → Typeless 协同」选 **隐藏跟录**（平时隐藏 Typeless 录音条、阻止重复粘贴，只让山谷上屏，后台留两份对照）或 **同时显示**（保留两边录音条与输出）。两款程序都运行，设置相同的快捷键和触发方式。稍后在「双录对照」中核对差异，自己选用哪份文字。想并排演示两边结果，可试[两个记事本并排演示](docs/compare.md)。

跟录默认关闭。Typeless 独立处理录音，可能联网。跟录依赖客户端行为，可能影响其他软件模拟的粘贴，无法保证每次配对或连续天数。详见[限制与关闭方法](docs/privacy.md)。

## 本机数据

历史和开机自启动默认开启，可在「历史记录 → 记录设置」和「设置 → 关于」关闭。配置、词典和历史在 `%APPDATA%\local.valley.voice\`。API Key 以明文保存在 `config.json`，请勿分享这个文件。山谷历史库不存录音，诊断模式有例外。

[构建和贡献](CONTRIBUTING.md) · [GPL-3.0-only](LICENSE) · [第三方声明](THIRD-PARTY-NOTICES.md)
