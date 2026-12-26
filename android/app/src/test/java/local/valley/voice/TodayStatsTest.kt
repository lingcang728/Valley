package local.valley.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TodayStatsTest {
    @Test fun noTimeHasNoSpeed() {
        val empty = TodayStats(0, 0, 0)
        assertNull(empty.speed)
        assertEquals("0 秒", empty.duration())
    }

    @Test fun usesActualMillisecondsForSpeed() {
        val today = TodayStats(11, 2500, 1)
        assertEquals(264L, today.speed)
        assertEquals("2 秒", today.duration())
    }

    @Test fun compactDurationKeepsShortDictationsVisible() {
        assertEquals("不足 1 秒", TodayStats(1, 500, 1).duration())
        assertEquals("1 分", TodayStats(10, 60_000, 2).duration())
        assertEquals("1 分 5 秒", TodayStats(10, 65_000, 2).duration())
        assertEquals("1 时 4 分", TodayStats(10, 3_840_000, 2).duration())
    }
}
