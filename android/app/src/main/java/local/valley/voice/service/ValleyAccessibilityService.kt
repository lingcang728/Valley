package local.valley.voice.service

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.InputMethod
import android.graphics.Rect
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import local.valley.voice.asr.AsrEngine
import local.valley.voice.asr.AsrEngineMode
import local.valley.voice.asr.FakeTextAsrEngine
import local.valley.voice.asr.ModelArtifactDownloader
import local.valley.voice.asr.NativeNanoAsrEngine
import local.valley.voice.asr.OpenAiCompatibleAsrEngine
import local.valley.voice.polish.DeepSeekPolishClient
import local.valley.voice.safety.CommitDecision
import local.valley.voice.safety.CommitGuard
import local.valley.voice.safety.FallbackReason
import local.valley.voice.safety.FocusAnchor
import local.valley.voice.sync.AllowlistedHistoryPayload
import local.valley.voice.sync.AndroidKeystoreVault
import local.valley.voice.sync.DictationMode
import local.valley.voice.sync.SyncCoordinator
import local.valley.voice.sync.ValleyMobileRepository
import local.valley.voice.text.ValleyTextBridge
import java.io.File
import java.util.UUID

/**
 * 山谷无障碍悬浮与安全上屏服务（API 33+）。
 * - 使用 TYPE_ACCESSIBILITY_OVERLAY + FLAG_NOT_FOCUSABLE 悬浮层，不抢焦点、保留小布键盘。
 * - 默认交互：独立 × 取消 + ✓ 完成。
 * - 三阶段锚点一致才调用一次 AccessibilityInputConnection.commitText(text, 1, null)，
 *   绝不自动写剪贴板、绝不回退 ACTION_PASTE / ACTION_SET_TEXT、绝不重试、绝不点发送。
 */
class ValleyAccessibilityService : AccessibilityService() {

    private val mainHandler = Handler(Looper.getMainLooper())
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private lateinit var overlay: FloatingCapsuleOverlay
    private lateinit var vault: AndroidKeystoreVault
    private val fakeAsrEngine: AsrEngine = FakeTextAsrEngine()
    private var nativeNanoEngine: NativeNanoAsrEngine? = null
    private var cloudAsrEngine: OpenAiCompatibleAsrEngine? = null
    private val polishClient = DeepSeekPolishClient()

    private var activeSessionId: String? = null
    private var startAnchor: FocusAnchor? = null
    private var lastAnchor: FocusAnchor? = null
    private var imeComposingActive: Boolean = false

    override fun onServiceConnected() {
        super.onServiceConnected()
        _serviceConnected.value = true
        vault = AndroidKeystoreVault(this)
        nativeNanoEngine = NativeNanoAsrEngine(
            ModelArtifactDownloader(File(filesDir, "valley_models")),
        )
        cloudAsrEngine = OpenAiCompatibleAsrEngine(
            endpointProvider = { vault.getAsrEndpoint(OpenAiCompatibleAsrEngine.DEFAULT_ENDPOINT) },
            modelProvider = { vault.getAsrModel(OpenAiCompatibleAsrEngine.DEFAULT_MODEL) },
            apiKeyProvider = { vault.readAsrApiKeyInternal() },
        )
        overlay = FloatingCapsuleOverlay(
            context = this,
            onStart = { startDictationSession() },
            onDone = { finishDictationSession() },
            onCancel = { cancelDictationSession() },
        )
        overlay.showIdleBall()
    }

    override fun onCreateInputMethod(): InputMethod {
        return object : InputMethod(this) {
            override fun onUpdateSelection(
                oldSelStart: Int,
                oldSelEnd: Int,
                newSelStart: Int,
                newSelEnd: Int,
                candidatesStart: Int,
                candidatesEnd: Int,
            ) {
                super.onUpdateSelection(oldSelStart, oldSelEnd, newSelStart, newSelEnd, candidatesStart, candidatesEnd)
                imeComposingActive = candidatesStart >= 0 && candidatesEnd > candidatesStart
            }
        }
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        if (event == null) return
        lastAnchor = captureCurrentAnchor()
    }

