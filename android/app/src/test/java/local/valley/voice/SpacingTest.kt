package local.valley.voice

import local.valley.voice.ime.Spacing
import org.junit.Assert.assertEquals
import org.junit.Test

class SpacingTest {
    @Test
    fun onlyBetweenHanAndLatinOrDigits() {
        val pairs = listOf("中a", "a中", "中1", "9中", "中文", "ab", "a1", "中，", "，a", "中 ", " a", "%中", "/中")
        assertEquals(listOf("中a", "a中", "中1", "9中"), pairs.filter { Spacing.between(it[0], it[1]) })
    }
}
