package local.valley.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.abs

/**
 * 用从实际安装的 `@alightjs/core@0.1.1` 导出的 196 组 `drag-cases.json` 逐条校验 Kotlin [SegmentStops]。
 * 要求：left / width 误差 <= 0.01，selected 零基落点完全一致。
 */
class SegmentStopsTest {
    private data class DragCase(
        val widths: DoubleArray,
        val center: Double,
        val velocity: Double,
        val left: Double,
        val width: Double,
        val selected: Int,
    )

    @Test
    fun matchesAll196AlightDragCases() {
        val stream = javaClass.classLoader!!.getResourceAsStream("drag-cases.json")
            ?: error("missing drag-cases.json in test resources")
        val raw = stream.bufferedReader(Charsets.UTF_8).use { it.readText() }
        val cases = parseCases(raw)
        assertEquals("expected 196 drag cases", 196, cases.size)

        for ((idx, c) in cases.withIndex()) {
            val stops = SegmentStops.fromWidths(c.widths)
            val thumb = SegmentStops.dragThumb(stops, c.center, c.velocity)
            val snapped = SegmentStops.snapStop(stops, c.center, c.velocity)
            assertTrue(
                "case #$idx left mismatch: expected=${c.left}, actual=${thumb.left} (center=${c.center}, v=${c.velocity})",
                abs(thumb.left - c.left) <= 0.01,
            )
            assertTrue(
                "case #$idx width mismatch: expected=${c.width}, actual=${thumb.width} (center=${c.center}, v=${c.velocity})",
                abs(thumb.width - c.width) <= 0.01,
            )
            assertEquals(
                "case #$idx selected mismatch (center=${c.center}, v=${c.velocity})",
                c.selected,
                snapped.index,
            )
        }
    }

    private fun parseCases(json: String): List<DragCase> {
        val objRegex = Regex("""\{[^{}]+\}""")
        val widthsRegex = Regex(""""widths"\s*:\s*\[([^\]]+)]""")
        fun numField(block: String, name: String): Double {
            val m = Regex(""""$name"\s*:\s*(-?\d+(?:\.\d+)?)""").find(block)
                ?: error("missing field $name in $block")
            return m.groupValues[1].toDouble()
        }
        return objRegex.findAll(json).map { m ->
            val block = m.value
            val wStr = widthsRegex.find(block)?.groupValues?.get(1) ?: error("missing widths")
            val widths = wStr.split(',').map { it.trim().toDouble() }.toDoubleArray()
            DragCase(
                widths = widths,
                center = numField(block, "center"),
                velocity = numField(block, "velocity"),
                left = numField(block, "left"),
                width = numField(block, "width"),
                selected = numField(block, "selected").toInt(),
            )
        }.toList()
    }
}
