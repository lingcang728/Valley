package local.valley.voice.ime

import android.view.HapticFeedbackConstants
import android.view.View

/**
 * 按键手感。只用老的触感常量：ColorOS 会忽略安卓 14 之后新增的那些。
 * Find X9 上 CLOCK_TICK 是最脆的一下，KEYBOARD_TAP 稍实，LONG_PRESS 最重。
 */
object Feel {
    var level = 2

    fun letter(v: View) = play(v, HapticFeedbackConstants.CLOCK_TICK, HapticFeedbackConstants.CLOCK_TICK, HapticFeedbackConstants.KEYBOARD_TAP)
    fun function(v: View) = play(v, HapticFeedbackConstants.CLOCK_TICK, HapticFeedbackConstants.KEYBOARD_TAP, HapticFeedbackConstants.LONG_PRESS)

    /** 开始说话、说完、取消、长按生效。 */
    fun mark(v: View) = play(v, HapticFeedbackConstants.KEYBOARD_TAP, HapticFeedbackConstants.LONG_PRESS, HapticFeedbackConstants.LONG_PRESS)

    /** 滑动移光标、拖滑杆时一格一下。 */
    fun step(v: View) = play(v, HapticFeedbackConstants.CLOCK_TICK, HapticFeedbackConstants.CLOCK_TICK, HapticFeedbackConstants.CLOCK_TICK)

    private fun play(v: View, light: Int, medium: Int, strong: Int) {
        when (level) {
            1 -> v.performHapticFeedback(light)
            2 -> v.performHapticFeedback(medium)
            3 -> v.performHapticFeedback(strong)
        }
    }
}
