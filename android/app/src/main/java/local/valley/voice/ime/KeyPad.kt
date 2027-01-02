package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.RenderNode
import android.graphics.RenderEffect
import android.graphics.drawable.Drawable
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import local.valley.voice.Flag
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.px
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * 一个键，位置用「列、行」为单位。[long] 是长按打出的字。
 * [instant] 的键按下就生效。只有空格和 1 键要等抬手：它们还兼着滑动、长按。
 */
class Key(
    val id: String,
    val x: Float,
    val y: Float,
    val w: Float,
    val h: Float = 1f,
    val label: String = "",
    val sub: String = "",
    val icon: Int = 0,
    val tone: Tone = Tone.LETTER,
    val long: String = "",
    val instant: Boolean = false,
) {
    enum class Tone { LETTER, FUNCTION, PRIMARY }
}

/** 整块按键一次画完，自己处理多指：后一根手指落下时先把前一个键打出去，快打不丢字。 */
@SuppressLint("ViewConstructor")
class KeyPad(context: Context, private val columns: Float, private val on: Host) : View(context) {
    interface Host {
        fun tap(k: Key)

        /** 长按或上滑。返回 true 表示接管了，之后的移动和抬手走 [drag]、[drop]。 */
        fun long(k: Key): Boolean
        fun drag(k: Key, x: Float, y: Float)
        fun drop(k: Key)

        /** 空格按了一小会儿，多半是要说话，先把麦打开；[on] 为假是没说成。 */
        fun prime(on: Boolean)

        /** 按着的手指被系统收走了，不是用户松的手。 */
        fun lost(k: Key)

        /** 在删除键上往上划是删光光标前面的，往下划（[back]）是把刚删的放回来。返回有没有真动到字。 */
        fun wipe(back: Boolean): Boolean

        /** 从删除键往左滑：选中光标前 [count] 个字，返回真正选中几个，-1 表示现在不能选。 */
        fun pick(count: Int): Int

        /** 松手：[cut] 为真就删掉选中的，否则放弃。 */
        fun picked(cut: Boolean)

        /** 拼着字停下来了，多半在看候选：这时键要抬手才算，袖子、手掌蹭一下不算。 */
        fun choosing(): Boolean

        /** 按下时已经打出去的那一下收回来：手指是要滑，不是要打字。 */
        fun retract(k: Key)

        /** 在字母键上左右滑：[steps] 是离起点几格，0 是刚开始。返回真正到了第几格（到头就停），空是现在不能滑。 */
        fun slide(steps: Int): Int?
        fun slid()

        /** 按住这个键能展开哪些；空的就是不能展开。 */
        fun fan(k: Key): List<String>
        fun fanned(k: Key, s: String)
    }

    var keys: List<Key> = emptyList()
        set(v) {
            field = v
            boxes = v.map { box(it) }
            // 拼写状态一变键面就换，这时手指可能正按着下一个键，按键编号接着算，别把它丢了。
            active?.let { t ->
                val next = v.find { it.id == t.key.id }
                if (next == null) releaseAll() else t.key = next
            }
            fan?.let { f -> if (v.none { it.id == f.key.id }) fan = null }
            stale = true
            invalidate()
        }
    // 两拇指交替时，前一键已经打出。它的余下移动、抬起都不能再改字或截断后一键的长按。
    private var active: Touch? = null

    /** 刚松开的键和松开的时刻。 */
    private var fading: Touch? = null
    private var releasedAt = 0L

    /** 高亮的功能键（锁定的大写）。 */
    var lit: String = ""
        set(v) {
            field = v
            stale = true
            invalidate()
        }

    private var boxes: List<RectF> = emptyList()
    private val icons = HashMap<Int, Drawable>()
    private val glass = Glass(context)
    private val radius = context.px(if (columns == Layouts.QWERTY) 10 else RADIUS).toFloat()
    private val balloon = RectF()
    private val balloonPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply { textAlign = Paint.Align.CENTER }
    private val scaled = context.resources.displayMetrics.scaledDensity.coerceAtMost(context.resources.displayMetrics.density * 1.15f)
    private val ink = context.getColor(R.color.ink)
    private val inkOnPrimary = context.getColor(R.color.primary_ink)
    /** 角标不用固定的灰：隔着玻璃底色会变，用淡一档的字色才一直看得清。 */
    private val muted = context.getColor(R.color.ink) and 0xFFFFFF or (0xB8 shl 24)

