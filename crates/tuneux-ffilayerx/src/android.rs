//! Android 平台初始化：cpal/oboe 经 `ndk-context` 需要 JavaVM 与
//! `android.content.Context`。UniFFI 走 JNA 不经过 JNI 调用约定，故由原生壳
//! 在启动时显式调用本模块的 JNI 入口完成一次性初始化（在创建 FfiEngine 之前）。
//!
//! 本模块是 crate「手写零 unsafe」口径的唯一例外点：JNI 入口必须接收原始
//! 指针并转交 ndk-context，属 FFI 边界固有形态；所有不安全代码集中在本文件。

#![cfg(target_os = "android")]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use jni::objects::JObject;
use jni::sys::jint;
use jni::JNIEnv;

/// 是否已完成初始化（ndk-context 只允许初始化一次，重复调用会 panic；
/// Activity 重建 / 进程内重复调用必须幂等）。
static INITIALIZED: AtomicBool = AtomicBool::new(false);

/// 原生壳入口：`NativeInit.init(context)`（Kotlin 侧在加载本库后调用）。
///
/// 返回 0 = 成功；非 0 = 失败（错误码供壳侧日志定位）：
/// 1 = 获取 JavaVM 失败；2 = 创建 Context 全局引用失败。
#[no_mangle]
pub extern "system" fn Java_tuneux_android_stage0_NativeInit_init(
    env: JNIEnv,
    _class: JObject,
    context: JObject,
) -> jint {
    super::native_ffmpeg::install();
    if INITIALIZED.load(Ordering::Acquire) {
        return 0;
    }
    let vm = match env.get_java_vm() {
        Ok(vm) => vm,
        Err(_) => return 1,
    };
    let global = match env.new_global_ref(context) {
        Ok(global) => global,
        Err(_) => return 2,
    };
    // SAFETY：两个指针均来自当前 JNI 调用——JavaVM 由 JNIEnv 取得，Context
    // 已转为全局引用并刻意 forget（进程级常驻，与 ndk-context 的生命周期
    // 口径一致：初始化一次、不释放）。调用方保证只在初始化时调用一次，
    // 重复调用由 INITIALIZED 幂等拦截。
    unsafe {
        ndk_context::initialize_android_context(
            vm.get_java_vm_pointer().cast::<c_void>(),
            global.as_obj().as_raw().cast::<c_void>(),
        );
    }
    std::mem::forget(global);
    INITIALIZED.store(true, Ordering::Release);
    0
}
