package local.valley.voice.ime

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import local.valley.voice.Page
import local.valley.voice.VoiceService

/** 键盘进程到主进程语音服务的连线。一直绑着，对面被系统清掉时系统会替我们把它重新拉起来。 */
class VoiceLink(private val context: Context, private val on: Listener) {
    interface Listener {
        fun voicePhase(phase: Int)
        fun voiceLevel(level: Float)
        /** [made] 是译文，不是用户的原话，改它不该学词。 */
        fun voiceText(text: String, made: Boolean)
        fun voiceAnswer(question: String, text: String, ok: Boolean)
        fun voiceSay(text: String)
        fun voiceFailed()
        /** 记住了一处改词；[undo] 为真时可以撤销。 */
        fun voiceLearned(text: String, undo: Boolean)
        /** 个人词库里的词，一行一个。 */
        fun voiceWords(words: String)
        /** 整理好的文字；[ok] 为假时 [text] 是原因。 */
        fun voiceTidied(text: String, ok: Boolean)
        fun voiceSetup()
        /** 键盘上方页面的颜色；空是看不到。 */
        fun voiceShade(page: Page?)
        fun voiceLost()
    }

    private var remote: Messenger? = null
    private var bound = false
    private var shown = false

    private val inbox = Messenger(object : Handler(Looper.getMainLooper()) {
        override fun handleMessage(msg: Message) {
            when (msg.what) {
                VoiceService.PHASE -> on.voicePhase(msg.arg1)
                VoiceService.LEVEL -> on.voiceLevel(msg.arg1 / 1000f)
                VoiceService.TEXT -> on.voiceText(msg.data.getString("text").orEmpty(), msg.data.getBoolean("made"))
                VoiceService.ANSWER -> on.voiceAnswer(msg.data.getString("question").orEmpty(), msg.data.getString("text").orEmpty(), msg.data.getBoolean("ok"))
                VoiceService.SAY -> on.voiceSay(msg.data.getString("text").orEmpty())
                VoiceService.FAILED -> on.voiceFailed()
                VoiceService.LEARNED -> on.voiceLearned(msg.data.getString("text").orEmpty(), msg.arg1 == 1)
                VoiceService.WORDS -> on.voiceWords(msg.data.getString("text").orEmpty())
                VoiceService.SHADE -> on.voiceShade(Page.of(msg.data.getIntArray("page")))
                VoiceService.TIDIED -> on.voiceTidied(msg.data.getString("text").orEmpty(), msg.arg1 == 1)
                VoiceService.SETUP -> on.voiceSetup()
            }
        }
    })

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            remote = Messenger(service)
            send(VoiceService.HELLO)
            if (shown) send(VoiceService.SHOWN)
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            remote = null
            on.voiceLost()
        }

        // 应用更新后旧绑定作废，要自己重绑。
        override fun onBindingDied(name: ComponentName?) {
            close()
            on.voiceLost()
            open()
        }
    }

    fun open() {
        if (bound) return
        bound = context.bindService(
            Intent(context, VoiceService::class.java), connection, Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT,
        )
    }

    fun close() {
        if (bound) runCatching { context.unbindService(connection) }
        bound = false
        remote = null
    }

    fun shown(on: Boolean) {
        shown = on
        open()
        send(if (on) VoiceService.SHOWN else VoiceService.HIDDEN)
    }

    fun send(what: Int, arg: Int = 0, fill: (Bundle.() -> Unit)? = null): Boolean {
        val msg = Message.obtain(null, what, arg, 0)
        if (fill != null) msg.data = Bundle().apply(fill)
        msg.replyTo = inbox
        return remote?.let { r -> runCatching { r.send(msg) }.isSuccess } ?: false
    }
}