    /**
     * 按住一个键展开的一层。铺满整片键：原来的键糊着淡出，这一层由糊变清。[letters] 是字母键：几个字母几列，大写、小写、数字各一行。
     * [pick] 是手指对着第几格，-1 是没对着。
     */
    private class Fan(val key: Key, val items: List<String>, val letters: Int, val from: Int) {
        val cols = if (letters > 0) letters else Layouts.SPAN
        private val rows = if (letters > 0) 3 else ROWS

        /** 字母键：轻轻往上一划就是数字，手指再挪开一点才按位置选。 */
        var home: Pair<Float, Float>? = null

        fun slot(context: Context, w: Int, h: Int, i: Int): RectF {
            val high = ROWS / rows.toFloat()
            val wide = if (i == letters * 2 && letters > 0) cols.toFloat() else 1f
            return place(context, w, h, cols.toFloat(), (i % cols).toFloat(), i / cols * high, wide, high)
        }

        fun find(x: Float, y: Float): Int {
            if (y < -1f / ROWS / 2) return -1
            val r = (y * rows).toInt().coerceIn(0, rows - 1)
            if (letters > 0 && r == rows - 1) return letters * 2
            return (r * cols + (x * cols).toInt().coerceIn(0, cols - 1)).takeIf { it < items.size } ?: -1
        }

        var pick = from
        val openAt = SystemClock.uptimeMillis()
        var closeAt = 0L

        /** 没选就松了手：先不收，等着点。 */
        var stuck = false

        /** 0 是没展开，1 是全展开。 */
        fun shown(now: Long): Float {
            val up = ((now - openAt) / OPEN_MS).coerceIn(0f, 1f)
            val t = if (closeAt == 0L) up else minOf(up, 1 - (now - closeAt) / CLOSE_MS).coerceAtLeast(0f)
            return t * t * (3 - 2 * t)
        }
    }

    private var fan: Fan? = null
    val touched get() = active != null || fan != null
    private val under = RenderNode("letters")

    /** 没按下时的整片键面，存成一张贴图。按键时只在上面补一团光，不用把每个键的影子重算一遍。 */
    private val still = RenderNode("still").apply { setUseCompositingLayer(true, null) }
    private var stale = true
    private val over = RenderNode("fan")

    private class Touch(val id: Int, var key: Key, val x: Float, val y: Float, val timing: KeyTiming) {
        var done = false
        var held = false

        /** 按下那一刻就已经打出去了。 */
        var typed = false

        val careful = key.id != DELETE && timing.reading
        var slid = 0
        var sliding = false

        /** 上次滑到的位置、时刻，和按速度折算后走了几格。 */
        var lastX = x
        var lastAt = 0L
        var gone = 0f

        var picking = false
        var primed = false
        var fan: Fan? = null
    }

    private var pressedAt = 0L
    private val timer = Handler(Looper.getMainLooper())

    init {
        // 打字时别让屏幕掉到低刷新率，亮起和收住都会晚一拍。
        if (Build.VERSION.SDK_INT >= 35) requestedFrameRate = REQUESTED_FRAME_RATE_CATEGORY_HIGH
    }

    private fun box(k: Key) = place(context, width, height, columns, k.x, k.y, k.w, k.h)

