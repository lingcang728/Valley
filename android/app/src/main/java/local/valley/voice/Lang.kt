package local.valley.voice

import android.app.Activity
import android.view.Gravity
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout

/** 能翻译成的语言，历史卡片和键盘「翻译」共用。 */
data class Lang(val code: String, val zh: String, val nativeName: String) {
    companion object {
        private val ALL = listOf(
            Lang("en", "英语", "English"),
            Lang("zh", "简体中文", "简体中文"),
            Lang("ja", "日语", "日本語"),
            Lang("ko", "韩语", "한국어"),
            Lang("fr", "法语", "Français"),
            Lang("de", "德语", "Deutsch"),
            Lang("es", "西班牙语", "Español"),
            Lang("ru", "俄语", "Русский"),
            Lang("pt", "葡萄牙语", "Português"),
            Lang("it", "意大利语", "Italiano"),
            Lang("ar", "阿拉伯语", "العربية"),
            Lang("th", "泰语", "ไทย"),
            Lang("vi", "越南语", "Tiếng Việt"),
            Lang("zh-Hant", "繁体中文", "繁體中文"),
        )

        fun of(code: String): Lang = ALL.firstOrNull { it.code == code } ?: ALL.first()

        fun pick(activity: Activity, currentCode: String, picked: (Lang) -> Unit) {
            BottomSheet(activity, "翻译成") { sheet, body ->
                val listBox = UiKit.column(activity)
                fun render(q: String) {
                    listBox.removeAllViews()
                    val low = q.trim().lowercase()
                    val matches = ALL.filter {
                        low.isEmpty() || it.zh.lowercase().contains(low) || it.nativeName.lowercase().contains(low)
                    }
                    if (matches.isEmpty()) {
                        listBox.addView(UiKit.label(activity, "没有找到匹配的语言", UiKit.FS_HINT, R.color.muted).apply {
                            gravity = Gravity.CENTER
                            setPadding(0, activity.px(20), 0, activity.px(12))
                        })
                        return
                    }
                    matches.forEachIndexed { idx, lang ->
                        if (idx > 0) listBox.addView(UiKit.line(activity, startDp = 0))
                        val row = UiKit.row(activity).apply {
                            minimumHeight = activity.px(48)
                            setPadding(activity.px(8), activity.px(10), activity.px(8), activity.px(10))
                            background = UiKit.ripple(activity, radiusDp = 12)
                            addView(UiKit.label(activity, lang.zh, UiKit.FS_BODY, R.color.ink, bold = lang.code == currentCode))
                            addView(
                                UiKit.label(activity, lang.nativeName, UiKit.FS_META, R.color.muted).apply {
                                    setPadding(activity.px(10), 0, 0, 0)
                                },
                                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
                            )
                            if (lang.code == currentCode) {
                                addView(UiKit.vectorIcon(activity, R.drawable.ic_check, 18, R.color.accent_ink_soft))
                            }
                            setOnClickListener {
                                sheet.dismiss()
                                picked(lang)
                            }
                        }
                        listBox.addView(row)
                    }
                }
                body.addView(UiKit.searchBox(activity, "搜索语言（如 日语 / English）") { render(it) }.view, UiKit.wide(activity, bottom = 10))
                body.addView(listBox)
                render("")
            }.show()
        }
    }
}
