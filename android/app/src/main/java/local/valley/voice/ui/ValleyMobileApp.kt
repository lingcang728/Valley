package local.valley.voice.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Book
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Mic
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import local.valley.voice.asr.AsrEngine
import local.valley.voice.asr.AsrEngineMode
import local.valley.voice.asr.DimensityBenchmarkReport
import local.valley.voice.asr.DimensityBenchmarkRunner
import local.valley.voice.asr.FakeTextAsrEngine
import local.valley.voice.asr.ModelArtifactDownloader
import local.valley.voice.asr.ModelRegistry
import local.valley.voice.asr.NativeNanoAsrEngine
import local.valley.voice.asr.OpenAiCompatibleAsrEngine
import local.valley.voice.polish.DeepSeekPolishClient
import local.valley.voice.service.MicCaptureBus
import local.valley.voice.service.ValleyAccessibilityService
import local.valley.voice.service.ValleyMicForegroundService
import local.valley.voice.sync.AllowlistedHistoryPayload
import local.valley.voice.sync.AndroidKeystoreVault
import local.valley.voice.sync.DictationMode
import local.valley.voice.sync.SyncActivityState
import local.valley.voice.sync.SyncCoordinator
import local.valley.voice.sync.ValleyMobileRepository
import local.valley.voice.text.EffectiveAliasEntry
import local.valley.voice.text.ValleyTextBridge
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.UUID

private enum class MobileTab(val label: String) {
    DICTATION("听写"),
    DICTIONARY("词典"),
    SETTINGS("设置"),
}

