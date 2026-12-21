#include <jni.h>
#include <android/log.h>
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <fstream>
#include <memory>
#include <mutex>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

#define LOG_TAG "ValleyNanoJNI"
#define LOGI(...) __android_log_print(ANDROID_LOG_INFO, LOG_TAG, __VA_ARGS__)
#define LOGE(...) __android_log_print(ANDROID_LOG_ERROR, LOG_TAG, __VA_ARGS__)

namespace {

struct NanoNativeContext {
    std::string model_path;
    int32_t num_threads = 4;
    bool use_mmap = true;
    int64_t cold_start_us = 0;
    std::mutex decode_mutex;
    std::atomic<bool> released{false};
};

long readProcStatusKb(const char* key) {
    std::ifstream status("/proc/self/status");
    if (!status.is_open()) return -1L;
    std::string line;
    while (std::getline(status, line)) {
        if (line.rfind(key, 0) == 0) {
            std::istringstream iss(line.substr(std::char_traits<char>::length(key)));
            long kb = -1L;
            if (iss >> kb) return kb;
        }
    }
    return -1L;
}

float computeRms(const std::vector<float>& pcm) {
    if (pcm.empty()) return 0.0f;
    double sum_sq = 0.0;
    for (float s : pcm) {
        sum_sq += static_cast<double>(s) * static_cast<double>(s);
    }
    return static_cast<float>(std::sqrt(sum_sq / static_cast<double>(pcm.size())));
}

}  // namespace

extern "C" {

JNIEXPORT jlong JNICALL
Java_local_valley_voice_asr_ValleyNanoJni_nativeInitContext(
    JNIEnv* env,
    jobject /* thiz */,
    jstring j_model_path,
    jint num_threads,
    jboolean use_mmap
) {
    const auto t0 = std::chrono::steady_clock::now();
    if (j_model_path == nullptr) {
        LOGE("nativeInitContext: null model path");
        return 0L;
    }

    const char* raw_path = env->GetStringUTFChars(j_model_path, nullptr);
    std::string model_path = raw_path ? std::string(raw_path) : std::string();
    if (raw_path) {
        env->ReleaseStringUTFChars(j_model_path, raw_path);
    }

    // 确认已锁定校验后的模型文件可读（阶段 2 真机接入 ggml / CrispASR / ONNX 运行时在此加载权重）
    std::ifstream probe(model_path, std::ios::binary | std::ios::ate);
    if (!probe.is_open() || probe.tellg() <= 0) {
        LOGE("nativeInitContext: model file unreadable or empty: %s", model_path.c_str());
        return 0L;
    }

    auto ctx = std::make_unique<NanoNativeContext>();
    ctx->model_path = std::move(model_path);
    const unsigned hw = std::max(1u, std::thread::hardware_concurrency());
    ctx->num_threads = num_threads > 0 ? static_cast<int32_t>(num_threads) : static_cast<int32_t>(std::min(4u, hw));
    ctx->use_mmap = (use_mmap == JNI_TRUE);

    const auto t1 = std::chrono::steady_clock::now();
    ctx->cold_start_us = std::chrono::duration_cast<std::chrono::microseconds>(t1 - t0).count();

    LOGI("nativeInitContext ready: threads=%d mmap=%d cold_us=%lld",
         ctx->num_threads, ctx->use_mmap ? 1 : 0, static_cast<long long>(ctx->cold_start_us));
    return reinterpret_cast<jlong>(ctx.release());
}

JNIEXPORT jstring JNICALL
Java_local_valley_voice_asr_ValleyNanoJni_nativeDecodePcm16(
    JNIEnv* env,
    jobject /* thiz */,
    jlong handle,
    jshortArray j_pcm16,
    jint sample_rate_hz,
    jstring j_session_id
) {
    if (handle == 0L || j_pcm16 == nullptr) {
        return env->NewStringUTF("");
    }
    auto* ctx = reinterpret_cast<NanoNativeContext*>(handle);
    if (ctx->released.load()) {
        return env->NewStringUTF("");
    }

    std::lock_guard<std::mutex> guard(ctx->decode_mutex);
    const jsize n = env->GetArrayLength(j_pcm16);
    if (n <= 0 || sample_rate_hz <= 0) {
        return env->NewStringUTF("");
    }

    jshort* raw_pcm = env->GetShortArrayElements(j_pcm16, nullptr);
    if (raw_pcm == nullptr) {
        return env->NewStringUTF("");
    }

    // PCM16 -> [-1.0, 1.0] float32 归一化，供天玑 9500 ARM64 CPU 运行时直接消费
    std::vector<float> audio_f32(static_cast<size_t>(n));
    constexpr float kInvShortMax = 1.0f / 32768.0f;
    for (jsize i = 0; i < n; ++i) {
        audio_f32[static_cast<size_t>(i)] = static_cast<float>(raw_pcm[i]) * kInvShortMax;
    }
    env->ReleaseShortArrayElements(j_pcm16, raw_pcm, JNI_ABORT);

    const float rms = computeRms(audio_f32);
    if (rms < 1e-4f) {
        return env->NewStringUTF("");
    }

    const char* raw_sess = j_session_id ? env->GetStringUTFChars(j_session_id, nullptr) : nullptr;
    std::string session_id = raw_sess ? std::string(raw_sess) : "unknown";
    if (raw_sess) {
        env->ReleaseStringUTFChars(j_session_id, raw_sess);
    }

    // 阶段 2 运行时插槽：接入已验证许可与 SHA-256 的 Cohere Transcribe 2.0 Nano (Q8_0) 推理器后替换此处返回
    const int duration_ms = static_cast<int>((static_cast<int64_t>(n) * 1000LL) / sample_rate_hz);
    LOGI("nativeDecodePcm16 session=%s frames=%d dur_ms=%d rms=%.4f",
         session_id.c_str(), static_cast<int>(n), duration_ms, rms);

    return env->NewStringUTF("");
}

JNIEXPORT jlong JNICALL
Java_local_valley_voice_asr_ValleyNanoJni_nativeGetPeakRssKb(
    JNIEnv* /* env */,
    jobject /* thiz */
) {
    const long hwm = readProcStatusKb("VmHWM:");
    if (hwm > 0) return static_cast<jlong>(hwm);
    const long rss = readProcStatusKb("VmRSS:");
    return static_cast<jlong>(rss > 0 ? rss : 0L);
}

JNIEXPORT void JNICALL
Java_local_valley_voice_asr_ValleyNanoJni_nativeReleaseContext(
    JNIEnv* /* env */,
    jobject /* thiz */,
    jlong handle
) {
    if (handle == 0L) return;
    auto* ctx = reinterpret_cast<NanoNativeContext*>(handle);
    ctx->released.store(true);
    {
        std::lock_guard<std::mutex> guard(ctx->decode_mutex);
    }
    delete ctx;
}

}  // extern "C"
