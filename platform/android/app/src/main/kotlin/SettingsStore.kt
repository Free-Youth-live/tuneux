// 设置项的持久化与启动应用（SharedPreferences）。
// 与播放列表/断点分离：这里存音量、ReplayGain、介质、语言与播放方式。
package tuneux.android.stage0

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow

object SettingsStore {
    private const val PREFS = "tuneux-settings"
    private const val KEY_VOLUME = "volume"
    private const val KEY_RG = "replay_gain"
    private const val KEY_MEDIUM = "medium"
    private const val KEY_LANG = "lang"
    private const val KEY_COLOR_MODE = "color_mode"
    private const val KEY_BAR_STYLE = "bar_style"
    private const val KEY_DRAW_MODE = "draw_mode"
    private const val KEY_VU_FACE = "vu_face"
    private const val KEY_METER_REFERENCE_DB = "meter_reference_db"
    private const val KEY_ORDER = "play_order"
    private const val KEY_SHUFFLE = "shuffle"
    private const val KEY_REPEAT = "repeat"

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun volume(context: Context) = prefs(context).getFloat(KEY_VOLUME, 0.5f)
    fun replayGain(context: Context) = prefs(context).getBoolean(KEY_RG, false)
    fun medium(context: Context) = prefs(context).getString(KEY_MEDIUM, "none") ?: "none"
    fun lang(context: Context) = prefs(context).getString(KEY_LANG, "zh") ?: "zh"

    /// 深浅色模式：dark（默认，对齐桌面深色终端观感）/ light / system。
    fun colorMode(context: Context) = prefs(context).getString(KEY_COLOR_MODE, "dark") ?: "dark"
    fun barStyle(context: Context) = (prefs(context).getString(KEY_BAR_STYLE, "matrix") ?: "matrix")
        .takeIf { it in setOf("matrix", "blocks", "ascii", "hanzi") } ?: "matrix"
    fun drawMode(context: Context) = prefs(context).getString(KEY_DRAW_MODE, "char") ?: "char"
    fun vuFace(context: Context) = (prefs(context).getString(KEY_VU_FACE, "auto") ?: "auto")
        .takeIf { it in setOf("auto", "warm", "precision", "amber") } ?: "auto"
    fun meterReferenceDb(context: Context): Int =
        prefs(context).getInt(KEY_METER_REFERENCE_DB, -18).takeIf { it == -18 || it == -20 } ?: -18

    val colorModeFlow = MutableStateFlow("dark")
    val barStyleFlow = MutableStateFlow("matrix")
    val drawModeFlow = MutableStateFlow("char")
    val vuFaceFlow = MutableStateFlow("auto")
    val meterReferenceDbFlow = MutableStateFlow(-18)

    fun setColorMode(context: Context, mode: String) {
        prefs(context).edit().putString(KEY_COLOR_MODE, mode).apply()
        colorModeFlow.value = mode
    }

    fun setBarStyle(context: Context, style: String) {
        require(style in setOf("matrix", "blocks", "ascii", "hanzi"))
        prefs(context).edit().putString(KEY_BAR_STYLE, style).apply()
        barStyleFlow.value = style
    }

    fun setDrawMode(context: Context, mode: String) {
        require(mode in setOf("char", "solid"))
        prefs(context).edit().putString(KEY_DRAW_MODE, mode).apply()
        drawModeFlow.value = mode
    }

    fun setVuFace(context: Context, face: String) {
        require(face in setOf("auto", "warm", "precision", "amber"))
        prefs(context).edit().putString(KEY_VU_FACE, face).apply()
        vuFaceFlow.value = face
    }

    fun setMeterReferenceDb(context: Context, referenceDb: Int) {
        require(referenceDb == -18 || referenceDb == -20)
        prefs(context).edit().putInt(KEY_METER_REFERENCE_DB, referenceDb).apply()
        meterReferenceDbFlow.value = referenceDb
    }

    private fun legacyOrder(context: Context) = prefs(context).getString(KEY_ORDER, "list") ?: "list"
    fun shuffle(context: Context) = prefs(context).getBoolean(KEY_SHUFFLE, legacyOrder(context) == "shuffle")
    fun repeat(context: Context) = prefs(context).getString(KEY_REPEAT, legacyOrder(context)) ?: "list"

    fun setShuffle(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_SHUFFLE, enabled).apply()
        EngineHolder.shuffleEnabled = enabled
    }

    fun setRepeat(context: Context, mode: String) {
        prefs(context).edit().putString(KEY_REPEAT, mode).apply()
        EngineHolder.repeatMode = mode
    }

    fun setVolume(context: Context, value: Float) {
        prefs(context).edit().putFloat(KEY_VOLUME, value).apply()
        EngineHolder.setVolume(value)
    }

    fun setReplayGain(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_RG, enabled).apply()
        EngineHolder.setReplayGainEnabled(enabled)
    }

    fun setMedium(context: Context, name: String) {
        prefs(context).edit().putString(KEY_MEDIUM, name).apply()
        EngineHolder.setMedium(name)
    }

    fun setLang(context: Context, lang: String) {
        prefs(context).edit().putString(KEY_LANG, lang).apply()
    }

    /// 引擎与 Service 播放环境都就绪后，由一次性初始化协调器调用。
    fun applyToEngine(context: Context) {
        EngineHolder.setVolume(volume(context))
        EngineHolder.setReplayGainEnabled(replayGain(context))
        EngineHolder.setMedium(medium(context))
        EngineHolder.shuffleEnabled = shuffle(context)
        EngineHolder.repeatMode = repeat(context)
        EffectsStore.applyToEngine(context)
    }
}