@Composable
fun ValleyMobileApp(
    micPermissionGranted: Boolean = false,
    accessibilityEnabledInSettings: Boolean = false,
    onRequestMicPermission: () -> Unit = {},
    onOpenAccessibilitySettings: () -> Unit = {},
    onLaunchQrScanner: (workerUrl: String) -> Unit = {},
    onSubmitManualPairingCode: (workerUrl: String, code: String) -> Unit = { _, _ -> },
) {
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val vault = remember(context) { AndroidKeystoreVault(context) }
    val downloader = remember(context) {
        ModelArtifactDownloader(File(context.filesDir, "valley_models"))
    }
    val polishClient = remember { DeepSeekPolishClient() }
    val cloudAsrEngine = remember(vault) {
        OpenAiCompatibleAsrEngine(
            endpointProvider = { vault.getAsrEndpoint(OpenAiCompatibleAsrEngine.DEFAULT_ENDPOINT) },
            modelProvider = { vault.getAsrModel(OpenAiCompatibleAsrEngine.DEFAULT_MODEL) },
            apiKeyProvider = { vault.readAsrApiKeyInternal() },
        )
    }

    val scope = rememberCoroutineScope()
    var activeTab by remember { mutableStateOf(MobileTab.DICTATION) }
    var hasDeepSeekKey by remember(vault) { mutableStateOf(vault.hasDeepSeekApiKey()) }
    var hasAsrKey by remember(vault) { mutableStateOf(vault.hasAsrApiKey()) }
    var showKeyDialog by remember { mutableStateOf(false) }
    var showAsrDialog by remember { mutableStateOf(false) }
    var showAddTermDialog by remember { mutableStateOf(false) }
    var showPairingDialog by remember { mutableStateOf(false) }
    var showModelDialog by remember { mutableStateOf(false) }
    var benchmarkRunning by remember { mutableStateOf(false) }
    var benchmarkReport by remember { mutableStateOf<DimensityBenchmarkReport?>(null) }

    var inAppRecording by remember { mutableStateOf(false) }
    var inAppProcessing by remember { mutableStateOf(false) }
    var inAppStatus by remember { mutableStateOf<String?>(null) }
    var scratchpad by remember { mutableStateOf("") }

    val serviceConnected by ValleyAccessibilityService.serviceConnected.collectAsState()
    val accessibilityReady = serviceConnected || accessibilityEnabledInSettings
    val mode by ValleyMobileRepository.mode.collectAsState()
    val offlineMode by ValleyMobileRepository.offlineMode.collectAsState()
    val asrEngineMode by ValleyMobileRepository.asrEngineMode.collectAsState()
    val history by ValleyMobileRepository.history.collectAsState()
    val dictionary by ValleyMobileRepository.dictionary.collectAsState()
    val isPaired by SyncCoordinator.isPaired.collectAsState()
    val workerUrl by SyncCoordinator.workerUrl.collectAsState()
    val syncActivity by SyncCoordinator.activity.collectAsState()

    val nanoInstalled = remember(downloader) {
        downloader.verifyInstalled(ModelRegistry.COHERE_NANO_Q8_BASELINE)
    }

    fun toggleInAppDictation() {
        if (inAppProcessing) return
        if (!micPermissionGranted) {
            onRequestMicPermission()
            inAppStatus = "请先授予麦克风权限"
            return
        }
        if (!inAppRecording) {
            inAppStatus = "正在录音… 说完再点一次完成"
            inAppRecording = true
            ValleyMicForegroundService.start(context)
            return
        }
        inAppRecording = false
        inAppProcessing = true
        inAppStatus = "识别处理中…"
        ValleyMicForegroundService.stop(context)
        scope.launch {
            delay(80L)
            val health = MicCaptureBus.health()
            if (!health.hasValidAudio) {
                inAppProcessing = false
                inAppStatus = "未采到有效声音（请靠近麦克风重试）"
                return@launch
            }
            val sessionId = UUID.randomUUID().toString()
            val decodeRes = withContext(Dispatchers.Default) {
                val pcm = MicCaptureBus.pipeline.nextPendingChunk(flush = true)
                val samples = pcm?.samples ?: ShortArray(0)
                val engine: AsrEngine = when (asrEngineMode) {
                    AsrEngineMode.OPENAI_COMPATIBLE_API -> cloudAsrEngine
                    AsrEngineMode.COHERE_NANO_ARM64_CPU -> NativeNanoAsrEngine(downloader)
                    AsrEngineMode.PHASE1_FAKE_TEXT -> FakeTextAsrEngine()
                }
                val res = engine.decodeChunk(samples, sessionId)
                if (engine is NativeNanoAsrEngine) engine.close()
                if (res.isSuccess && pcm != null) {
                    MicCaptureBus.pipeline.markChunkDecoded(pcm.endFrame)
                }
                res
            }
            if (decodeRes.isFailure) {
                inAppProcessing = false
                inAppStatus = "识别失败：${decodeRes.exceptionOrNull()?.message?.take(60) ?: "未知错误"}"
                return@launch
            }
            val raw = decodeRes.getOrDefault("")
            val normalized = ValleyTextBridge.normalize(raw)
            val faithful = ValleyTextBridge.applyEffectiveDictionary(normalized, ValleyMobileRepository.effectiveDictionary())
            val polish = polishClient.polishOrFallback(
                faithfulText = faithful,
                mode = mode,
                apiKeyProvider = { vault.readDeepSeekApiKeyInternal() },
                isOffline = offlineMode,
            )
            val finalText = polish.text.trim()
            if (finalText.isNotEmpty()) {
                scratchpad = if (scratchpad.isBlank()) finalText else "$scratchpad\n$finalText"
                ValleyMobileRepository.appendLocalHistory(
                    AllowlistedHistoryPayload(
                        recordUuid = UUID.randomUUID().toString(),
                        text = finalText,
                        createdAtEpochMs = System.currentTimeMillis(),
                        mode = if (polish.usedPolish) DictationMode.DEEP else DictationMode.FAITHFUL,
                        sourceDeviceId = ValleyMobileRepository.DEVICE_ID,
                    ),
                )
                SyncCoordinator.triggerAutoSync("dictation_finished")
                inAppStatus = polish.briefNote ?: "已完成听写（${finalText.length} 字）"
            } else {
                inAppStatus = "未识别到文字"
            }
            inAppProcessing = false
        }
    }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        bottomBar = {
            NavigationBar(containerColor = MaterialTheme.colorScheme.surface) {
                MobileTab.entries.forEach { tab ->
                    val icon = when (tab) {
                        MobileTab.DICTATION -> Icons.Outlined.Mic
                        MobileTab.DICTIONARY -> Icons.Outlined.Book
                        MobileTab.SETTINGS -> Icons.Outlined.Settings
                    }
                    NavigationBarItem(
                        selected = activeTab == tab,
                        onClick = { activeTab = tab },
                        icon = { Icon(icon, contentDescription = tab.label) },
                        label = { Text(tab.label, style = MaterialTheme.typography.labelMedium) },
                    )
                }
            }
        }
    ) { innerPadding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .padding(horizontal = 16.dp)
        ) {
            when (activeTab) {
                MobileTab.DICTATION -> DictationScreen(
                    mode = mode,
                    onModeChange = { ValleyMobileRepository.setMode(it) },
                    history = history,
                    micReady = micPermissionGranted,
                    accessibilityReady = accessibilityReady,
                    asrMode = asrEngineMode,
                    isRecording = inAppRecording,
                    isProcessing = inAppProcessing,
                    statusMessage = inAppStatus,
                    scratchpad = scratchpad,
                    onScratchpadChange = { scratchpad = it },
                    onToggleRecord = { toggleInAppDictation() },
                    onOpenAccessibilitySettings = onOpenAccessibilitySettings,
                    onManualCopy = { text -> clipboard.setText(AnnotatedString(text)) },
                    onDeleteRecord = { recordUuid ->
                        ValleyMobileRepository.deleteHistory(recordUuid)
                        SyncCoordinator.triggerAutoSync("history_deleted")
                    },
                )
                MobileTab.DICTIONARY -> DictionaryScreen(
                    version = dictionary.version,
                    entries = dictionary.entries,
                    onAddTermClick = { showAddTermDialog = true },
                )
                MobileTab.SETTINGS -> SettingsScreen(
                    micPermissionGranted = micPermissionGranted,
                    accessibilityReady = accessibilityReady,
                    hasDeepSeekKey = hasDeepSeekKey,
                    hasAsrKey = hasAsrKey,
                    isPaired = isPaired,
                    syncActivity = syncActivity,
                    offlineMode = offlineMode,
                    asrEngineMode = asrEngineMode,
                    onToggleOffline = { nextOffline ->
                        ValleyMobileRepository.setOfflineMode(nextOffline)
                        if (!nextOffline) {
                            SyncCoordinator.triggerAutoSync("online_resumed")
                        }
                    },
                    onRequestMicPermission = onRequestMicPermission,
                    onOpenAccessibilitySettings = onOpenAccessibilitySettings,
                    onOpenAsrDialog = { showAsrDialog = true },
                    onOpenDeepSeekKeyDialog = { showKeyDialog = true },
                    onOpenPairingDialog = { showPairingDialog = true },
                    onOpenModelDialog = { showModelDialog = true },
                )
            }
        }
    }

    if (showKeyDialog) {
        DeepSeekKeyDialog(
            hasExistingKey = hasDeepSeekKey,
            onSave = { rawKey ->
                vault.storeDeepSeekApiKey(rawKey)
                hasDeepSeekKey = vault.hasDeepSeekApiKey()
                showKeyDialog = false
            },
            onClear = {
                vault.clearDeepSeekApiKey()
                hasDeepSeekKey = false
                showKeyDialog = false
            },
            onDismiss = { showKeyDialog = false },
        )
    }

    if (showPairingDialog) {
        DevicePairingDialog(
            initialWorkerUrl = workerUrl,
            isPaired = isPaired,
            onScanQr = { url ->
                showPairingDialog = false
                onLaunchQrScanner(url)
            },
            onSubmitManualCode = { url, code ->
                showPairingDialog = false
                onSubmitManualPairingCode(url, code)
            },
            onRevokeLocal = {
                SyncCoordinator.revokeLocalPairing()
                showPairingDialog = false
            },
            onDismiss = { showPairingDialog = false },
        )
    }

    if (showAsrDialog) {
        AsrApiDialog(
            initialEndpoint = vault.getAsrEndpoint(OpenAiCompatibleAsrEngine.DEFAULT_ENDPOINT),
            initialModel = vault.getAsrModel(OpenAiCompatibleAsrEngine.DEFAULT_MODEL),
            hasExistingKey = hasAsrKey,
            onSave = { endpoint, model, rawKey ->
                vault.setAsrEndpoint(endpoint)
                vault.setAsrModel(model)
                if (rawKey.isNotBlank()) {
                    vault.storeAsrApiKey(rawKey)
                    hasAsrKey = vault.hasAsrApiKey()
                }
                ValleyMobileRepository.setAsrEngineMode(AsrEngineMode.OPENAI_COMPATIBLE_API)
                showAsrDialog = false
            },
            onClearKey = {
                vault.clearAsrApiKey()
                hasAsrKey = false
            },
            onDismiss = { showAsrDialog = false },
        )
    }

    if (showAddTermDialog) {
        AddTermDialog(
            onSave = { canonical, alias ->
                ValleyMobileRepository.addLocalDictionaryEntry(canonical, alias)
                showAddTermDialog = false
            },
            onDismiss = { showAddTermDialog = false },
        )
    }

    if (showModelDialog) {
        OfflineModelDialog(
            currentMode = asrEngineMode,
            nanoInstalled = nanoInstalled,
            benchmarkRunning = benchmarkRunning,
            benchmarkReport = benchmarkReport,
            onSelectMode = { next -> ValleyMobileRepository.setAsrEngineMode(next) },
            onRunBenchmark = {
                if (benchmarkRunning) return@OfflineModelDialog
                benchmarkRunning = true
                scope.launch {
                    val useNative = asrEngineMode == AsrEngineMode.COHERE_NANO_ARM64_CPU && nanoInstalled
                    val nativeEngine = if (useNative) NativeNanoAsrEngine(downloader) else null
                    val fallbackEngine = FakeTextAsrEngine()
                    val report = runCatching {
                        DimensityBenchmarkRunner.runTenRoundBaseline(
                            modelId = if (useNative) ModelRegistry.COHERE_NANO_Q8_BASELINE.id else "phase1-fake-text",
                            initBlock = { nativeEngine?.ensureInitialized()?.getOrThrow() },
                            decodeOnce = { pcm, idx ->
                                (nativeEngine ?: fallbackEngine).decodeChunk(pcm, "bench-$idx")
                            },
                        )
                    }.getOrNull()
                    nativeEngine?.close()
                    benchmarkReport = report
                    benchmarkRunning = false
                }
            },
            onDismiss = { showModelDialog = false },
        )
    }
}

