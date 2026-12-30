package local.valley.voice.ime

import android.graphics.Canvas
import android.graphics.Paint
import androidx.core.graphics.ColorUtils
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin
import kotlin.math.sqrt

/**
 * 说话面板上的粒子。听的时候排成几股挨着的波，一起上下起伏，声音多大浪就多高；
 * 忙的时候聚起来排成一个慢慢转的形状，每进一步换一个。
 */
class Swarm(private val density: Float) {
    enum class Shape { WAVE, GLOBE, HELIX, KNOT }

    val px = FloatArray(N)
    val py = FloatArray(N)

    /** 从左到右排在哪，-1 到 1；相邻的分到不同的股里。 */
    private val home = FloatArray(N) { (it + 0.5f) / N * 2 - 1 }

    // 聚
    private val lag = FloatArray(N) { kotlin.random.Random.nextFloat() }
    private val ux = FloatArray(N)
    private val uy = FloatArray(N)
    private val uz = FloatArray(N)
    private var was = Shape.WAVE
    private var shape = Shape.WAVE
    private var since = 0f
    private var clock = 0f

    private val spot = FloatArray(3)
    private val lots = Array(LAYERS * 2) { FloatArray(N * 2) }
    private val used = IntArray(LAYERS * 2)
    private val dot = Paint(Paint.ANTI_ALIAS_FLAG).apply { strokeCap = Paint.Cap.ROUND }

    init {
        // 黄金角在球面上均匀撒点。
        for (i in 0 until N) {
            val y = 1 - 2 * (i + 0.5f) / N
            val r = sqrt(1 - y * y)
            val a = i * PI.toFloat() * (3 - sqrt(5f))
            ux[i] = cos(a) * r
            uy[i] = y
            uz[i] = sin(a) * r
        }
    }

    fun become(next: Shape, now: Boolean = false) {
        if (now) {
            was = next
            since = 9f
        } else if (next != shape) {
            was = shape
            since = 0f
        }
        shape = next
    }

    /** [rx]、[ry] 是能铺开的半宽半高；[height] 给出离中心多远处的声音多大，都是 0 到 1；[flat] 不为 0 时整团用这一个颜色。 */
    fun draw(c: Canvas, cx: Float, cy: Float, rx: Float, ry: Float, dt: Float, flat: Int, a: Int, b: Int, height: (Float) -> Float) {
        clock += dt
        since += dt
        used.fill(0)
        for (i in 0 until N) {
            place(shape, i, rx, ry, height)
            var x = spot[0]
            var y = spot[1]
            var z = spot[2]
            val t = ((since - 0.16f * lag[i]) / 0.34f).coerceIn(0f, 1f)
            if (t < 1f && was != shape) {
                place(was, i, rx, ry, height)
                // 换形状时先甩出去一点再收拢。
                val e = 1 - (1 - t) * (1 - t) * (1 - t)
                val swing = 1 + 0.35f * sin(PI.toFloat() * t) * lag[i]
                x = (spot[0] + (x - spot[0]) * e) * swing
                y = (spot[1] + (y - spot[1]) * e) * swing
                z = spot[2] + (z - spot[2]) * e
            }
            px[i] = cx + x
            py[i] = cy + y
            val lot = ((z + 1) * 0.5f * LAYERS).toInt().coerceIn(0, LAYERS - 1) * 2 + if (i % 4 == 0) 1 else 0
            val n = used[lot]
            lots[lot][n] = px[i]
            lots[lot][n + 1] = py[i]
            used[lot] = n + 2
        }
        for (lot in lots.indices) {
            val depth = (lot / 2 + 1f) / LAYERS
            dot.color = ColorUtils.setAlphaComponent(if (flat != 0) flat else if (lot % 2 == 0) a else b, (255 * (0.2f + 0.78f * depth * depth)).toInt().coerceIn(0, 255))
            dot.strokeWidth = density * (1.3f + 1.8f * depth)
            c.drawPoints(lots[lot], 0, used[lot], dot)
        }
    }

    /** 第 [i] 粒在这个形状里的位置，相对中心；第三个数是远近，-1 到 1。 */
    private fun place(s: Shape, i: Int, rx: Float, ry: Float, height: (Float) -> Float) {
        val u = home[i]
        when (s) {
            Shape.WAVE -> {
                val loud = height(if (u < 0) -u else u)
                val k = i % STRANDS
                val swell = sin(u * 5.2f - clock * 5f + k * 0.42f) + 0.32f * sin(u * 11f - clock * 7.4f + k * 0.7f)
                val tall = (0.09f + 0.91f * loud) * (1 - u * u * u * u) * (1 - 0.15f * k)
                spot[0] = u * rx
                spot[1] = swell * 0.76f * tall * ry
                spot[2] = 1 - 2f * k / (STRANDS - 1)
            }
            Shape.GLOBE -> {
                val cs = cos(clock * 1.7f)
                val sn = sin(clock * 1.7f)
                val x = ux[i] * cs - uz[i] * sn
                val z = ux[i] * sn + uz[i] * cs
                spot[0] = x * ry
                spot[1] = (uy[i] * 0.94f + z * 0.3f) * ry * (1 + 0.05f * sin(clock * 3 + uy[i] * 6))
                spot[2] = z
            }
            Shape.HELIX -> {
                val a = u * 7f + clock * 3.2f + if (i % 2 == 0) 0f else PI.toFloat()
                spot[0] = u * minOf(rx, ry * 2.6f)
                spot[1] = sin(a) * ry * 0.62f + (lag[i] - 0.5f) * ry * 0.16f
                spot[2] = cos(a)
            }
            Shape.KNOT -> {
                // 一条自己绕着走的 ∞。
                val a = (u + 1) * PI.toFloat() + clock * 1.5f
                val w = (lag[i] - 0.5f) * ry * 0.3f
                spot[0] = sin(a) * minOf(rx, ry * 2.1f) + w * cos(a * 3)
                spot[1] = sin(a * 2) * ry * 0.6f + w * sin(a * 3)
                spot[2] = cos(a)
            }
        }
    }

    companion object {
        const val N = 420
        private const val LAYERS = 3
        private const val STRANDS = 5
    }
}
