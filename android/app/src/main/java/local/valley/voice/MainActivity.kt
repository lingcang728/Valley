package local.valley.voice

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import local.valley.voice.sync.SyncCoordinator
import local.valley.voice.ui.ValleyMobileApp
import local.valley.voice.ui.theme.ValleyTheme

class MainActivity : ComponentActivity() {

    private var micPermissionGranted by mutableStateOf(false)
    private var accessibilityEnabledInSettings by mutableStateOf(false)

    private val requestPermissionsLauncher =
        registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
            refreshPermissions()
        }

    private val qrScanLauncher =
        registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            val raw = result.data?.getStringExtra("SCAN_RESULT")
                ?: result.data?.dataString
                ?: return@registerForActivityResult
            handleScannedPairingPayload(raw)
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        refreshPermissions()

        setContent {
            ValleyTheme {
                ValleyMobileApp(
                    micPermissionGranted = micPermissionGranted,
                    accessibilityEnabledInSettings = accessibilityEnabledInSettings,
                    onRequestMicPermission = {
                        val perms = buildList {
                            add(Manifest.permission.RECORD_AUDIO)
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                add(Manifest.permission.POST_NOTIFICATIONS)
                            }
                        }.toTypedArray()
                        requestPermissionsLauncher.launch(perms)
                    },
                    onOpenAccessibilitySettings = {
                        startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
                    },
                    onLaunchQrScanner = { workerUrl ->
                        if (workerUrl.isNotBlank()) {
                            SyncCoordinator.setWorkerBaseUrl(workerUrl)
                        }
                        val scanIntent = Intent("com.google.zxing.client.android.SCAN").apply {
                            putExtra("SCAN_MODE", "QR_CODE_MODE")
                        }
                        if (scanIntent.resolveActivity(packageManager) != null) {
                            qrScanLauncher.launch(scanIntent)
                        }
                    },
                    onSubmitManualPairingCode = { workerUrl, code ->
                        SyncCoordinator.pairWithCodeOrQr(
                            tokenOrCode = code,
                            workerBaseUrl = workerUrl,
                            deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim(),
                        )
                    },
                )
            }
        }
    }

    override fun onResume() {
        super.onResume()
        refreshPermissions()
        SyncCoordinator.refreshPairedState()
        SyncCoordinator.triggerAutoSync("app_foreground")
    }

    private fun handleScannedPairingPayload(raw: String) {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return
        val uri = runCatching { Uri.parse(trimmed) }.getOrNull()
        val token = uri?.getQueryParameter("token") ?: trimmed
        val server = uri?.getQueryParameter("server").orEmpty()
        SyncCoordinator.pairWithCodeOrQr(
            tokenOrCode = token,
            workerBaseUrl = server,
            deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim(),
        )
    }

    private fun refreshPermissions() {
        micPermissionGranted = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.RECORD_AUDIO,
        ) == PackageManager.PERMISSION_GRANTED
        val enabled = Settings.Secure.getString(
            contentResolver,
            Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
        ).orEmpty()
        accessibilityEnabledInSettings = enabled.contains(packageName) && enabled.contains("ValleyAccessibilityService")
    }
}
