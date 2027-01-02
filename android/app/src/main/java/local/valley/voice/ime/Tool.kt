package local.valley.voice.ime

import local.valley.voice.R

/** 键盘设置里的全部工具，也都能放到顶上的工具栏。 */
enum class Tool(val title: String, val icon: Int) {
    KINDS("键盘选择", R.drawable.ic_keyboard),
    EMOJI("表情", R.drawable.ic_smile),
    VOICE("语音输入", R.drawable.ic_mic),
    PASTE("粘贴", R.drawable.ic_paste),
    CLIPS("剪贴板", R.drawable.ic_clipboard),
    SIZE("键盘调节", R.drawable.ic_resize),
    HAND("单手模式", R.drawable.ic_hand),
    EDIT("文本编辑", R.drawable.ic_cursor),
    BAR("定制工具栏", R.drawable.ic_customize),
    FEEL("手感", R.drawable.ic_vibrate),
    TYPING("打字和说话", R.drawable.ic_tune),
    TIDY("整理文字", R.drawable.ic_tidy),
    SYMBOLS("符号", R.drawable.ic_symbols),
    LANGUAGE("中英切换", R.drawable.ic_translate),
    APP("打开山谷", R.drawable.ic_settings);

    companion object {
        val DEFAULT = listOf(VOICE, PASTE)
    }
}
