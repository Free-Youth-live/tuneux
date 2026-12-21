#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <string>
#include <vector>
#include <unistd.h>

// hilog 约定：LOG_DOMAIN / LOG_TAG 需在包含 <hilog/log.h> 之前定义（头文件以 #ifndef 兜底）。
// domain 取 0x0001，与 ArkTS 侧 hilog 的 domain 0x0000 区开，便于按域过滤。
#define LOG_DOMAIN 0x0001
#define LOG_TAG "tuneux_audio"

#include "node_api.h"
#include "ohaudio/native_audiostreambuilder.h"
#include "ohaudio/native_audiorenderer.h"
#include "hilog/log.h"

namespace {

// 把 OH_AudioStream_State 数值转为名称，仅用于日志可读性。
const char* stateName(int32_t state)
{
    switch (state) {
        case AUDIOSTREAM_STATE_NEW: return "NEW";
        case AUDIOSTREAM_STATE_PREPARED: return "PREPARED";
        case AUDIOSTREAM_STATE_RUNNING: return "RUNNING";
        case AUDIOSTREAM_STATE_STOPPED: return "STOPPED";
        case AUDIOSTREAM_STATE_RELEASED: return "RELEASED";
        case AUDIOSTREAM_STATE_PAUSED: return "PAUSED";
        default: return "UNKNOWN";
    }
}

// 读取渲染器当前状态的数值；句柄无效或查询失败返回 -1。
int32_t rendererState(OH_AudioRenderer* renderer)
{
    if (renderer == nullptr) return -1;
    OH_AudioStream_State state = AUDIOSTREAM_STATE_INVALID;
    if (OH_AudioRenderer_GetCurrentState(renderer, &state) != AUDIOSTREAM_SUCCESS) return -1;
    return static_cast<int32_t>(state);
}

struct NativeConfig {
    int32_t sampleRate;
    int32_t channels;
    int32_t bufferFrames;
};

struct NativeSnapshot {
    double position;
    double duration;
    uint32_t sampleRate;
    uint16_t channels;
    uint8_t playing;
    uint8_t atEof;
    uint8_t bitstream;
};

// 与 Rust 侧 ffilayerx::ohos::NativeTags 逐字段对应（repr(C)）。
struct NativeTags {
    char* title;
    char* artist;
    char* album;
    int32_t track_number;
};

using WriteCallback = void (*)(void*, float*, size_t);
using DropCallback = void (*)(void*);

struct NativeStream {
    OH_AudioStreamBuilder* builder = nullptr;
    OH_AudioRenderer* renderer = nullptr;
    void* userdata = nullptr;
    WriteCallback write = nullptr;
    DropCallback drop = nullptr;
    int32_t channels = 0;
    std::vector<float> scratch;
};

OH_AudioData_Callback_Result onWriteData(
    OH_AudioRenderer*, void* userData, void* audioData, int32_t audioDataSize) {
    auto* stream = static_cast<NativeStream*>(userData);
    auto* output = static_cast<int16_t*>(audioData);
    if (stream == nullptr || stream->write == nullptr || stream->channels <= 0 || audioDataSize <= 0
        || stream->scratch.empty()) {
        return AUDIO_DATA_CALLBACK_RESULT_INVALID;
    }
    const size_t channels = static_cast<size_t>(stream->channels);
    const size_t frames = static_cast<size_t>(audioDataSize) / (channels * sizeof(int16_t));
    const size_t totalSamples = frames * channels;
    // 实时回调严禁堆分配（不 resize）：单次回调若超过建流时预分配的 scratch，
    // 按帧对齐定长分块循环拉取并转换，兼顾零分配与超大回调不丢帧。
    const size_t maxChunk = (stream->scratch.size() / channels) * channels;
    if (maxChunk == 0) {
        return AUDIO_DATA_CALLBACK_RESULT_INVALID;
    }
    size_t offset = 0;
    while (offset < totalSamples) {
        const size_t chunk = std::min(totalSamples - offset, maxChunk);
        stream->write(stream->userdata, stream->scratch.data(), chunk);
        for (size_t i = 0; i < chunk; ++i) {
            const float sample = std::isfinite(stream->scratch[i])
                ? std::clamp(stream->scratch[i], -1.0f, 1.0f)
                : 0.0f;
            output[offset + i] = static_cast<int16_t>(std::lrintf(sample * 32767.0f));
        }
        offset += chunk;
    }
    return AUDIO_DATA_CALLBACK_RESULT_VALID;
}

void destroyStream(NativeStream* stream) {
    if (stream == nullptr) return;
    if (stream->renderer != nullptr) {
        OH_AudioRenderer_Stop(stream->renderer);
        OH_AudioRenderer_Release(stream->renderer);
    }
    if (stream->builder != nullptr) OH_AudioStreamBuilder_Destroy(stream->builder);
    if (stream->drop != nullptr) stream->drop(stream->userdata);
    delete stream;
}

} // namespace

