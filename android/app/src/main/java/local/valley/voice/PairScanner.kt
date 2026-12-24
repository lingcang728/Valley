@file:Suppress("DEPRECATION")
package local.valley.voice

import android.Manifest
import android.app.Activity
import android.app.Dialog
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.ImageDecoder
import android.graphics.SurfaceTexture
import android.hardware.Camera
import android.net.Uri
import android.view.Gravity
import android.view.TextureView
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import com.google.zxing.BinaryBitmap
import com.google.zxing.LuminanceSource
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import org.json.JSONObject
import java.util.concurrent.ExecutorService
import java.util.concurrent.atomic.AtomicBoolean

/** 相机和相册都在本机解码，只在用户确认后连接二维码中的电脑。 */
class PairScanner(private val activity: Activity, private val io: ExecutorService, private val ready: (JSONObject) -> Unit) {
    private var preview: Dialog? = null
    private var camera: Camera? = null
    private val busy = AtomicBoolean(false)

    fun show() {
        BottomSheet(activity, "配对电脑") { sheet, body ->
            body.addView(UiKit.label(activity, "在电脑山谷的「设置 → 系统与关于」中显示配对码，两台设备连接同一 Wi-Fi。", UiKit.FS_BODY, R.color.ink))
            body.addView(UiKit.pill(activity, "扫码配对", primary = true) {
                sheet.dismiss()
                if (activity.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
                    openCamera()
                } else activity.requestPermissions(arrayOf(Manifest.permission.CAMERA), CAMERA)
            }, UiKit.wide(activity, top = 18))
            body.addView(UiKit.pill(activity, "从图片识别") {
                sheet.dismiss()
                activity.startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    type = "image/*"
                    addCategory(Intent.CATEGORY_OPENABLE)
                }, PICK)
            }, UiKit.wide(activity, top = 10))
        }.show()
    }

    private fun decode(source: LuminanceSource): JSONObject {
        val result = QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source)))
        return LanClient.validate(result.text)
    }

    fun readImage(uri: Uri) {
        io.execute {
            val qr = runCatching {
                val src = ImageDecoder.createSource(activity.contentResolver, uri)
                val bitmap = ImageDecoder.decodeBitmap(src) { decoder, info, _ ->
                    decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                    val max = maxOf(info.size.width, info.size.height)
                    if (max > 1600) decoder.setTargetSampleSize((max + 1599) / 1600)
                }
                val pixels = IntArray(bitmap.width * bitmap.height)
                bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
                decode(RGBLuminanceSource(bitmap.width, bitmap.height, pixels))
            }.getOrNull()
            activity.runOnUiThread {
                if (!activity.isDestroyed) {
                    if (qr != null) ready(qr)
                    else BottomSheet.showHelp(activity, "没有识别到配对码", "请使用电脑山谷刚生成的完整二维码。")
                }
            }
        }
    }

    fun stop() {
        preview?.dismiss()
        preview = null
        release()
    }

    private fun release() {
        val old = camera ?: return
        camera = null
        runCatching { old.setPreviewCallback(null); old.stopPreview() }
        old.release()
    }

    fun openCamera() {
        val dialog = Dialog(activity)
        preview = dialog
        val texture = TextureView(activity)
        val layout = UiKit.column(activity).apply {
            setBackgroundColor(activity.getColor(R.color.canvas))
            addView(UiKit.label(activity, "对准电脑上的山谷配对码", UiKit.FS_BODY, R.color.ink, true).apply {
                gravity = Gravity.CENTER
            }, LinearLayout.LayoutParams(MATCH_PARENT, activity.px(58)))
            addView(texture, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            addView(UiKit.pill(activity, "取消") { stop() }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
        texture.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            override fun onSurfaceTextureAvailable(surface: SurfaceTexture, w: Int, h: Int) {
                runCatching {
                    val cam = Camera.open()
                    camera = cam
                    val params = cam.parameters
                    val size = params.supportedPreviewSizes.minBy { kotlin.math.abs(it.width - 1280) }
                    params.setPreviewSize(size.width, size.height)
                    if (Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE in params.supportedFocusModes.orEmpty()) {
                        params.focusMode = Camera.Parameters.FOCUS_MODE_CONTINUOUS_PICTURE
                    }
                    cam.parameters = params
                    cam.setDisplayOrientation(90)
                    cam.setPreviewTexture(surface)
                    cam.setPreviewCallback { data, source ->
                        if (source !== camera || data == null || !busy.compareAndSet(false, true)) return@setPreviewCallback
                        val y = data.copyOf(size.width * size.height)
                        io.execute {
                            val code = runCatching {
                                decode(PlanarYUVLuminanceSource(y, size.width, size.height, 0, 0, size.width, size.height, false))
                            }.getOrNull()
                            activity.runOnUiThread {
                                busy.set(false)
                                if (code != null && camera === source && dialog.isShowing) {
                                    stop()
                                    ready(code)
                                }
                            }
                        }
                    }
                    cam.startPreview()
                }.onFailure {
                    stop()
                    BottomSheet.showHelp(activity, "相机暂时不可用", "请检查相机权限，或选择从图片识别。")
                }
            }
            override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean { release(); return true }
            override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, w: Int, h: Int) = Unit
            override fun onSurfaceTextureUpdated(surface: SurfaceTexture) = Unit
        }
        dialog.setContentView(layout)
        dialog.setOnDismissListener { if (preview === dialog) { preview = null; release() } }
        dialog.show()
        dialog.window?.setLayout(activity.resources.displayMetrics.widthPixels * 9 / 10, activity.resources.displayMetrics.heightPixels * 3 / 4)
    }

    companion object {
        const val CAMERA = 701
        const val PICK = 702
    }
}
