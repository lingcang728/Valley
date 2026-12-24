package local.valley.voice

import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/**
 * 与桌面 `@alightjs/core@0.1.1` `segmentStops.ts` 逐行对齐的纯数学函数：
 * - 所有坐标单位均已归一为 dp（布局单位），速度单位为 dp/ms；
 * - 零 Android 框架依赖，可在 JVM 单测中直接用 `drag-cases.json` 的 196 组用例逐条比对。
 */
object SegmentStops {
    /** 快速一甩才算「甩」：低于 0.6 dp/ms 松手就停在滑块所在项。 */
    const val FLICK_VELOCITY = 0.6

    /** 最后一次移动距松手超过 90 ms，松手速度按 0 处理。 */
    const val VELOCITY_STALE_MS = 90L

    data class Stop(val left: Double, val width: Double, val index: Int) {
        val center: Double get() = left + width / 2.0
    }

    data class Thumb(val left: Double, val width: Double)

    fun fromWidths(widths: DoubleArray): List<Stop> {
        val out = ArrayList<Stop>(widths.size)
        var x = 0.0
        for (i in widths.indices) {
            out.add(Stop(left = x, width = widths[i], index = i))
            x += widths[i]
        }
        return out
    }

    fun dragThumb(stops: List<Stop>, center: Double, velocity: Double = 0.0): Thumb {
        if (stops.isEmpty()) return Thumb(0.0, 0.0)
        val centers = DoubleArray(stops.size) { stops[it].center }
        val clamped = center.coerceIn(centers.first(), centers.last())
        val rawRight = centers.indexOfFirst { it >= clamped }
        val right = max(1, if (rawRight < 0) stops.lastIndex else rawRight)
        val a = stops[(right - 1).coerceIn(0, stops.lastIndex)]
        val b = stops.getOrElse(right) { a }
        val rightCenter = centers.getOrElse(right) { centers[right - 1] }
        val spanRaw = rightCenter - centers[right - 1]
        val span = if (spanRaw == 0.0) 1.0 else spanRaw
        val fraction = ((clamped - centers[right - 1]) / span).coerceIn(0.0, 1.0)
        val width = a.width + (b.width - a.width) * fraction + min(10.0, abs(velocity) * 6.0)
        val maxLeft = stops.last().left + stops.last().width - width
        val left = max(stops.first().left, min(maxLeft, clamped - width / 2.0))
        return Thumb(left = left, width = width)
    }

    fun snapStop(stops: List<Stop>, center: Double, velocity: Double): Stop {
        require(stops.isNotEmpty()) { "stops must not be empty" }
        fun nearestTo(x: Double): Stop {
            var best = stops[0]
            var bestDist = abs(best.center - x)
            for (i in 1 until stops.size) {
                val s = stops[i]
                val dist = abs(s.center - x)
                // 严格小于：等距时保留前一项，与 Alight reduce 行为完全一致。
                if (dist < bestDist) {
                    best = s
                    bestDist = dist
                }
            }
            return best
        }
        val here = nearestTo(center)
        if (abs(velocity) < FLICK_VELOCITY) return here
        val projected = center + (velocity * 110.0).coerceIn(-90.0, 90.0)
        val to = nearestTo(projected)
        val fromIdx = stops.indexOf(here)
        val toIdx = stops.indexOf(to)
        val nextIdx = (fromIdx + (toIdx - fromIdx).coerceIn(-1, 1)).coerceIn(0, stops.lastIndex)
        return stops[nextIdx]
    }
}