extern "C" {

void* tuneux_ohos_native_create(NativeConfig requested, NativeConfig* actual) {
    if (actual == nullptr || requested.sampleRate <= 0 || requested.channels <= 0) return nullptr;
    auto* stream = new NativeStream();
    stream->channels = requested.channels;
    auto fail = [&stream]() -> void* {
        destroyStream(stream);
        return nullptr;
    };
    if (OH_AudioStreamBuilder_Create(&stream->builder, AUDIOSTREAM_TYPE_RENDERER) != AUDIOSTREAM_SUCCESS)
        return fail();
    const int32_t bufferFrames = requested.bufferFrames > 0 ? requested.bufferFrames : 1024;
    const OH_AudioStream_Result setup[] = {
        OH_AudioStreamBuilder_SetSamplingRate(stream->builder, requested.sampleRate),
        OH_AudioStreamBuilder_SetChannelCount(stream->builder, requested.channels),
        OH_AudioStreamBuilder_SetSampleFormat(stream->builder, AUDIOSTREAM_SAMPLE_S16LE),
        OH_AudioStreamBuilder_SetEncodingType(stream->builder, AUDIOSTREAM_ENCODING_TYPE_RAW),
        OH_AudioStreamBuilder_SetRendererInfo(stream->builder, AUDIOSTREAM_USAGE_MUSIC),
        OH_AudioStreamBuilder_SetLatencyMode(stream->builder, AUDIOSTREAM_LATENCY_MODE_NORMAL),
        OH_AudioStreamBuilder_SetFrameSizeInCallback(stream->builder, bufferFrames),
        OH_AudioStreamBuilder_SetRendererWriteDataCallback(stream->builder, onWriteData, stream),
    };
    for (const auto result : setup) {
        if (result != AUDIOSTREAM_SUCCESS) return fail();
    }
    if (OH_AudioStreamBuilder_GenerateRenderer(stream->builder, &stream->renderer) != AUDIOSTREAM_SUCCESS)
        return fail();

    OH_AudioStream_SampleFormat format = AUDIOSTREAM_SAMPLE_S16LE;
    if (OH_AudioRenderer_GetSamplingRate(stream->renderer, &actual->sampleRate) != AUDIOSTREAM_SUCCESS ||
        OH_AudioRenderer_GetChannelCount(stream->renderer, &actual->channels) != AUDIOSTREAM_SUCCESS ||
        OH_AudioRenderer_GetSampleFormat(stream->renderer, &format) != AUDIOSTREAM_SUCCESS ||
        format != AUDIOSTREAM_SAMPLE_S16LE) {
        return fail();
    }
    actual->bufferFrames = bufferFrames;
    stream->channels = actual->channels;
    // 建流期一次性预分配定长浮点缓冲（至少 4096 帧），实时回调只分块复用、绝不扩容。
    const int32_t scratchFrames = std::max<int32_t>(bufferFrames, 4096);
    stream->scratch.assign(static_cast<size_t>(scratchFrames) * stream->channels, 0.0f);
    return stream;
}

int32_t tuneux_ohos_native_set_callback(
    void* handle, void* userdata, WriteCallback write, DropCallback drop) {
    auto* stream = static_cast<NativeStream*>(handle);
    if (stream == nullptr || userdata == nullptr || write == nullptr || drop == nullptr) return -1;
    stream->userdata = userdata;
    stream->write = write;
    stream->drop = drop;
    return 0;
}

int32_t tuneux_ohos_native_start(void* handle) {
    auto* stream = static_cast<NativeStream*>(handle);
    if (stream == nullptr || stream->renderer == nullptr || stream->write == nullptr) return -1;
    const int32_t before = rendererState(stream->renderer);
    // 启动操作必须幂等：播放中切到同采样率曲目时引擎复用仍在 RUNNING 的流，
    // 再次调用 OH_AudioRenderer_Start 会返回状态码 2；已在运行直接视为成功。
    if (before == AUDIOSTREAM_STATE_RUNNING) {
        OH_LOG_Print(LOG_APP, LOG_INFO, LOG_DOMAIN, LOG_TAG, "Start: already RUNNING (idempotent)");
        return AUDIOSTREAM_SUCCESS;
    }
    const int32_t result = OH_AudioRenderer_Start(stream->renderer);
    // 诊断：记录调用前的流状态与结果码，用于定位暂停后恢复失败的原因。
    OH_LOG_Print(LOG_APP, result == AUDIOSTREAM_SUCCESS ? LOG_INFO : LOG_ERROR, LOG_DOMAIN, LOG_TAG,
        "Start: before=%{public}s(%{public}d) result=%{public}d after=%{public}s", stateName(before), before, result,
        stateName(rendererState(stream->renderer)));
    return result;
}

int32_t tuneux_ohos_native_pause(void* handle) {
    auto* stream = static_cast<NativeStream*>(handle);
    if (stream == nullptr || stream->renderer == nullptr) return -1;
    const int32_t before = rendererState(stream->renderer);
    // 与 Start 同口径的幂等：重复暂停一个已处于 PAUSED 的流不算错误。
    if (before == AUDIOSTREAM_STATE_PAUSED) {
        OH_LOG_Print(LOG_APP, LOG_INFO, LOG_DOMAIN, LOG_TAG, "Pause: already PAUSED (idempotent)");
        return AUDIOSTREAM_SUCCESS;
    }
    const int32_t result = OH_AudioRenderer_Pause(stream->renderer);
    OH_LOG_Print(LOG_APP, result == AUDIOSTREAM_SUCCESS ? LOG_INFO : LOG_ERROR, LOG_DOMAIN, LOG_TAG,
        "Pause: before=%{public}s(%{public}d) result=%{public}d after=%{public}s", stateName(before), before, result,
        stateName(rendererState(stream->renderer)));
    return result;
}

// 只读诊断：返回渲染器当前状态（OH_AudioStream_State 的数值）；取不到时返回 -1。
// 供适配层在控制调用失败时把真实状态写进错误文本，便于定位状态机问题。
int32_t tuneux_ohos_native_state(void* handle) {
    auto* stream = static_cast<NativeStream*>(handle);
    if (stream == nullptr || stream->renderer == nullptr) return -1;
    OH_AudioStream_State state = AUDIOSTREAM_STATE_INVALID;
    if (OH_AudioRenderer_GetCurrentState(stream->renderer, &state) != AUDIOSTREAM_SUCCESS) return -1;
    return static_cast<int32_t>(state);
}

void tuneux_ohos_native_destroy(void* handle) {
    destroyStream(static_cast<NativeStream*>(handle));
}

int32_t tuneux_ohos_enable_log(const char* path);
int32_t tuneux_ohos_play(const char* path);
int32_t tuneux_ohos_play_fd(int32_t fd, const char* hint);
uint32_t tuneux_ohos_ffi_abi();
int32_t tuneux_ohos_pause();
int32_t tuneux_ohos_resume();
int32_t tuneux_ohos_stop();
int32_t tuneux_ohos_snapshot(NativeSnapshot* snapshot);
int32_t tuneux_ohos_take_error(char* buffer, size_t capacity);
int32_t tuneux_ohos_fingerprint_start(const char* path);
int32_t tuneux_ohos_fingerprint_result(char* buffer, size_t capacity);
// 文件内部标签：字符串由 Rust 侧分配，用完经 tuneux_ohos_free_tags 归还；
// 返回 0 表示已读取，负数为失败（失败时结构各指针为空）。
int32_t tuneux_ohos_probe_path(const char* path, NativeTags* out);
int32_t tuneux_ohos_probe_fd(int32_t fd, const char* hint, NativeTags* out);
void tuneux_ohos_free_tags(NativeTags tags);

} // extern "C"