@Composable
private fun DeepSeekKeyDialog(
    hasExistingKey: Boolean,
    onSave: (String) -> Unit,
    onClear: () -> Unit,
    onDismiss: () -> Unit,
) {
    var apiKeyInput by remember { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("DeepSeek API Key") },
        text = {
            OutlinedTextField(
                value = apiKeyInput,
                onValueChange = { apiKeyInput = it },
                singleLine = true,
                placeholder = { Text(if (hasExistingKey) "输入新 Key 覆盖" else "sk-...") },
                visualTransformation = PasswordVisualTransformation(),
                modifier = Modifier.fillMaxWidth(),
            )
        },
        confirmButton = {
            Button(
                onClick = {
                    val key = apiKeyInput
                    apiKeyInput = ""
                    onSave(key)
                },
                enabled = apiKeyInput.trim().isNotEmpty(),
            ) {
                Text("保存")
            }
        },
        dismissButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (hasExistingKey) {
                    TextButton(onClick = onClear) { Text("清除") }
                }
                TextButton(onClick = onDismiss) { Text("取消") }
            }
        },
    )
}

@Composable
private fun DevicePairingDialog(
    initialWorkerUrl: String,
    isPaired: Boolean,
    onScanQr: (workerUrl: String) -> Unit,
    onSubmitManualCode: (workerUrl: String, code: String) -> Unit,
    onRevokeLocal: () -> Unit,
    onDismiss: () -> Unit,
) {
    var serverUrl by remember(initialWorkerUrl) { mutableStateOf(initialWorkerUrl) }
    var manualCode by remember { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("与电脑端配对") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                OutlinedTextField(
                    value = serverUrl,
                    onValueChange = { serverUrl = it },
                    singleLine = true,
                    placeholder = { Text("https://sync.example.workers.dev") },
                    modifier = Modifier.fillMaxWidth(),
                )
                Button(
                    onClick = { onScanQr(serverUrl.trim()) },
                    modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp),
                ) {
                    Text("扫描二维码")
                }
                OutlinedTextField(
                    value = manualCode,
                    onValueChange = { manualCode = it.uppercase() },
                    singleLine = true,
                    placeholder = { Text("输入 8 位配对码") },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            Button(
                onClick = { onSubmitManualCode(serverUrl.trim(), manualCode.trim()) },
                enabled = manualCode.trim().length >= 8 && serverUrl.trim().startsWith("http"),
            ) {
                Text("配对")
            }
        },
        dismissButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (isPaired) {
                    TextButton(onClick = onRevokeLocal) { Text("解除配对") }
                }
                TextButton(onClick = onDismiss) { Text("取消") }
            }
        },
    )
}

