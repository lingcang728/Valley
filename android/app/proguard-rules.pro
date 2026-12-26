-keep class local.valley.voice.Core { native <methods>; }
# 原生识别线程通过 JNI 按类名调用 LanAsr.recognize；R8 不能重命名或裁掉它。
-keep class local.valley.voice.LanAsr { *; }