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
import androidx.compose.material.icons.outlined.Book
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Mic
import androidx.compose.material.icons.outlined.Settings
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
import kotlinx.coroutines.launch
import local.valley.voice.asr.AsrEngineMode
import local.valley.voice.asr.DimensityBenchmarkReport
import local.valley.voice.asr.DimensityBenchmarkRunner
import local.valley.voice.asr.FakeTextAsrEngine
import local.valley.voice.asr.ModelArtifactDownloader
import local.valley.voice.asr.ModelRegistry
import local.valley.voice.asr.NativeNanoAsrEngine
import local.valley.voice.sync.AllowlistedHistoryPayload
import local.valley.voice.sync.AndroidKeystoreVault
import local.valley.voice.sync.DictationMode
import local.valley.voice.sync.SyncActivityState
import local.valley.voice.sync.SyncCoordinator
import local.valley.voice.sync.ValleyMobileRepository
import local.valley.voice.text.EffectiveAliasEntry
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

private enum class MobileTab(val label: String) {
    DICTATION("听写"),
    DICTIONARY("词典"),
    SETTINGS("设置"),
}

@Composable
fun ValleyMobileApp(
    micPermissionGranted: Boolean = false,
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

    val scope = rememberCoroutineScope()
    var activeTab by remember { mutableStateOf(MobileTab.DICTATION) }
    var hasDeepSeekKey by remember(vault) { mutableStateOf(vault.hasDeepSeekApiKey()) }
    var showKeyDialog by remember { mutableStateOf(false) }
    var showPairingDialog by remember { mutableStateOf(false) }
    var showModelDialog by remember { mutableStateOf(false) }
    var benchmarkRunning by remember { mutableStateOf(false) }
    var benchmarkReport by remember { mutableStateOf<DimensityBenchmarkReport?>(null) }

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
                    onManualCopy = { text -> clipboard.setText(AnnotatedString(text)) },
                    onDeleteRecord = { recordUuid ->
                        ValleyMobileRepository.deleteHistory(recordUuid)
                        SyncCoordinator.triggerAutoSync("history_deleted")
                    },
                )
                MobileTab.DICTIONARY -> DictionaryScreen(
                    version = dictionary.version,
                    entries = dictionary.entries,
                )
                MobileTab.SETTINGS -> SettingsScreen(
                    micPermissionGranted = micPermissionGranted,
                    hasDeepSeekKey = hasDeepSeekKey,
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
private fun DictationScreen(
    mode: DictationMode,
    onModeChange: (DictationMode) -> Unit,
    history: List<AllowlistedHistoryPayload>,
    onManualCopy: (String) -> Unit,
    onDeleteRecord: (String) -> Unit,
) {
    val timeFormatter = remember { SimpleDateFormat("HH:mm", Locale.getDefault()) }

    Column(modifier = Modifier.fillMaxSize()) {
        Spacer(Modifier.height(12.dp))
        Text("听写", style = MaterialTheme.typography.titleLarge)
        Spacer(Modifier.height(12.dp))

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
private fun DictionaryScreen(version: Long, entries: List<EffectiveAliasEntry>) {
    Column(modifier = Modifier.fillMaxSize()) {
        Spacer(Modifier.height(12.dp))
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("词典", style = MaterialTheme.typography.titleLarge)
            Text(
                text = "v$version · ${entries.size} 条",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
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
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (currentMode == AsrEngineMode.PHASE1_FAKE_TEXT) {
                        Button(
                            onClick = { onSelectMode(AsrEngineMode.PHASE1_FAKE_TEXT) },
                            modifier = Modifier.weight(1f).defaultMinSize(minHeight = 44.dp),
                        ) { Text("阶段 1 假文本") }
                        OutlinedButton(
                            onClick = { onSelectMode(AsrEngineMode.COHERE_NANO_ARM64_CPU) },
                            enabled = nanoInstalled,
                            modifier = Modifier.weight(1f).defaultMinSize(minHeight = 44.dp),
                        ) { Text("Cohere Nano") }
                    } else {
                        OutlinedButton(
                            onClick = { onSelectMode(AsrEngineMode.PHASE1_FAKE_TEXT) },
                            modifier = Modifier.weight(1f).defaultMinSize(minHeight = 44.dp),
                        ) { Text("阶段 1 假文本") }
                        Button(
                            onClick = { onSelectMode(AsrEngineMode.COHERE_NANO_ARM64_CPU) },
                            enabled = nanoInstalled,
                            modifier = Modifier.weight(1f).defaultMinSize(minHeight = 44.dp),
                        ) { Text("Cohere Nano") }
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
    hasDeepSeekKey: Boolean,
    isPaired: Boolean,
    syncActivity: SyncActivityState,
    offlineMode: Boolean,
    asrEngineMode: AsrEngineMode,
    onToggleOffline: (Boolean) -> Unit,
    onRequestMicPermission: () -> Unit,
    onOpenAccessibilitySettings: () -> Unit,
    onOpenDeepSeekKeyDialog: () -> Unit,
    onOpenPairingDialog: () -> Unit,
    onOpenModelDialog: () -> Unit,
) {
    val pairLabel = when (syncActivity) {
        is SyncActivityState.PairingWaitingConfirm -> "等待确认"
        is SyncActivityState.Syncing -> "同步中"
        else -> if (isPaired) "已配对" else "配对"
    }

    Column(modifier = Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Spacer(Modifier.height(12.dp))
        Text("设置", style = MaterialTheme.typography.titleLarge)
        Spacer(Modifier.height(4.dp))
        SettingActionRow(
            title = "无障碍输入通道",
            actionLabel = "前往开启",
            onClick = onOpenAccessibilitySettings,
        )
        SettingActionRow(
            title = "麦克风权限",
            actionLabel = if (micPermissionGranted) "已授权" else "授权",
            onClick = onRequestMicPermission,
        )
        SettingSwitchRow("离线模式", offlineMode, onToggleOffline)
        SettingActionRow(
            title = "DeepSeek 凭据",
            actionLabel = if (hasDeepSeekKey) "已配置" else "配置",
            onClick = onOpenDeepSeekKeyDialog,
        )
        SettingActionRow(
            title = "设备同步配对",
            actionLabel = pairLabel,
            onClick = onOpenPairingDialog,
        )
        SettingActionRow(
            title = "离线模型",
            actionLabel = if (asrEngineMode == AsrEngineMode.COHERE_NANO_ARM64_CPU) "Cohere Nano" else "阶段 1 假文本",
            onClick = onOpenModelDialog,
        )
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