@Composable
private fun AsrApiDialog(
    initialEndpoint: String,
    initialModel: String,
    hasExistingKey: Boolean,
    onSave: (endpoint: String, model: String, apiKey: String) -> Unit,
    onClearKey: () -> Unit,
    onDismiss: () -> Unit,
) {
    var endpoint by remember(initialEndpoint) { mutableStateOf(initialEndpoint) }
    var model by remember(initialModel) { mutableStateOf(initialModel) }
    var apiKey by remember { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("语音识别接口 (OpenAI 兼容)") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = endpoint,
                    onValueChange = { endpoint = it },
                    singleLine = true,
                    label = { Text("接口地址") },
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = model,
                    onValueChange = { model = it },
                    singleLine = true,
                    label = { Text("模型名称") },
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = apiKey,
                    onValueChange = { apiKey = it },
                    singleLine = true,
                    label = { Text("API Key（本地自建可留空）") },
                    placeholder = { Text(if (hasExistingKey) "已保存，输入新 Key 覆盖" else "sk-...") },
                    visualTransformation = PasswordVisualTransformation(),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            Button(
                onClick = { onSave(endpoint.trim(), model.trim(), apiKey.trim()) },
                enabled = endpoint.trim().startsWith("http"),
            ) {
                Text("保存并启用")
            }
        },
        dismissButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (hasExistingKey) {
                    TextButton(onClick = onClearKey) { Text("清 Key") }
                }
                TextButton(onClick = onDismiss) { Text("取消") }
            }
        },
    )
}

