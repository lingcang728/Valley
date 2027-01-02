package local.valley.voice

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address
import java.net.InetAddress
import kotlin.concurrent.thread

/**
 * 局域网借力电脑显卡识别：只在已配对 + 开关开启 + 连着物理 Wi-Fi 时启用。
 * 开始录音时 180ms 探活决定是否走电脑；任何一段失败都返回错误，由识别线程原地回退手机本地模型。
 */
object LanAsr {
    @Volatile private var appCtx: Context? = null

    data class Target(val pin: String, val peer: String, val hosts: List<String>)

    fun attach(ctx: Context) {
        appCtx = ctx.applicationContext
    }

    private fun target(ctx: Context): Target? {
        return if (Store(ctx).lanAsr) pairing(ctx) else null
    }

    /** 配对的那台电脑：证书指纹、凭据、记住的地址。 */
    fun pairing(ctx: Context): Target? {
        val store = Store(ctx)
        if (!store.paired) return null
        val obj = runCatching { JSONObject(store.lanPeer) }.getOrNull() ?: return null
        val pin = obj.optString("pin")
        val peer = obj.optString("peer")
        if (pin.isBlank() || peer.isBlank()) return null
        val arr = obj.optJSONArray("hosts") ?: JSONArray()
        val hosts = List(arr.length()) { arr.optString(it) }.filter { it.isNotBlank() }
        return Target(pin, peer, hosts)
    }

    fun resolve(ctx: Context, t: Target): Pair<Network, List<InetAddress>>? {
        val wifi = LanClient.findWifiNetwork(ctx) ?: return null
        val cm = ctx.getSystemService(ConnectivityManager::class.java)
        val routes = runCatching { cm?.getLinkProperties(wifi)?.routes }.getOrNull().orEmpty()
        val addrs = t.hosts
            .mapNotNull { runCatching { InetAddress.getByName(it) }.getOrNull() }
            .filter { it is Inet4Address && it.isSiteLocalAddress }
            .filter { host -> routes.isEmpty() || routes.any { !it.hasGateway() && !it.isDefaultRoute && it.matches(host) } }
        return wifi to addrs
    }

    /** 180ms 超时探活首选电脑 IP；不通时后台顺带触发一次 250ms 匿名发现更新缓存，不阻塞录音。 */
    fun probe(ctx: Context): Boolean {
        val t = target(ctx) ?: return false
        val (wifi, hosts) = resolve(ctx, t) ?: return false
        val first = hosts.firstOrNull() ?: return false
        if (LanClient.probeOverSocket(wifi.socketFactory, first, LanClient.PORT, t.pin, t.peer)) return true
        thread(name = "valley-lan-rediscover", isDaemon = true) {
            runCatching {
                val cm = ctx.getSystemService(ConnectivityManager::class.java)
                val lp = cm?.getLinkProperties(wifi)
                val found = LanDiscovery.discoverOnWifi(ctx, wifi, lp, t.pin, 250L)
                val ip = found.firstOrNull()?.hostAddress ?: return@runCatching
                val store = Store(ctx)
                val obj = runCatching { JSONObject(store.lanPeer) }.getOrNull() ?: return@runCatching
                obj.put("hosts", JSONArray(LanClient.mergePreferredHost(t.hosts, ip)))
                store.lanPeer = obj.toString()
            }
        }
        return false
    }

    /** 由 Rust 识别线程经 JNI 调用：同步发一段 i16 PCM 到电脑并返回 JSON 结果。 */
    @JvmStatic
    fun recognize(samples: ShortArray, live: Boolean): String {
        val began = System.nanoTime()
        val ctx = appCtx ?: return fail("未初始化")
        val t = target(ctx) ?: return fail("未启用电脑识别")
        val (wifi, hosts) = resolve(ctx, t) ?: return fail("不在 Wi-Fi 局域网")
        val resolved = (System.nanoTime() - began) / 1_000_000
        for ((index, host) in hosts.distinct().withIndex()) {
            val r = LanClient.asrOverSocket(wifi.socketFactory, host, LanClient.PORT, t.pin, t.peer, samples, live)
            android.util.Log.i("Valley", "LAN_ASR attempt=" + (index + 1) + " resolve=$resolved total=" +
                (System.nanoTime()-began)/1_000_000 + " ok=" + r.ok)
            if (r.ok) {
                return JSONObject()
                    .put("ok", true)
                    .put("text", r.text)
                    .put("ms", r.ms)
                    .put("gain_db", r.gainDb.toDouble())
                    .put("empty", r.empty)
                    .toString()
            }
            if (r.reason == "pin" || r.reason == "unpaired") return fail("电脑身份或配对已变化")
        }
        return fail("电脑不可达")
    }

    private fun fail(why: String) = JSONObject().put("ok", false).put("reason", why).toString()
}