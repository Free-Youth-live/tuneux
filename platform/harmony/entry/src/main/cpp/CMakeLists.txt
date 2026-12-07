cmake_minimum_required(VERSION 3.5.0)
project(ohaudio_smoke)

set(TUNEUX_RUST_LIB "${CMAKE_CURRENT_SOURCE_DIR}/libs/${OHOS_ARCH}/libtuneux_ffilayerx.a")

add_library(ohaudio_smoke SHARED ohaudio_napi.cpp)
target_compile_features(ohaudio_smoke PRIVATE cxx_std_17)
# libhilog_ndk.z.so：控制调用的诊断日志（Start / Pause 前后的流状态）。
target_link_libraries(ohaudio_smoke PUBLIC libace_napi.z.so libohaudio.so libhilog_ndk.z.so "${TUNEUX_RUST_LIB}")