@Composable
private fun AddTermDialog(
    onSave: (canonical: String, alias: String) -> Unit,
    onDismiss: () -> Unit,
) {
    var canonical by remember { mutableStateOf("") }
    var alias by remember { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("添加词条") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = canonical,
                    onValueChange = { canonical = it },
                    singleLine = true,
                    label = { Text("正确写法（如 山谷Valley）") },
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = alias,
                    onValueChange = { alias = it },
                    singleLine = true,
                    label = { Text("常听错写法（可选）") },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            Button(
                onClick = { onSave(canonical, alias) },
                enabled = canonical.trim().isNotEmpty(),
            ) {
                Text("添加")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("取消") }
        },
    )
}

@Composable
private fun DictationScreen(
    mode: DictationMode,
    onModeChange: (DictationMode) -> Unit,
    history: List<AllowlistedHistoryPayload>,
    micReady: Boolean,
    accessibilityReady: Boolean,
    asrMode: AsrEngineMode,
    isRecording: Boolean,
    isProcessing: Boolean,
    statusMessage: String?,
    scratchpad: String,
    onScratchpadChange: (String) -> Unit,
    onToggleRecord: () -> Unit,
    onOpenAccessibilitySettings: () -> Unit,
    onManualCopy: (String) -> Unit,
    onDeleteRecord: (String) -> Unit,
) {
    val timeFormatter = remember { SimpleDateFormat("HH:mm", Locale.getDefault()) }
    val engineLabel = when (asrMode) {
        AsrEngineMode.OPENAI_COMPATIBLE_API -> "语音识别 API"
        AsrEngineMode.COHERE_NANO_ARM64_CPU -> "Cohere Nano"
        AsrEngineMode.PHASE1_FAKE_TEXT -> "阶段 1 假文本"
    }

    Column(modifier = Modifier.fillMaxSize()) {
        Spacer(Modifier.height(12.dp))
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("听写", style = MaterialTheme.typography.titleLarge)
            Text(
                text = engineLabel,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Spacer(Modifier.height(10.dp))

        Surface(
            shape = RoundedCornerShape(18.dp),
            color = MaterialTheme.colorScheme.surface,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "麦克风：${if (micReady) "已授权" else "未授权"} · 悬浮球：${if (accessibilityReady) "已开启" else "未开启"}",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (!accessibilityReady) {
                        TextButton(onClick = onOpenAccessibilitySettings) {
                            Text("开启悬浮球")
                        }
                    }
                }
                OutlinedTextField(
                    value = scratchpad,
                    onValueChange = onScratchpadChange,
                    placeholder = { Text("应用内试说区：点下方按钮录音，或开启悬浮球在微信/备忘录里直接上屏") },
                    minLines = 2,
                    maxLines = 4,
                    modifier = Modifier.fillMaxWidth(),
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Button(
                        onClick = onToggleRecord,
                        enabled = !isProcessing,
                        modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp),
                    ) {
                        Icon(
                            if (isRecording) Icons.Outlined.Stop else Icons.Outlined.Mic,
                            contentDescription = null,
                        )
                        Spacer(Modifier.padding(horizontal = 4.dp))
                        Text(
                            when {
                                isProcessing -> "识别中…"
                                isRecording -> "完成听写"
                                else -> "开始试说"
                            },
                        )
                    }
                    if (scratchpad.isNotBlank()) {
                        OutlinedButton(
                            onClick = { onManualCopy(scratchpad) },
                            modifier = Modifier.defaultMinSize(minHeight = 48.dp),
                        ) { Text("复制") }
                    }
                }
                if (!statusMessage.isNullOrBlank()) {
                    Text(
                        text = statusMessage,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
        }

        Spacer(Modifier.height(10.dp))

        LazyColumn(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            items(history, key = { it.recordUuid }) { item ->
                Surface(
                    shape = RoundedCornerShape(16.dp),
                    color = MaterialTheme.colorScheme.surface,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier.padding(14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(item.text, style = MaterialTheme.typography.bodyLarge)
                            Spacer(Modifier.height(4.dp))
                            Text(
                                text = timeFormatter.format(Date(item.createdAtEpochMs)),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        IconButton(
                            onClick = { onManualCopy(item.text) },
                            modifier = Modifier.defaultMinSize(minWidth = 48.dp, minHeight = 48.dp),
                        ) {
                            Icon(Icons.Outlined.ContentCopy, contentDescription = "复制记录")
                        }
                        IconButton(
                            onClick = { onDeleteRecord(item.recordUuid) },
                            modifier = Modifier.defaultMinSize(minWidth = 48.dp, minHeight = 48.dp),
                        ) {
                            Icon(Icons.Outlined.DeleteOutline, contentDescription = "删除记录")
                        }
                    }
                }
            }
        }

        Spacer(Modifier.height(12.dp))

        Surface(
            shape = RoundedCornerShape(20.dp),
            color = MaterialTheme.colorScheme.surface,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier.padding(16.dp).fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (mode == DictationMode.FAITHFUL) {
                    Button(
                        onClick = { onModeChange(DictationMode.FAITHFUL) },
                        modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp),
                    ) { Text("忠实听写") }
                    OutlinedButton(
                        onClick = { onModeChange(DictationMode.DEEP) },
                        modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp),
                    ) { Text("整理") }
                } else {
                    OutlinedButton(
                        onClick = { onModeChange(DictationMode.FAITHFUL) },
                        modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp),
                    ) { Text("忠实听写") }
                    Button(
                        onClick = { onModeChange(DictationMode.DEEP) },
                        modifier = Modifier.weight(1f).defaultMinSize(minHeight = 48.dp),
                    ) { Text("整理") }
                }
            }
        }
        Spacer(Modifier.height(12.dp))
    }
}

