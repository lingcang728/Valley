package local.valley.voice.ime

/** 一次按键全程只用 MotionEvent.eventTime，主线程晚收到事件也不会把正常点按算成误触。 */
internal class KeyTiming(private val down: Long, previous: Long, val composing: Boolean) {
    val hasty = down - previous < 260
    val reading = composing && down - previous > 450

    // 只限制从点按转成手势的时机。按下出字不等待，停手后单独上滑也不等待。
    fun protectTap(now: Long) = (hasty || composing) && now - down < 160

    // 仅在停下来选词时使用。
    fun together(secondDown: Long) = secondDown - down < 40
    fun graze(up: Long) = up - down < 25
}
