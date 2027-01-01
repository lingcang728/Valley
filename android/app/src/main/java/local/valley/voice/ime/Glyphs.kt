package local.valley.voice.ime

import android.icu.text.BreakIterator

/**
 * 光标前后“看得见的一个字”从哪断开。
 *
 * 微信自带的表情在输入框里其实是一串字（`[亲亲]`），只是画成了图。输入法挪光标、删字要是按字数来，
 * 光标就会停进方括号中间，再打一个字，图就散成了 `[亲亲与]`，而且删掉也变不回来。所以整串当一个字。
 */
object Glyphs {
    /** 只认微信真有的名字：自己打的 `[备注]` 照常一个字一个字删。 */
    private val NAMES = (
        "微笑 撇嘴 色 发呆 得意 流泪 害羞 闭嘴 睡 大哭 尴尬 发怒 调皮 呲牙 惊讶 难过 酷 冷汗 抓狂 吐 偷笑 愉快 可爱 白眼 傲慢 饥饿 困 惊恐 流汗 憨笑 悠闲 大兵 奋斗 " +
            "咒骂 疑问 嘘 晕 折磨 疯了 衰 骷髅 敲打 再见 擦汗 抠鼻 鼓掌 糗大了 坏笑 左哼哼 右哼哼 哈欠 鄙视 委屈 快哭了 阴险 亲亲 吓 可怜 菜刀 西瓜 啤酒 篮球 乒乓 咖啡 饭 猪头 " +
            "玫瑰 凋谢 嘴唇 示爱 爱心 心碎 蛋糕 闪电 炸弹 刀 足球 瓢虫 便便 月亮 太阳 礼物 拥抱 强 弱 握手 胜利 抱拳 勾引 拳头 差劲 爱你 NO OK 爱情 飞吻 跳跳 发抖 怄火 转圈 磕头 " +
            "回头 跳绳 投降 激动 乱舞 献吻 左太极 右太极 嘿哈 捂脸 奸笑 机智 皱眉 耶 红包 發 福 鸡 囧 吃瓜 加油 加油加油 汗 天啊 Emm 社会社会 旺柴 好的 打脸 哇 翻白眼 666 让我看看 " +
            "叹气 苦涩 裂开 烟花 爆竹 合十 生病 破涕为笑 恐惧 失望 无语 脸红 庆祝"
        ).split(' ').toSet()
    private val CODE = Regex("""\[([^\[\]\s]{1,4})]""")

    /** 最长的一串有几个字。 */
    const val LONGEST = 6

    private fun codes(text: String) = CODE.findAll(text).filter { it.groupValues[1] in NAMES }.map { it.range.first to it.range.last + 1 }

    /** 从头到尾所有能断开的地方，含两头。表情和组合字符不会只断一半。 */
    fun cuts(text: String): List<Int> {
        val it = BreakIterator.getCharacterInstance().apply { setText(text) }
        return whole(text, generateSequence(it.first()) { _ -> it.next().takeIf { at -> at != BreakIterator.DONE } }.toList())
    }

    /** 去掉落在表情中间的断点。 */
    fun whole(text: String, cuts: List<Int>): List<Int> {
        val codes = codes(text).toList()
        return if (codes.isEmpty()) cuts else cuts.filter { at -> codes.none { (from, to) -> at > from && at < to } }
    }

    /** 光标正卡在一串表情里：往前、往后各差几个字才出得去。没卡着就是空。 */
    fun inside(before: String, after: String): Pair<Int, Int>? {
        // 前面没有没合上的方括号就不可能卡着。
        if (before.lastIndexOf('[') <= before.lastIndexOf(']')) return null
        val at = before.length
        return codes(before + after.take(LONGEST)).find { (from, to) -> at > from && at < to }?.let { (from, to) -> at - from to to - at }
    }
}