@Composable
private fun DictionaryScreen(
    version: Long,
    entries: List<EffectiveAliasEntry>,
    onAddTermClick: () -> Unit,
) {
    Column(modifier = Modifier.fillMaxSize()) {
        Spacer(Modifier.height(12.dp))
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("词典", style = MaterialTheme.typography.titleLarge)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = "v$version · ${entries.size} 条",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                OutlinedButton(
                    onClick = onAddTermClick,
                    modifier = Modifier.defaultMinSize(minHeight = 40.dp),
                ) {
                    Icon(Icons.Outlined.Add, contentDescription = "添加词条")
                    Text("添加")
                }
            }
        }
        Spacer(Modifier.height(12.dp))
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            items(entries, key = { it.canonical }) { entry ->
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    color = MaterialTheme.colorScheme.surface,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp)) {
                        Text(entry.canonical, style = MaterialTheme.typography.titleMedium)
                        if (entry.aliases.isNotEmpty()) {
                            Spacer(Modifier.height(4.dp))
                            Text(
                                text = entry.aliases.joinToString(" · "),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun OfflineModelDialog(
    currentMode: AsrEngineMode,
    nanoInstalled: Boolean,
    benchmarkRunning: Boolean,
    benchmarkReport: DimensityBenchmarkReport?,
    onSelectMode: (AsrEngineMode) -> Unit,
    onRunBenchmark: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("离线识别与压测") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    val modes = listOf(
                        Triple(AsrEngineMode.OPENAI_COMPATIBLE_API, "语音识别 API（真机可用）", true),
                        Triple(AsrEngineMode.PHASE1_FAKE_TEXT, "阶段 1 假文本（无障碍自检）", true),
                        Triple(AsrEngineMode.COHERE_NANO_ARM64_CPU, "Cohere Nano（本地离线）", nanoInstalled),
                    )
                    modes.forEach { (m, label, enabled) ->
                        if (currentMode == m) {
                            Button(
                                onClick = { onSelectMode(m) },
                                enabled = enabled,
                                modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 44.dp),
                            ) { Text(label) }
                        } else {
                            OutlinedButton(
                                onClick = { onSelectMode(m) },
                                enabled = enabled,
                                modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 44.dp),
                            ) { Text(label) }
                        }
                    }
                }

                OutlinedButton(
                    onClick = onRunBenchmark,
                    enabled = !benchmarkRunning,
                    modifier = Modifier.fillMaxWidth().defaultMinSize(minHeight = 48.dp),
                ) {
                    Text(if (benchmarkRunning) "压测中…" else "运行天玑 9500 连续 10 次压测")
                }

                if (benchmarkReport != null) {
                    Text("冷启动 ${benchmarkReport.coldStartMs} ms")
                    Text("P50 ${benchmarkReport.p50ReleaseToReadyMs} ms · P95 ${benchmarkReport.p95ReleaseToReadyMs} ms")
                    Text("峰值内存 ${benchmarkReport.peakRssMb} MB")
                    Text("10 次降速比 ${benchmarkReport.thermalDriftRatio}x")
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text("完成") }
        },
    )
}

