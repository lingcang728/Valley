package local.valley.voice

import local.valley.voice.ime.Glyphs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** 微信里把光标滑进 `[亲亲]` 中间再打字，表情会散成文字（2027-01-01 用户遇到）。 */
class GlyphsTest {
    private fun cuts(s: String) = Glyphs.whole(s, (0..s.length).toList())

    @Test
    fun aWechatFaceIsOneCharacter() {
        assertEquals(listOf(0, 1, 5, 9, 10), cuts("地[亲亲][微笑]元"))
        // 自己打的方括号不算。
        assertEquals((0..4).toList(), cuts("[备注]"))
        assertEquals((0..3).toList(), cuts("[亲亲"))
    }

    @Test
    fun knowsWhenTheCursorIsStuckInsideOne() {
        assertEquals(3 to 1, Glyphs.inside("谢谢爹地[亲亲", "]元旦"))
        assertEquals(1 to 3, Glyphs.inside("[亲亲][", "微笑]"))
        assertNull(Glyphs.inside("[亲亲]", "[微笑]"))
        assertNull(Glyphs.inside("[备", "注]"))
        assertNull(Glyphs.inside("", "[微笑]"))
    }
}