namespace {

napi_value makeInt(napi_env env, int32_t value) {
    napi_value result;
    napi_create_int32(env, value, &result);
    return result;
}

napi_value enableLog(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1];
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc != 1) return makeInt(env, -1);
    size_t length = 0;
    napi_get_value_string_utf8(env, args[0], nullptr, 0, &length);
    std::string path(length + 1, '\0');
    napi_get_value_string_utf8(env, args[0], path.data(), path.size(), &length);
    return makeInt(env, tuneux_ohos_enable_log(path.c_str()));
}

napi_value play(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1];
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc != 1) {
        napi_value result;
        napi_create_string_utf8(env, "缺少播放路径", NAPI_AUTO_LENGTH, &result);
        return result;
    }
    size_t length = 0;
    napi_get_value_string_utf8(env, args[0], nullptr, 0, &length);
    std::string path(length + 1, '\0');
    napi_get_value_string_utf8(env, args[0], path.data(), path.size(), &length);
    const int32_t code = tuneux_ohos_play(path.c_str());
    std::string message;
    if (code != 0) {
        message = "播放启动失败：" + std::to_string(code);
        char error[2048];
        if (tuneux_ohos_take_error(error, sizeof(error)) == 1) message = error;
    }
    napi_value result;
    napi_create_string_utf8(env, message.c_str(), NAPI_AUTO_LENGTH, &result);
    return result;
}

