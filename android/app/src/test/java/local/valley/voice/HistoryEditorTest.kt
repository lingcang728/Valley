package local.valley.voice

import java.time.YearMonth
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HistoryEditorTest {
    @Test fun includesUncommittedInputAndDeduplicatesWithoutChangingSpelling() {
        assertEquals(listOf("Alight", "山谷", "API", "样例"),
            editorTokens(listOf("Alight"), "alight， 山谷、API;api；样例"))
    }

    @Test fun emptyDraftKeepsSavedAliases() {
        assertEquals(listOf("A B", "C"), editorTokens(listOf("A B", "C"), ", ；"))
    }

    @Test fun decemberMatchesPhoneCalendar() {
        val month = YearMonth.of(2026, 12)
        val weeks = calendarWeeks(month)
        assertNull(weeks[0][0])
        assertEquals(month.atDay(26), weeks[3][5])
        assertEquals(5, weeks.size)
    }

    @Test fun monthLayoutsCoverLeapDayAndSixWeekRows() {
        for (year in 2024..2030) for (n in 1..12) {
            val month = YearMonth.of(year, n)
            val weeks = calendarWeeks(month)
            assertEquals((1..month.lengthOfMonth()).map { month.atDay(it) }, weeks.flatten().filterNotNull())
            weeks.forEach { row ->
                assertEquals(7, row.size)
                row.forEachIndexed { i, day -> if (day != null) assertEquals(i + 1, day.dayOfWeek.value) }
            }
        }
    }
}
