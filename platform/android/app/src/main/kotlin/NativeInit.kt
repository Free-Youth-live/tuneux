// ffilayerx 的 Android 初始化入口：cpal/oboe 经 ndk-context 需要 JavaVM + Context。
// 必须在创建 FfiEngine 之前调用；重复调用幂等（Activity 重建安全）。
package tuneux.android.stage0

import android.content.Context

object NativeInit {
    init {
        System.loadLibrary("tuneux_ffilayerx")
    }

    fun ensureLoaded() = Unit

    external fun init(context: Context): Int
}
