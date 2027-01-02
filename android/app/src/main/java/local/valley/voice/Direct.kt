package local.valley.voice

import android.content.Context
import org.json.JSONObject
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.net.InetSocketAddress
import javax.net.ssl.SSLSocket
import kotlin.concurrent.thread

/** 和配对的电脑直连一趟（固定证书，只走家里 Wi-Fi），一条消息是 4 字节长度加一段 JSON。剪贴板、纪要、文件和照片共用。 */
class Direct private constructor(val input: DataInputStream, val output: DataOutputStream, private val sock: SSLSocket) {
    /** 等对方说话最多等多久。 */
    fun wait(ms: Int) {
        sock.soTimeout = ms
    }

    /** 关连接也要发数据，不能占着主线程。 */
    fun close() {
        thread(name = "valley-close") { runCatching { sock.close() } }
    }

    fun send(o: JSONObject) {
        val b = o.toString().encodeToByteArray()
        output.writeInt(b.size)
        output.write(b)
    }

    fun flush() = output.flush()

    fun read(): JSONObject {
        val n = input.readInt()
        if (n !in 1..MAX) throw IOException("长度不对")
        return JSONObject(ByteArray(n).also(input::readFully).decodeToString())
    }

    companion object {
        private const val MAX = 24 * 1024 * 1024

        /** 没配对、不在家、电脑没开都直接返回，不算出错。 */
        fun open(ctx: Context, op: String, talk: (Direct) -> Unit) {
            val t = LanAsr.pairing(ctx) ?: return
            val (wifi, hosts) = LanAsr.resolve(ctx, t) ?: return
            for (host in hosts.distinct()) {
                wifi.socketFactory.createSocket().use { raw ->
                    if (runCatching { raw.connect(InetSocketAddress(host, LanClient.PORT), 400) }.isFailure) return@use
                    raw.soTimeout = 10_000
                    raw.tcpNoDelay = true
                    val ssl = LanClient.pinnedTls(t.pin).socketFactory.createSocket(raw, host.hostAddress, LanClient.PORT, true) as SSLSocket
                    ssl.enabledProtocols = arrayOf("TLSv1.3")
                    ssl.use {
                        val io = Direct(DataInputStream(it.inputStream.buffered()), DataOutputStream(it.outputStream.buffered()), it)
                        io.send(JSONObject().put("peer", t.peer).put("op", op))
                        io.flush()
                        if (io.read().optBoolean("ok")) talk(io)
                        return
                    }
                }
            }
        }
    }
}
