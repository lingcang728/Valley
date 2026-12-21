package local.valley.voice.safety

import android.text.InputType
import android.view.accessibility.AccessibilityNodeInfo

data class FocusAnchor(
    val windowId: Int,
    val packageName: String,
    val nodeKey: String,
    val selectionStart: Int,
    val selectionEnd: Int,
    val isEditable: Boolean,
    val isPasswordOrSensitive: Boolean,
    val hasImeComposing: Boolean,
    val imeConnectionAvailable: Boolean,
)

enum class FallbackReason {
    NO_FOCUS,
    NOT_EDITABLE,
    SENSITIVE_FIELD,
    IME_COMPOSING,
    IME_UNAVAILABLE,
    WINDOW_CHANGED,
    NODE_CHANGED,
    SELECTION_CHANGED,
    UNCERTAIN_STATE,
}

enum class AbortReason {
    CANCELLED,
    AUDIO_MUTED_OR_SILENT,
    EMPTY_TEXT,
}

sealed interface CommitDecision {
    data class AllowCommitOnce(val sessionId: String, val text: String) : CommitDecision
    data class FallbackManualCopy(val sessionId: String, val text: String, val reason: FallbackReason) : CommitDecision
    data class Abort(val sessionId: String, val reason: AbortReason) : CommitDecision
}

object CommitGuard {

    fun isSensitiveNode(node: AccessibilityNodeInfo): Boolean {
        if (node.isPassword) return true
        val variation = node.inputType and InputType.TYPE_MASK_VARIATION
        val inputClass = node.inputType and InputType.TYPE_MASK_CLASS
        if (inputClass == InputType.TYPE_CLASS_TEXT && (
                variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
            )
        ) {
            return true
        }
        if (inputClass == InputType.TYPE_CLASS_NUMBER && variation == InputType.TYPE_NUMBER_VARIATION_PASSWORD) {
            return true
        }
        val hint = "${node.hintText?.toString().orEmpty()} ${node.viewIdResourceName.orEmpty()}".lowercase()
        return hint.contains("password") || hint.contains("passwd") || hint.contains("otp") ||
            hint.contains("验证码") || hint.contains("密码") || hint.contains("支付")
    }

    fun evaluate(
        sessionId: String,
        text: String,
        cancelled: Boolean,
        hasValidPcm: Boolean,
        start: FocusAnchor?,
        stop: FocusAnchor?,
        preCommit: FocusAnchor?,
    ): CommitDecision {
        if (cancelled) return CommitDecision.Abort(sessionId, AbortReason.CANCELLED)
        if (!hasValidPcm) return CommitDecision.Abort(sessionId, AbortReason.AUDIO_MUTED_OR_SILENT)
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return CommitDecision.Abort(sessionId, AbortReason.EMPTY_TEXT)

        val healthErr = checkHealth(start)
            ?: checkHealth(stop)
            ?: checkHealth(preCommit)
        val reason = healthErr
            ?: compare(start!!, stop!!)
            ?: compare(start!!, preCommit!!)
            ?: compare(stop!!, preCommit!!)

        return if (reason != null) {
            CommitDecision.FallbackManualCopy(sessionId, trimmed, reason)
        } else {
            CommitDecision.AllowCommitOnce(sessionId, trimmed)
        }
    }

    private fun checkHealth(a: FocusAnchor?): FallbackReason? {
        if (a == null) return FallbackReason.NO_FOCUS
        if (!a.isEditable) return FallbackReason.NOT_EDITABLE
        if (a.isPasswordOrSensitive) return FallbackReason.SENSITIVE_FIELD
        if (a.hasImeComposing) return FallbackReason.IME_COMPOSING
        if (!a.imeConnectionAvailable) return FallbackReason.IME_UNAVAILABLE
        return null
    }

    private fun compare(a: FocusAnchor, b: FocusAnchor): FallbackReason? {
        if (a.windowId != b.windowId || a.packageName != b.packageName) return FallbackReason.WINDOW_CHANGED
        if (a.nodeKey != b.nodeKey) return FallbackReason.NODE_CHANGED
        if (a.selectionStart != b.selectionStart || a.selectionEnd != b.selectionEnd) return FallbackReason.SELECTION_CHANGED
        return null
    }
}