napi_value playFd(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2];
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc != 2) {
        napi_value result;
        napi_create_string_utf8(env, "需要描述符与音源名称", NAPI_AUTO_LENGTH, &result);
        return result;
    }
    int32_t fd = -1;
    if (napi_get_value_int32(env, args[0], &fd) != napi_ok || fd < 0) {
        napi_value result;
        napi_create_string_utf8(env, "无效的文件描述符", NAPI_AUTO_LENGTH, &result);
        return result;
    }
    size_t length = 0;
    napi_get_value_string_utf8(env, args[1], nullptr, 0, &length);
    std::string hint(length + 1, '\0');
    napi_get_value_string_utf8(env, args[1], hint.data(), hint.size(), &length);
    const int32_t code = tuneux_ohos_play_fd(fd, hint.c_str());
    std::string message;
    if (code != 0) {
        message = "播放启动失败：" + std::to_string(code);
        char error[2048];
        if (tuneux_ohos_take_error(error, sizeof(error)) == 1) message = error;
    }
    napi_value result;
    napi_create_string_utf8(env, message.c_str(), NAPI_AUTO_LENGTH, &result);
    return result;
}

napi_value abi(napi_env env, napi_callback_info) {
    return makeInt(env, static_cast<int32_t>(tuneux_ohos_ffi_abi()));
}

napi_value pause(napi_env env, napi_callback_info) {
    return makeInt(env, tuneux_ohos_pause());
}

napi_value resume(napi_env env, napi_callback_info) {
    return makeInt(env, tuneux_ohos_resume());
}

napi_value stop(napi_env env, napi_callback_info) {
    return makeInt(env, tuneux_ohos_stop());
}

void setNumber(napi_env env, napi_value object, const char* name, double value) {
    napi_value item;
    napi_create_double(env, value, &item);
    napi_set_named_property(env, object, name, item);
}

void setBool(napi_env env, napi_value object, const char* name, bool value) {
    napi_value item;
    napi_get_boolean(env, value, &item);
    napi_set_named_property(env, object, name, item);
}

napi_value snapshot(napi_env env, napi_callback_info) {
    NativeSnapshot current{};
    const int32_t code = tuneux_ohos_snapshot(&current);
    if (code != 0) return makeInt(env, code);
    napi_value object;
    napi_create_object(env, &object);
    setNumber(env, object, "position", current.position);
    setNumber(env, object, "duration", current.duration);
    setNumber(env, object, "sampleRate", current.sampleRate);
    setNumber(env, object, "channels", current.channels);
    setBool(env, object, "playing", current.playing != 0);
    setBool(env, object, "atEof", current.atEof != 0);
    setBool(env, object, "bitstream", current.bitstream != 0);
    char error[2048];
    if (tuneux_ohos_take_error(error, sizeof(error)) == 1) {
        napi_value item;
        napi_create_string_utf8(env, error, NAPI_AUTO_LENGTH, &item);
        napi_set_named_property(env, object, "error", item);
    }
    return object;
}

