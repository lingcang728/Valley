package local.valley.voice

import local.valley.voice.ime.Syllables
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SyllablesTest {
    @Test
    fun readingsCoverTheFirstSyllable() {
        val r = Syllables.readings("64426")
        assertTrue(r.containsAll(listOf("ni", "mi", "o", "n", "m")))
        assertTrue(Syllables.readings("94664486").first() == "zhong" || "zhong" in Syllables.readings("94664486"))
    }

    @Test
    fun choosingAReadingKeepsTheRest() {
        assertEquals("ni'426", Syllables.choose("64426", 0..4, "ni"))
        assertEquals("ni'hao", Syllables.choose("ni'426", 3..5, "hao"))
    }

    @Test
    fun backspaceTurnsAChosenReadingBackIntoKeys() {
        assertEquals("6442", Syllables.backspace("64426"))
        assertEquals("ni'42", Syllables.backspace("ni'hao"))
        assertEquals("6", Syllables.backspace("ni'"))
        assertEquals("", Syllables.backspace("6"))
    }

    /** 前面已选定字的部分不能再改读音：「我」选好后只剩 636。 */
    @Test
    fun openRangeSkipsWhatIsAlreadyDecided() {
        assertEquals(2..4, Syllables.openRange("96636", 2))
        assertEquals(3..5, Syllables.openRange("ni'426", 0))
        assertNull(Syllables.openRange("ni'hao", 0))
    }
}