    override fun onInterrupt() {
        cancelDictationSession()
        lastAnchor = null
    }

    override fun onDestroy() {
        _serviceConnected.value = false
        runCatching { ValleyMicForegroundService.stop(this) }
        runCatching { nativeNanoEngine?.close() }
        nativeNanoEngine = null
        cloudAsrEngine = null
        if (::overlay.isInitialized) overlay.dismiss()
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun startDictationSession() {
        activeSessionId = UUID.randomUUID().toString()
        startAnchor = captureCurrentAnchor()
        ValleyMicForegroundService.start(this)
        val mode = ValleyMobileRepository.currentMode()
        overlay.showRecordingCapsule(if (mode == DictationMode.DEEP) "整理听写" else "离线听写")
    }

    private fun cancelDictationSession() {
        activeSessionId = null
        startAnchor = null
        ValleyMicForegroundService.stop(this)
        if (::overlay.isInitialized) {
            overlay.showIdleBall()
        }
    }

    private fun finishDictationSession() {
        val sessionId = activeSessionId ?: return
        val capturedStart = startAnchor
        val stopAnchor = captureCurrentAnchor()
        activeSessionId = null
        startAnchor = null

        ValleyMicForegroundService.stop(this)
        overlay.showProcessingCapsule("识别中…")

        serviceScope.launch {
            delay(80L)
            val health = MicCaptureBus.health()
            val hasValidPcm = health.hasValidAudio

            val decodeResult = withContext(Dispatchers.Default) {
                val pcm = MicCaptureBus.pipeline.nextPendingChunk(flush = true)
                val samples = pcm?.samples ?: ShortArray(0)
                val activeEngine: AsrEngine = when (ValleyMobileRepository.currentAsrEngineMode()) {
                    AsrEngineMode.OPENAI_COMPATIBLE_API -> cloudAsrEngine ?: fakeAsrEngine
                    AsrEngineMode.COHERE_NANO_ARM64_CPU -> nativeNanoEngine ?: fakeAsrEngine
                    AsrEngineMode.PHASE1_FAKE_TEXT -> fakeAsrEngine
                }
                if (!hasValidPcm) {
                    Result.success("")
                } else {
                    val decoded = activeEngine.decodeChunk(samples, sessionId)
                    if (decoded.isSuccess && pcm != null) {
                        MicCaptureBus.pipeline.markChunkDecoded(pcm.endFrame)
                    }
                    decoded
                }
            }
            if (decodeResult.isFailure) {
                val msg = decodeResult.exceptionOrNull()?.message?.take(36) ?: "识别失败"
                overlay.showBriefToast("识别失败：$msg")
                mainHandler.postDelayed({ overlay.showIdleBall() }, 2400L)
                return@launch
            }
            val rawChunk = decodeResult.getOrDefault("")

            val normalized = ValleyTextBridge.normalize(rawChunk)
            val dict = ValleyMobileRepository.effectiveDictionary()
            val faithful = ValleyTextBridge.applyEffectiveDictionary(normalized, dict)

            val mode = ValleyMobileRepository.currentMode()
            val polish = polishClient.polishOrFallback(
                faithfulText = faithful,
                mode = mode,
                apiKeyProvider = { vault.readDeepSeekApiKeyInternal() },
                isOffline = ValleyMobileRepository.isOfflineMode(),
            )
            val finalText = polish.text

            val decision = deliverSafely(
                sessionId = sessionId,
                text = finalText,
                cancelled = false,
                hasValidPcm = hasValidPcm,
                startAnchor = capturedStart,
                stopAnchor = stopAnchor,
            )

            if (finalText.isNotBlank() && decision !is CommitDecision.Abort) {
                ValleyMobileRepository.appendLocalHistory(
                    AllowlistedHistoryPayload(
                        recordUuid = UUID.randomUUID().toString(),
                        text = finalText,
                        createdAtEpochMs = System.currentTimeMillis(),
                        mode = if (polish.usedPolish) DictationMode.DEEP else DictationMode.FAITHFUL,
                        sourceDeviceId = ValleyMobileRepository.DEVICE_ID,
                    )
                )
                SyncCoordinator.triggerAutoSync("dictation_finished")
            }

            when (decision) {
                is CommitDecision.AllowCommitOnce -> {
                    val toast = polish.briefNote ?: "已写入"
                    overlay.showBriefToast(toast)
                    mainHandler.postDelayed({ overlay.showIdleBall() }, 1800L)
                }
                is CommitDecision.FallbackManualCopy -> {
                    overlay.showManualCopyFallbackCard(
                        reason = fallbackLabel(decision.reason, polish.briefNote),
                        textToCopy = decision.text,
                    )
                }
                is CommitDecision.Abort -> {
                    overlay.showBriefToast(if (!hasValidPcm) "未采到有效声音" else "已取消")
                    mainHandler.postDelayed({ overlay.showIdleBall() }, 1800L)
                }
            }
        }
    }

    fun captureCurrentAnchor(): FocusAnchor? {
        val focused: AccessibilityNodeInfo = rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
            ?: return null
        val windowId = focused.windowId
        val pkg = focused.packageName?.toString().orEmpty()
        val bounds = Rect().also { focused.getBoundsInScreen(it) }
        val nodeKey = "${focused.viewIdResourceName.orEmpty()}#${focused.className}#${focused.inputType}#${bounds.left},${bounds.top},${bounds.right},${bounds.bottom}"
        val sensitive = CommitGuard.isSensitiveNode(focused)
        val hasIme = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            inputMethod?.currentInputConnection != null

        return FocusAnchor(
            windowId = windowId,
            packageName = pkg,
            nodeKey = nodeKey,
            selectionStart = focused.textSelectionStart,
            selectionEnd = focused.textSelectionEnd,
            isEditable = focused.isEditable && focused.isFocusable,
            isPasswordOrSensitive = sensitive,
            hasImeComposing = imeComposingActive,
            imeConnectionAvailable = hasIme,
        )
    }

    fun deliverSafely(
        sessionId: String,
        text: String,
        cancelled: Boolean,
        hasValidPcm: Boolean,
        startAnchor: FocusAnchor?,
        stopAnchor: FocusAnchor?,
    ): CommitDecision {
        val preCommitAnchor = captureCurrentAnchor()
        val decision = CommitGuard.evaluate(
            sessionId = sessionId,
            text = text,
            cancelled = cancelled,
            hasValidPcm = hasValidPcm,
            start = startAnchor,
            stop = stopAnchor,
            preCommit = preCommitAnchor,
        )
        if (decision is CommitDecision.AllowCommitOnce && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            inputMethod?.currentInputConnection?.commitText(decision.text, 1, null)
        }
        return decision
    }

    private fun fallbackLabel(reason: FallbackReason, polishNote: String?): String {
        val base = when (reason) {
            FallbackReason.IME_COMPOSING -> "小布候选词未上屏，请手动复制"
            FallbackReason.SENSITIVE_FIELD -> "敏感输入框禁用自动上屏"
            FallbackReason.WINDOW_CHANGED -> "窗口已切换，请手动复制"
            FallbackReason.NODE_CHANGED -> "输入框已变更，请手动复制"
            FallbackReason.SELECTION_CHANGED -> "光标位置变化，请手动复制"
            FallbackReason.NO_FOCUS -> "当前无有效输入框"
            FallbackReason.NOT_EDITABLE -> "当前区域不可编辑"
            FallbackReason.IME_UNAVAILABLE -> "无障碍输入通道未就绪"
            FallbackReason.UNCERTAIN_STATE -> "状态变化，请手动复制"
        }
        return if (polishNote != null) "$base · $polishNote" else base
    }

    companion object {
        private val _serviceConnected = MutableStateFlow(false)
        val serviceConnected: StateFlow<Boolean> = _serviceConnected.asStateFlow()
    }
}

