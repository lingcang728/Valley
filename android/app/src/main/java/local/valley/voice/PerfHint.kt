package local.valley.voice

import android.content.Context
import android.os.PerformanceHintManager
import android.os.Process

/**
 * Android ADPF（PerformanceHintManager）薄封装：
 * 识别运算期间把 `valley-asr` 线程和当前结束线程登记进交互性能提示会话，
 * 提示系统调度器这是前台低延迟语音识别而非后台批处理任务；不强绑大核，避免温控震荡。
 * 设备不支持或被系统策略拒绝时静默降级，绝不影响正常出字。
 */
class PerfHint private constructor(
    private val session: PerformanceHintManager.Session?,
) : AutoCloseable {
    fun reportWorkNs(durationNs: Long) {
        if (durationNs <= 0L) return
        runCatching { session?.reportActualWorkDuration(durationNs) }
    }

    override fun close() {
        runCatching { session?.close() }
    }

    companion object {
        private const val TARGET_WORK_NS = 16_000_000L

        fun begin(context: Context, vararg extraTids: Int): PerfHint {
            val mgr = runCatching { context.getSystemService(PerformanceHintManager::class.java) }.getOrNull()
                ?: return PerfHint(null)
            val tids = buildList {
                add(Process.myTid())
                extraTids.filter { it > 0 }.forEach { add(it) }
            }.distinct().toIntArray()
            if (tids.isEmpty()) return PerfHint(null)
            val session = runCatching { mgr.createHintSession(tids, TARGET_WORK_NS) }.getOrNull()
            return PerfHint(session)
        }
    }
}
