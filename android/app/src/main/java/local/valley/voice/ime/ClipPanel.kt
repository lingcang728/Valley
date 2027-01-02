package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView
import local.valley.voice.Clip
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.px

/** 剪贴板历史：两列卡片，点一下就写进去，按住一条可以固定或删除。 */
@SuppressLint("ViewConstructor")
class ClipPanel(context: Context, private val clips: Clips, back: () -> Unit, private val use: (Clip) -> Unit) : LinearLayout(context) {
    private var all: List<Clip> = emptyList()
    /** 正摊开「固定 / 删除」的那条。 */
    private var open = ""
    private var sure = false

    private val wipe: TextView = UiKit.textAction(context, "清空", R.color.muted).apply {
        setOnClickListener {
            Feel.function(it)
            if (sure) clips.clear(::load)
            sure = !sure
            text = if (sure) "确定清空" else "清空"
        }
    }
    private val empty = UiKit.label(context, "", UiKit.FS_BODY, R.color.muted).apply { gravity = Gravity.CENTER }
    private val cards: RecyclerView.Adapter<Card> = object : RecyclerView.Adapter<Card>() {
        override fun getItemCount() = all.size
        override fun onCreateViewHolder(parent: ViewGroup, type: Int) = Card(context)
        override fun onBindViewHolder(h: Card, i: Int) = h.show(all[i])
    }

    init {
        orientation = VERTICAL
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(context.px(6), context.px(6), context.px(10), 0)
            addView(Parts.icon(context, R.drawable.ic_chevron_left, "返回") { back() }, LayoutParams(context.px(42), context.px(42)))
            addView(UiKit.label(context, "剪贴板", UiKit.FS_SECTION, R.color.ink), LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f))
            addView(wipe, LayoutParams(LayoutParams.WRAP_CONTENT, context.px(42)))
        }, LayoutParams(MATCH_PARENT, context.px(52)))
        addView(FrameLayout(context).apply {
            addView(RecyclerView(context).apply {
                layoutManager = GridLayoutManager(context, 2)
                adapter = cards
                itemAnimator = null
                overScrollMode = OVER_SCROLL_NEVER
                clipToPadding = false
                setPadding(context.px(10), context.px(2), context.px(10), context.px(10))
            }, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(empty, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        }, LayoutParams(MATCH_PARENT, 0, 1f))
        load()
    }

    /** 电脑上刚复制的，打开面板时去取，到了就补进来；正摊开一条或要清空时不打断。 */
    private val arrived = { if (open.isEmpty() && !sure) load() }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        clips.changed = arrived
        clips.pull()
    }

    override fun onDetachedFromWindow() {
        if (clips.changed === arrived) clips.changed = null
        super.onDetachedFromWindow()
    }

    @SuppressLint("NotifyDataSetChanged")
    fun load() = clips.list { got, off ->
        all = got
        open = ""
        empty.text = if (off) "剪贴板历史关着，在山谷设置里打开" else if (got.isEmpty()) "复制过的文字和图片会出现在这里" else ""
        wipe.visibility = if (got.isEmpty()) View.INVISIBLE else View.VISIBLE
        cards.notifyDataSetChanged()
    }

    private inner class Card(context: Context) : RecyclerView.ViewHolder(FrameLayout(context)) {
        private val box = itemView as FrameLayout
        private var clip: Clip? = null
        private val words = UiKit.label(context, "", UiKit.FS_BODY, R.color.ink).apply {
            maxLines = 3
            ellipsize = TextUtils.TruncateAt.END
            setPadding(context.px(12), context.px(9), context.px(12), context.px(9))
        }
        private val picture = ImageView(context).apply {
            scaleType = ImageView.ScaleType.CENTER_CROP
            clipToOutline = true
            background = UiKit.shape(context, R.color.surface_high, RADIUS, stroke = false)
        }
        private val pin = UiKit.vectorIcon(context, R.drawable.ic_bookmark_add, 16, R.color.accent_ink_soft, "已固定")
        private val fix = act("") { c -> clips.pin(c, ::load) }
        private val acts = LinearLayout(context).apply {
            gravity = Gravity.CENTER
            addView(fix, LayoutParams(0, MATCH_PARENT, 1f))
            addView(act("删除") { c -> clips.delete(c, ::load) }, LayoutParams(0, MATCH_PARENT, 1f))
        }

        private fun act(name: String, run: (Clip) -> Unit): TextView = UiKit.label(context, name, UiKit.FS_BODY, R.color.ink).apply {
            gravity = Gravity.CENTER
            background = UiKit.ripple(context, radiusDp = RADIUS)
            setOnClickListener {
                Feel.function(it)
                clip?.let(run)
            }
        }

        init {
            box.layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, context.px(84)).apply { setMargins(context.px(4), context.px(4), context.px(4), context.px(4)) }
            box.background = Parts.ground(context, RADIUS)
            box.addView(words, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            val m = context.px(4)
            box.addView(picture, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT).apply { setMargins(m, m, m, m) })
            box.addView(pin, FrameLayout.LayoutParams(context.px(16), context.px(16), Gravity.END or Gravity.TOP).apply { setMargins(0, context.px(7), context.px(7), 0) })
            box.addView(acts, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            UiKit.pressFeedback(box)
            box.setOnClickListener {
                Feel.function(it)
                clip?.let(use)
            }
            box.setOnLongClickListener {
                val was = all.indexOfFirst { c -> c.id == open }
                open = clip?.id.orEmpty()
                if (was >= 0) cards.notifyItemChanged(was)
                cards.notifyItemChanged(bindingAdapterPosition)
                true
            }
        }

        fun show(c: Clip) {
            clip = c
            val acting = c.id == open
            acts.visibility = if (acting) View.VISIBLE else View.GONE
            fix.text = if (c.pinned) "取消固定" else "固定"
            pin.visibility = if (c.pinned && !acting) View.VISIBLE else View.GONE
            words.visibility = if (!c.image && !acting) View.VISIBLE else View.GONE
            words.text = c.body.trim()
            picture.visibility = if (c.image && !acting) View.VISIBLE else View.GONE
            picture.setImageDrawable(null)
            box.contentDescription = if (c.image) "图片" else c.body.take(60)
            if (c.image) clips.thumb(c, context.px(160)) { if (clip?.id == c.id) picture.setImageBitmap(it) }
        }
    }

    private companion object {
        const val RADIUS = 16
    }
}