    override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
        glass.reset()
        boxes = keys.map { box(it) }
        stale = true
    }

    override fun onDetachedFromWindow() {
        releaseAll()
        super.onDetachedFromWindow()
    }

    fun releaseAll() {
        timer.removeCallbacksAndMessages(null)
        val t = active
        active = null
        fading = null
        if (t != null) cancelGesture(t)
        fan = null
        invalidate()
    }

    override fun onDraw(c: Canvas) {
        val now = SystemClock.uptimeMillis()
        var moving = false
        val f = fan
        val shown = f?.shown(now) ?: 0f
        if (f != null) {
            if (f.closeAt != 0L && shown == 0f) fan = null
            if (f.closeAt != 0L || shown < 1f) moving = true
        }
        val veiled = f != null && c.isHardwareAccelerated
        if (c.isHardwareAccelerated && (stale || !still.hasDisplayList())) {
            // 影子会画到键盘外面一点，四周多留一圈。
            val m = context.px(8)
            still.setPosition(-m, -m, width + m, height + m)
            val n = still.beginRecording()
            n.translate(m.toFloat(), m.toFloat())
            for (i in keys.indices) one(n, i, 0f, null)
            still.endRecording()
            stale = false
        }
        fun letters(c: Canvas) {
            val quick = c.isHardwareAccelerated
            if (quick) c.drawRenderNode(still)
            for (i in keys.indices) {
                val k = keys[i]
                val held = active?.takeIf { it.key === k }
                val released = fading?.takeIf { it.key.id == k.id }
                val down = when {
                    lit == k.id || held != null -> 1f
                    else -> released?.let {
                        val t = (now - releasedAt) / FADE_MS
                        if (t >= 1f) {
                            fading = null
                            0f
                        } else {
                            moving = true
                            1 - t
                        }
                    } ?: 0f
                }
                // 光从手指落的地方亮起来，看得出按在了哪边。
                val at = held ?: released
                if (!quick) one(c, i, down, at) else if (down > 0f) {
                    val b = boxes[i]
                    glass.shine(c, b, radius, k.tone, down, at?.x ?: b.centerX(), at?.y ?: b.centerY())
                    face(c, k, b)
                }
            }
        }
        if (!veiled) letters(c)
        if (veiled) {
            layer(c, under, shown, 1 - shown, ::letters)
            layer(c, over, 1 - shown, shown) { n ->
                f!!.items.forEachIndexed { i, s ->
                    val b = f.slot(context, width, height, i)
                    val on = i == f.pick
                    glass.draw(n, b, radius, if (on) Key.Tone.PRIMARY else Key.Tone.LETTER, 0f)
                    word(n, s, b.centerX(), b.centerY(), if (s.length > 2 || s == Layouts.MORE) 17f else 27f, if (on) inkOnPrimary else ink, 500, b.width() - context.px(8))
                }
            }
        }
        if (columns == Layouts.QWERTY) active?.let { t ->
            if (t.key.tone == Key.Tone.LETTER && t.key.label.length == 1) boxes.getOrNull(keys.indexOf(t.key))?.let { bubble(c, t.key, it) }
        }
        if (moving) postInvalidateOnAnimation()
    }

    private fun one(c: Canvas, i: Int, down: Float, at: Touch?) {
        val k = keys[i]
        val b = boxes[i]
        glass.draw(c, b, radius, k.tone, down, at?.x ?: b.centerX(), at?.y ?: b.centerY())
        face(c, k, b)
    }

    private fun face(c: Canvas, k: Key, b: RectF) {
        val color = if (k.tone == Key.Tone.PRIMARY) inkOnPrimary else ink
        when {
            k.icon != 0 -> {
                val d = icons.getOrPut(k.icon) { context.getDrawable(k.icon)!!.mutate() }
                val s = context.px(23) / 2f
                d.setTint(color)
                d.setBounds((b.centerX() - s).toInt(), (b.centerY() - s).toInt(), (b.centerX() + s).toInt(), (b.centerY() + s).toInt())
                d.draw(c)
            }
            k.id == SPACE && k.label.isEmpty() -> wave(c, b)
            k.id == "language" -> {
                // 正在用的那个大，另一个小，斜着放。
                word(c, k.label.take(1), b.centerX() - context.px(6), b.centerY() - context.px(5), 16f, color, 500)
                word(c, k.label.drop(1), b.centerX() + context.px(8), b.centerY() + context.px(8), 13f, muted, 400)
            }
            else -> {
                val big = columns != Layouts.QWERTY || k.sub.isEmpty()
                val size = if (k.label.length == 1) 22f else if (k.tone == Key.Tone.LETTER && k.id != "numbers" && k.id != "back") 19f else 16f
                word(c, k.label, b.centerX(), b.centerY() + if (big) 0f else context.px(5).toFloat(), size, color, 500, b.width() - context.px(8))
                if (k.sub.isEmpty()) return
                if (columns == Layouts.QWERTY) word(c, k.sub, b.centerX(), b.top + context.px(12), 13f, muted, 400)
                else word(c, k.sub, b.right - context.px(if (k.sub.length > 1) 20 else 11), b.top + context.px(12), 13f, muted, 400)
            }
        }
    }

    private fun word(c: Canvas, s: String, x: Float, y: Float, sp: Float, color: Int, weight: Int, room: Float = 0f) {
        text.color = color
        text.typeface = UiKit.weight(weight)
        text.textSize = scaled * sp
        // 单手模式键窄了，长的键名缩一点放下。
        if (room > 0) text.measureText(s).let { if (it > room) text.textSize *= room / it }
        Flag.text(context, c, s, x, y - (text.ascent() + text.descent()) / 2, text)
    }

    /** 空格上的声波。 */
    private fun wave(c: Canvas, b: RectF) {
        val w = context.px(2).toFloat()
        text.color = ink
        WAVE.forEachIndexed { i, h ->
            val x = b.centerX() + (i - WAVE.size / 2) * w * 2.2f
            val half = context.px(h) / 2f
            c.drawRoundRect(x - w / 2, b.centerY() - half, x + w / 2, b.centerY() + half, w / 2, w / 2, text)
        }
    }

    /** 26 键按下时手指上方冒出来的大字。 */
    private fun bubble(c: Canvas, k: Key, b: RectF) {
        val grow = context.px(7)
        val h = context.px(54)
        balloon.set(b.left - grow, b.top - h - context.px(6), b.right + grow, b.top - context.px(6))
        if (balloon.left < context.px(3)) balloon.offset(context.px(3) - balloon.left, 0f)
        if (balloon.right > width - context.px(3)) balloon.offset(width - context.px(3) - balloon.right, 0f)
        balloonPaint.color = context.getColor(R.color.key_bubble)
        c.drawRoundRect(balloon, radius * 1.4f, radius * 1.4f, balloonPaint)
        word(c, k.label, balloon.centerX(), balloon.centerY(), 28f, ink, 500)
    }

    /** 单独画一层，[haze] 越大越糊。 */
    private fun layer(c: Canvas, node: RenderNode, haze: Float, alpha: Float, body: (Canvas) -> Unit) {
        node.setPosition(0, 0, width, height)
        body(node.beginRecording())
        node.endRecording()
        val r = haze * context.px(16)
        node.setRenderEffect(if (r < 0.5f) null else RenderEffect.createBlurEffect(r, r, Shader.TileMode.DECAL))
        node.alpha = alpha
        c.drawRenderNode(node)
    }

    private fun open(t: Touch): Boolean {
        val items = on.fan(t.key)
        if (items.isEmpty()) return false
        timer.removeCallbacksAndMessages(null)
        if (t.typed) on.retract(t.key)
        val letters = if (t.key.id.length == 1 && t.key.id[0].isDigit()) t.key.label.length else 0
        t.done = true
        t.fan = Fan(t.key, items, letters, if (letters > 0) letters * 2 else if (t.key.id == Layouts.SEP) 0 else -1).also { fan = it }
        Feel.mark(this)
        invalidate()
        return true
    }

    /** 等着点选的那层不选了。 */
    fun dismiss(): Boolean = fan?.takeIf { it.stuck }?.let { close(it) } != null

    private fun close(f: Fan) {
        f.stuck = false
        if (f.closeAt == 0L) f.closeAt = SystemClock.uptimeMillis()
        invalidate()
    }

    /** 看手指在哪一格。 */
    private fun aim(f: Fan, x: Float, y: Float, dx: Float, dy: Float) {
        if (!f.stuck) {
            // 按着的键也被盖住了：手指真挪开了才开始选，免得一松手就误选。
            if (f.pick < 0 && maxOf(abs(dx), abs(dy)) < context.px(14)) return
            if (f.letters > 0) {
                val (hx, hy) = f.home ?: (x to y).also { f.home = it }
                if (f.pick == f.from && maxOf(abs(x - hx), abs(y - hy)) < context.px(14)) return
            }
        }
        // 滑到键盘上面去松手就是不选。
        val at = f.find(x / width, y / height)
        if (at == f.pick) return
        f.pick = at
        if (at >= 0) Feel.step(this)
        invalidate()
    }

    private fun settle(f: Fan) {
        val s = f.items.getOrNull(f.pick)
        close(f)
        if (s == null) return
        Feel.function(this)
        on.fanned(f.key, s)
    }

    /** 贴着屏幕边的按下，系统会先扣住看是不是侧滑返回，边上那列键就慢半拍、按住也没反应。字母区不参与侧滑返回。 */
    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        super.onLayout(changed, l, t, r, b)
        if (changed) systemGestureExclusionRects = listOf(Rect(0, 0, r - l, b - t))
    }

    /** 点在缝里也算最近的那个键。 */
    private fun hit(x: Float, y: Float): Key? {
        var best = -1
        var near = context.px(14).toFloat()
        boxes.forEachIndexed { i, b ->
            val d = maxOf(b.left - x, x - b.right, b.top - y, y - b.bottom)
            if (d < near) {
                near = d
                best = i
            }
        }
        return keys.getOrNull(best)
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        val i = e.actionIndex
        fan?.takeIf { it.stuck }?.let { f ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE -> aim(f, e.x, e.y, 0f, 0f)
                MotionEvent.ACTION_UP -> settle(f)
                MotionEvent.ACTION_CANCEL -> close(f)
            }
            return true
        }
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                if (e.getToolType(i) == TOOL_PALM) return true
                val x = e.getX(i)
                val y = e.getY(i)
                active?.let { old ->
                    // 已经在选字、滑光标、说话或展开选项，继续由原来的手指控制。
                    if (old.sliding || old.held || old.fan != null) return true
                    timer.removeCallbacksAndMessages(null)
                    active = null
                    // 看候选时几乎同时碰到两处，两个触点都不算。
                    if (old.careful && !old.done && old.timing.together(e.eventTime)) {
                        calm(old)
                        invalidate()
                        return true
                    }
                    commit(old)
                }
                hit(x, y)?.let {
                    val timing = KeyTiming(e.eventTime, pressedAt, on.choosing())
                    pressedAt = e.eventTime
                    press(Touch(e.getPointerId(i), it, x, y, timing))
                }
            }
            MotionEvent.ACTION_MOVE -> active?.let { t ->
                val p = e.findPointerIndex(t.id)
                if (p >= 0) move(t, e.getX(p), e.getY(p), e.eventTime)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                val t = active?.takeIf { it.id == e.getPointerId(i) } ?: return true
                timer.removeCallbacksAndMessages(null)
                active = null
                val f = t.fan
                when {
                    e.flags and MotionEvent.FLAG_CANCELED != 0 -> {
                        revoke(t)
                        cancelGesture(t)
                    }
                    t.careful && !t.done && (t.timing.graze(e.eventTime) ||
                        maxOf(abs(e.getX(i) - t.x), abs(e.getY(i) - t.y)) > context.px(STRAY)) -> calm(t)
                    f != null -> {
                        if (f.pick < 0 && hit(e.getX(i), e.getY(i))?.id == t.key.id) f.stuck = true else settle(f)
                    }
                    t.held -> on.drop(t.key)
                    t.picking -> on.picked(true)
                    t.sliding -> if (t.key.id != DELETE) on.slid()
                    else -> {
                        fading = t
                        releasedAt = SystemClock.uptimeMillis()
                        commit(t)
                        Feel.release()
                    }
                }
            }
            MotionEvent.ACTION_CANCEL -> {
                // 系统认出是手掌，或者手势被它收走了：按下时打出去的那个字也要收回来。
                active?.let(::revoke)
                releaseAll()
            }
        }
        if (e.actionMasked != MotionEvent.ACTION_MOVE) invalidate()
        return true
    }

    private fun move(t: Touch, x: Float, y: Float, now: Long) {
        if (t.held) return on.drag(t.key, x, y)
        val dx = x - t.x
        val dy = y - t.y
        t.fan?.let { return aim(it, x, y, dx, dy) }
        if (t.careful) {
            // 蹭着滑过去的不算；看候选时也没有上滑、左右滑要认。
            if (!t.done && maxOf(abs(dx), abs(dy)) > context.px(STRAY)) {
                t.done = true
                timer.removeCallbacksAndMessages(null)
            }
            return
        }
        if (t.key.id == DELETE) {
            if (t.picking) return pick(t, dx)
            if (!t.sliding && -dx > context.px(START) && -dx > abs(dy) && on.pick(0) == 0) {
                timer.removeCallbacksAndMessages(null)
                t.sliding = true
                t.picking = true
                return pick(t, dx)
            }
            if (t.sliding || abs(dy) < context.px(28) || abs(dy) < abs(dx) * 1.3f) return
            t.sliding = true
            timer.removeCallbacksAndMessages(null)
            val back = dy > 0
            // 没字可删、没字可放时只轻轻一下，和真做了事分得开。
            if (!on.wipe(back)) Feel.step(this) else if (back) Feel.restore(this) else Feel.wipe(this)
            return
        }
        // 快打 9→6、6→3 时，抬指前常已滑过半行。先保住落下的键，不撤拼音、不弹数字层。
        if (t.typed && t.key.tone == Key.Tone.LETTER && !t.sliding && t.timing.protectTap(now)) return
        val ease = if (t.timing.hasty) 1.25f else 1f
        // 往上一划打出角上的数字或符号，不用等长按。
        if (t.key.long.isNotEmpty() && (!t.done || t.key.instant) && -dy > context.px(30) * ease && -dy > abs(dx) * 1.5f) {
            timer.removeCallbacksAndMessages(null)
            if (on.long(t.key)) {
                t.done = true
                t.held = true
                Feel.step(this)
            }
            return
        }
        if (t.key.id == SPACE) return
        val along = abs(dx) > abs(dy) * 1.4f
        if (!t.sliding) {
            // 不等长按，往展开的方向一划就出来：字母键往上，标点往下，表情往左。
            val far = context.px(24) * ease
            val open = when {
                t.key.id == Layouts.SEP -> !along && dy > far
                t.key.tone == Key.Tone.FUNCTION -> !t.done && maxOf(abs(dx), abs(dy)) > far
                else -> !along && -dy > far
            }
            if (open && open(t)) return aim(t.fan!!, x, y, dx, dy)
            if (t.key.tone != Key.Tone.LETTER || t.timing.composing) return
            // 手指已经在往旁边走，就是要滑，不是按住不动：别让长按抢走慢慢起步的滑动。
            if (along && abs(dx) > context.px(9)) timer.removeCallbacksAndMessages(null)
            // 起步要滑过半个多键：太灵敏的话，快打时手一歪光标就跑了。
            if (!along || abs(dx) < context.px(FAR) * ease || on.slide(0) == null) return
            timer.removeCallbacksAndMessages(null)
            if (t.typed) on.retract(t.key)
            t.sliding = true
            t.done = true
            t.lastX = x
            t.lastAt = now
            Feel.mark(this)
            // 起步这一段已经走了一个多字的路，马上动一格，不让手指再等。
            t.slid = on.slide(if (dx < 0) -1 else 1) ?: 0
            t.gone = t.slid.toFloat()
            return
        }
        // 慢慢滑一格一个字；手快才走得远，最多三倍。过了大半格就动，来回之间留半格余地，停住时不会来回跳。
        val d = (x - t.lastX) / resources.displayMetrics.density
        val speed = abs(d) / maxOf(1L, now - t.lastAt)
        t.lastX = x
        t.lastAt = now
        t.gone += d / CELL * (1 + 2 * ((speed - SLOW) / (SWIFT - SLOW)).coerceIn(0f, 1f))
        if (abs(t.gone - t.slid) < 0.75f) return
        val to = t.gone.roundToInt()
        val got = on.slide(to) ?: return
        if (got != t.slid) Feel.step(this)
        // 到头了就从这里重新算，往回一滑马上有反应。
        if (got != to) t.gone = got.toFloat()
        t.slid = got
    }

    /** 选几个字只看手指现在在哪，滑回来就退回去。前十个字一格一个，再往左越滑越快，长句也够得着。 */
    private fun pick(t: Touch, dx: Float) {
        val far = maxOf(0f, (-dx - context.px(START)) / context.px(13))
        val fast = maxOf(0f, far - 10)
        val got = on.pick((far + fast * fast / 8).toInt())
        if (got >= 0 && got != t.slid) Feel.step(this)
        t.slid = got
    }

    private fun press(t: Touch) {
        val k = t.key
        if (k.tone == Key.Tone.LETTER) Feel.letter(this) else Feel.function(this)
        active = t
        // 下一个键按下，上一个的光立刻灭：打得再快，亮着的也只有手指下面这个。
        fading = null
        timer.removeCallbacksAndMessages(null)
        if (k.id == DELETE) {
            // 删除按下就生效，按住先慢后快地连删。
            t.done = true
            on.tap(k)
            var n = 0
            timer.postDelayed(object : Runnable {
                override fun run() {
                    Feel.step(this@KeyPad)
                    on.tap(k)
                    timer.postDelayed(this, if (n++ < 12) 70 else 35)
                }
            }, 380)
            return
        }
        if (k.instant && !t.careful) {
            t.done = true
            t.typed = true
            on.tap(k)
        }
        if (k.id == SPACE) timer.postDelayed({
            if (!t.done && active === t) {
                t.primed = true
                on.prime(true)
            }
        }, 80)
        timer.postDelayed({
            if ((!t.done || t.typed && k.id != SPACE) && active === t && !open(t) && on.long(t.key)) {
                t.done = true
                t.held = true
                t.primed = false
                Feel.mark(this)
            }
        }, if (k.id == SPACE) 270 else if (k.instant) 420 else 220)
    }

    private fun calm(t: Touch) {
        if (!t.primed) return
        t.primed = false
        on.prime(false)
    }

    private fun cancelGesture(t: Touch) {
        when {
            t.picking -> on.picked(false)
            t.sliding && t.key.id != DELETE -> on.slid()
            t.held -> on.lost(t.key)
            t.fan != null -> fan = null
            else -> calm(t)
        }
    }

    /** 这一下不算数。 */
    private fun revoke(t: Touch) {
        t.done = true
        if (t.typed && t.key.tone == Key.Tone.LETTER && t.key.id != SPACE && !t.sliding && !t.held && t.fan == null) on.retract(t.key)
    }

    private fun commit(t: Touch) {
        calm(t)
        if (t.done) return
        t.done = true
        on.tap(t.key)
    }

    companion object {
        const val ROWS = 4
        const val DELETE = "delete"
        const val SPACE = "space"
        const val RADIUS = 13

        /** 键和键之间的缝。 */
        const val GAP_X = 5
        const val GAP_Y = 8
        private const val START = 18
        private const val FAR = 26
        private const val STRAY = 20

        /** `MotionEvent.TOOL_TYPE_PALM`，没有公开的名字。 */
        private const val TOOL_PALM = 5

        /** 滑光标：多少 dp 一个字，和慢、快两档的速度（dp/毫秒）。 */
        private const val CELL = 16f
        private const val SLOW = 0.35f
        private const val SWIFT = 1.6f
        private const val OPEN_MS = 190f
        private const val CLOSE_MS = 170f
        private val WAVE = intArrayOf(5, 11, 20, 14, 8, 12, 5)
        const val FADE_MS = 90f

        fun place(context: Context, width: Int, height: Int, columns: Float, x: Float, y: Float, w: Float, h: Float): RectF {
            // 26 键一排十个，缝收窄，宽度让给键面。
            val gx = context.px(if (columns == Layouts.QWERTY) 3 else GAP_X).toFloat()
            val gy = context.px(GAP_Y).toFloat()
            val cw = (width - gx) / columns
            val rh = (height - gy) / ROWS
            return RectF(x * cw + gx, y * rh + gy, (x + w) * cw, (y + h) * rh)
        }
    }
}