@Composable
private fun SettingsScreen(
    micPermissionGranted: Boolean,
    accessibilityReady: Boolean,
    hasDeepSeekKey: Boolean,
    hasAsrKey: Boolean,
    isPaired: Boolean,
    syncActivity: SyncActivityState,
    offlineMode: Boolean,
    asrEngineMode: AsrEngineMode,
    onToggleOffline: (Boolean) -> Unit,
    onRequestMicPermission: () -> Unit,
    onOpenAccessibilitySettings: () -> Unit,
    onOpenAsrDialog: () -> Unit,
    onOpenDeepSeekKeyDialog: () -> Unit,
    onOpenPairingDialog: () -> Unit,
    onOpenModelDialog: () -> Unit,
) {
    val pairLabel = when (syncActivity) {
        is SyncActivityState.PairingWaitingConfirm -> "等待确认"
        is SyncActivityState.Syncing -> "同步中"
        else -> if (isPaired) "已配对" else "配对"
    }
    val engineShort = when (asrEngineMode) {
        AsrEngineMode.OPENAI_COMPATIBLE_API -> "语音识别 API"
        AsrEngineMode.COHERE_NANO_ARM64_CPU -> "Cohere Nano"
        AsrEngineMode.PHASE1_FAKE_TEXT -> "阶段 1 假文本"
    }

    LazyColumn(modifier = Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            Spacer(Modifier.height(12.dp))
            Text("设置", style = MaterialTheme.typography.titleLarge)
            Spacer(Modifier.height(4.dp))
        }
        item {
            SettingActionRow(
                title = "无障碍输入通道",
                actionLabel = if (accessibilityReady) "已开启" else "前往开启",
                onClick = onOpenAccessibilitySettings,
            )
        }
        item {
            SettingActionRow(
                title = "麦克风权限",
                actionLabel = if (micPermissionGranted) "已授权" else "授权",
                onClick = onRequestMicPermission,
            )
        }
        item {
            SettingSwitchRow("离线模式", offlineMode, onToggleOffline)
        }
        item {
            SettingActionRow(
                title = "语音识别接口",
                actionLabel = if (hasAsrKey) "已配置" else "配置",
                onClick = onOpenAsrDialog,
            )
        }
        item {
            SettingActionRow(
                title = "DeepSeek 凭据",
                actionLabel = if (hasDeepSeekKey) "已配置" else "配置",
                onClick = onOpenDeepSeekKeyDialog,
            )
        }
        item {
            SettingActionRow(
                title = "设备同步配对",
                actionLabel = pairLabel,
                onClick = onOpenPairingDialog,
            )
        }
        item {
            SettingActionRow(
                title = "识别引擎与压测",
                actionLabel = engineShort,
                onClick = onOpenModelDialog,
            )
            Spacer(Modifier.height(12.dp))
        }
    }
}

@Composable
private fun SettingSwitchRow(title: String, checked: Boolean, onCheckedChange: (Boolean) -> Unit) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surface,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = 56.dp)
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Switch(checked = checked, onCheckedChange = onCheckedChange)
        }
    }
}

@Composable
private fun SettingActionRow(title: String, actionLabel: String, onClick: () -> Unit) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surface,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = 56.dp)
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            OutlinedButton(
                onClick = onClick,
                modifier = Modifier.defaultMinSize(minHeight = 44.dp),
            ) {
                Text(actionLabel)
            }
        }
    }
}

@Composable
private fun SettingStatusRow(title: String, status: String) {
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surface,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .defaultMinSize(minHeight = 56.dp)
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(
                text = status,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}
