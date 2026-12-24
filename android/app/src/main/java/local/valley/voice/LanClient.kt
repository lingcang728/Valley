package local.valley.voice

import android.content.Context
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.util.Base64
import org.json.JSONObject
import java.io.DataInputStream
import java.io.DataOutputStream
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager

/** 配对和日常直连共用一条固定证书的 TLS 通道。只在当前 Wi-Fi 的本地子网上连接。 */
object LanClient {
    private const val MAX = 24 * 1024 * 1024
    private const val PORT = 38471

    private fun address(host: String): InetAddress {
        require(host.matches(Regex("""[0-9]{1,3}(\.[0-9]{1,3}){3}""")))
        return InetAddress.getByName(host).also { require(it is Inet4Address && it.isSiteLocalAddress) }
    }

    fun validate(raw: String): JSONObject {
        require(raw.length <= 1024)
        val qr = JSONObject(raw)
        require(qr.getInt("valley") == 1 && qr.getString("ticket").matches(Regex("[a-f0-9]{32}")))
        require(Base64.decode(qr.getString("pin"), Base64.DEFAULT).size == 32)
        val hosts = qr.getJSONArray("hosts")
        require(hosts.length() in 1..5)
        repeat(hosts.length()) { address(hosts.getString(it)) }
        return qr
    }

    private fun pinnedTls(pin: String): SSLContext {
        val expected = Base64.decode(pin, Base64.DEFAULT)
        val trust = object : X509TrustManager {
            override fun getAcceptedIssuers() = emptyArray<X509Certificate>()
            override fun checkClientTrusted(chain: Array<X509Certificate>, auth: String) {
                throw CertificateException()
            }
            override fun checkServerTrusted(chain: Array<X509Certificate>, auth: String) {
                val leaf = chain.firstOrNull() ?: throw CertificateException()
                leaf.checkValidity()
                if (!MessageDigest.isEqual(expected, MessageDigest.getInstance("SHA-256").digest(leaf.encoded))) {
                    throw CertificateException("电脑身份不匹配")
                }
            }
        }
        return SSLContext.getInstance("TLSv1.3").apply { init(null, arrayOf(trust), null) }
    }

    fun sync(ctx: Context, store: Store, qr: JSONObject? = null): JSONObject {
        val target = qr ?: JSONObject(store.lanPeer)
        val cm = ctx.getSystemService(ConnectivityManager::class.java)
        val wifi = cm.allNetworks.firstOrNull {
            val caps = cm.getNetworkCapabilities(it)
            caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true &&
                caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
        } ?: error("请连接电脑所在的 Wi-Fi")
        val routes = cm.getLinkProperties(wifi)?.routes.orEmpty()
        val hosts = target.getJSONArray("hosts")
        val tls = pinnedTls(target.getString("pin"))
        val addresses = (0 until hosts.length()).map { address(hosts.getString(it)) }
            .filter { host -> routes.any { !it.hasGateway() && !it.isDefaultRoute && it.matches(host) } }
        check(addresses.isNotEmpty()) { "请连接电脑所在的 Wi-Fi" }
        for (host in addresses) {
            val raw = wifi.socketFactory.createSocket()
            raw.use {
                if (runCatching { raw.connect(InetSocketAddress(host, PORT), 650) }.isFailure) return@use
                raw.soTimeout = 6500
                raw.tcpNoDelay = true
                val socket = tls.socketFactory.createSocket(raw, host.hostAddress, PORT, true) as SSLSocket
                socket.use {
                    socket.enabledProtocols = arrayOf("TLSv1.3")
                    socket.startHandshake()
                    val input = DataInputStream(socket.inputStream.buffered())
                    val output = DataOutputStream(socket.outputStream.buffered())
                    fun read(): String {
                        val length = input.readInt()
                        require(length in 1..MAX)
                        return ByteArray(length).also { input.readFully(it) }.decodeToString()
                    }
                    fun send(data: String) {
                        val bytes = data.encodeToByteArray()
                        require(bytes.size in 1..MAX)
                        output.writeInt(bytes.size)
                        output.write(bytes)
                        output.flush()
                    }
                    val key = if (qr != null) "ticket" else "peer"
                    send(JSONObject().put(key, target.getString(key)).toString())
                    val welcome = JSONObject(read())
                    check(welcome.getBoolean("ok"))
                    if (qr != null) {
                        val peer = welcome.getString("peer")
                        require(peer.matches(Regex("[a-f0-9]{64}")))
                        target.remove("ticket")
                        store.lanPeer = target.put("peer", peer).toString()
                    }
                    val response = Core.lanOffer(read())
                    check(!response.startsWith("{\"error\""))
                    send(response)
                    val report = JSONObject(Core.lanFinish(read()))
                    check(!report.has("error"))
                    send("true")
                    store.lanLast = System.currentTimeMillis()
                    if (report.optBoolean("history_changed")) store.bumpHistory()
                    if (report.optBoolean("words_changed")) store.bumpWords()
                    store.bumpSync()
                    return report
                }
            }
        }
        error("未找到电脑，请确认两端连接同一 Wi-Fi，并打开电脑版山谷")
    }
}