napi_value fingerprintStart(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1];
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc != 1) return makeInt(env, -1);
    size_t length = 0;
    napi_get_value_string_utf8(env, args[0], nullptr, 0, &length);
    std::string path(length + 1, '\0');
    napi_get_value_string_utf8(env, args[0], path.data(), path.size(), &length);
    return makeInt(env, tuneux_ohos_fingerprint_start(path.c_str()));
}

napi_value fingerprintResult(napi_env env, napi_callback_info) {
    char result[2048];
    const int32_t code = tuneux_ohos_fingerprint_result(result, sizeof(result));
    napi_value value;
    napi_create_string_utf8(env, code == 1 ? result : "", NAPI_AUTO_LENGTH, &value);
    return value;
}

napi_value stringOrNull(napi_env env, const char* text) {
    napi_value value;
    if (text == nullptr || text[0] == '\0') {
        napi_get_null(env, &value);
        return value;
    }
    napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &value);
    return value;
}

// 把 Rust 侧标签转成 ArkTS 对象并立即归还原生字符串；标题 / 艺人 / 专辑缺失时为 null，
// 由界面层决定回退（标题回退文件名，其余留空）。
napi_value tagsObject(napi_env env, NativeTags& tags) {
    napi_value object;
    napi_create_object(env, &object);
    napi_set_named_property(env, object, "title", stringOrNull(env, tags.title));
    napi_set_named_property(env, object, "artist", stringOrNull(env, tags.artist));
    napi_set_named_property(env, object, "album", stringOrNull(env, tags.album));
    setNumber(env, object, "trackNumber", tags.track_number);
    tuneux_ohos_free_tags(tags);
    tags = NativeTags{};
    return object;
}

napi_value probePath(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value args[1];
    napi_get_cb_info(env, info, &argc, args, nullptr, nullptr);
    if (argc != 1) return makeInt(env, -1);
    size_t length = 0;
    napi_get_value_string_utf8(env, args[0], nullptr, 0, &length);
    std::string path(length + 1, '\0');
    napi_get_value_string_utf8(env, args[0], path.data(), path.size(), &length);
    NativeTags tags{};
    if (tuneux_ohos_probe_path(path.c_str(), &tags) != 0) {
        tuneux_ohos_free_tags(tags);
        return makeInt(env, -2);
    }
    return tagsObject(env, tags);
}

napi_value probeFd(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value args[2];
    if (napi_get_cb_info(env, info, &argc, args, nullptr, nullptr) != napi_ok || argc != 2) {
        return makeInt(env, -1);
    }
    int32_t fd = -1;
    if (napi_get_value_int32(env, args[0], &fd) != napi_ok || fd < 0) {
        return makeInt(env, -1);
    }
    auto closeAndFail = [&](int32_t code) {
        close(fd);
        return makeInt(env, code);
    };
    size_t length = 0;
    if (napi_get_value_string_utf8(env, args[1], nullptr, 0, &length) != napi_ok) {
        return closeAndFail(-2);
    }
    std::string hint(length + 1, '\0');
    if (napi_get_value_string_utf8(env, args[1], hint.data(), hint.size(), &length) != napi_ok) {
        return closeAndFail(-2);
    }
    NativeTags tags{};
    if (tuneux_ohos_probe_fd(fd, hint.c_str(), &tags) != 0) {
        tuneux_ohos_free_tags(tags);
        return makeInt(env, -2);
    }
    return tagsObject(env, tags);
}

napi_value init(napi_env env, napi_value exports) {
    const napi_property_descriptor properties[] = {
        {"enableLog", nullptr, enableLog, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"play", nullptr, play, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"playFd", nullptr, playFd, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"abi", nullptr, abi, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"pause", nullptr, pause, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"resume", nullptr, resume, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"stop", nullptr, stop, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"snapshot", nullptr, snapshot, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"fingerprintStart", nullptr, fingerprintStart, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"fingerprintResult", nullptr, fingerprintResult, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"probePath", nullptr, probePath, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"probeFd", nullptr, probeFd, nullptr, nullptr, nullptr, napi_default, nullptr},
    };
    napi_define_properties(env, exports, sizeof(properties) / sizeof(properties[0]), properties);
    return exports;
}

} // namespace

NAPI_MODULE(ohaudio_smoke, init)
