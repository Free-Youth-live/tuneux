// 音效状态与预设持久化（EQ 十段 + 压缩器五参数 + 自定义预设）。
// 参数经 SharedPreferences 跨进程保存；引擎启动或重建时由 SettingsStore.applyToEngine 恢复到核心槽位。
package tuneux.android.stage0

import android.content.Context
import kotlin.math.abs
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import uniffi.tuneux_ffilayerx.eqFrequencies

data class EffectPreset(
    val name: String,
    val englishName: String,
    val builtIn: Boolean,
    val gains: List<Float>,
    val compEnabled: Boolean = false,
    val threshold: Float = -20f,
    val ratio: Float = 4f,
    val attackMs: Float = 10f,
    val releaseMs: Float = 100f,
    val makeup: Float = 0f,
)

data class EffectsUiState(
    val eqOn: Boolean = true,
    val eqGains: List<Float> = List(10) { 0f },
    val compOn: Boolean = false,
    val threshold: Float = -20f,
    val ratio: Float = 4f,
    val attackMs: Float = 10f,
    val releaseMs: Float = 100f,
    val makeup: Float = 0f,
    val activePresetName: String = "平坦",
    val dirty: Boolean = false,
    val presets: List<EffectPreset> = EffectsStore.BUILT_IN_PRESETS,
    val revision: Int = 0,
)

object EffectsStore {
    private const val PREFS = "tuneux-effects"
    private const val KEY_EQ_ON = "eq_on"
    private const val KEY_EQ_GAINS = "eq_gains"
    private const val KEY_COMP_ON = "comp_on"
    private const val KEY_COMP_THRESHOLD = "comp_threshold"
    private const val KEY_COMP_RATIO = "comp_ratio"
    private const val KEY_COMP_ATTACK = "comp_attack_ms"
    private const val KEY_COMP_RELEASE = "comp_release_ms"
    private const val KEY_COMP_MAKEUP = "comp_makeup"
    private const val KEY_ACTIVE_PRESET = "active_preset"
    private const val KEY_DIRTY = "dirty"
    private const val KEY_CUSTOM_PRESETS = "custom_presets"

    val BUILT_IN_PRESETS = listOf(
        EffectPreset("平坦", "Flat", true, listOf(0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f)),
        EffectPreset("低音增强", "Bass boost", true, listOf(5f, 4f, 3f, 2f, 1f, 0f, 0f, 0f, 0f, 0f)),
        EffectPreset("人声", "Vocal", true, listOf(0f, 0f, 1f, 2f, 3f, 3f, 2f, 1f, 0f, -1f)),
        EffectPreset("高音增强", "Treble boost", true, listOf(0f, 0f, 0f, 0f, 0f, 0f, 1f, 2f, 3f, 4f)),
    )

    var eqSlot: UInt? = null
        private set
    var compSlot: UInt? = null
        private set

    private var loaded = false
    private val _state = MutableStateFlow(EffectsUiState())
    val state = _state.asStateFlow()

    val eqGains: FloatArray
        get() = _state.value.eqGains.toFloatArray()

    val eqOn: Boolean
        get() = _state.value.eqOn

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun clamp(value: Float, min: Float, max: Float, fallback: Float): Float =
        if (value.isFinite()) value.coerceIn(min, max) else fallback

    @Synchronized
    fun load(context: Context) {
        if (loaded) return
        loaded = true
        val p = prefs(context)
        val eqOn = p.getBoolean(KEY_EQ_ON, true)
        val gains = parseGains(p.getString(KEY_EQ_GAINS, null))
        val compOn = p.getBoolean(KEY_COMP_ON, false)
        val threshold = clamp(p.getFloat(KEY_COMP_THRESHOLD, -20f), -60f, 0f, -20f)
        val ratio = clamp(p.getFloat(KEY_COMP_RATIO, 4f), 1f, 20f, 4f)
        val attackMs = clamp(p.getFloat(KEY_COMP_ATTACK, 10f), 0.1f, 1000f, 10f)
        val releaseMs = clamp(p.getFloat(KEY_COMP_RELEASE, 100f), 1f, 5000f, 100f)
        val makeup = clamp(p.getFloat(KEY_COMP_MAKEUP, 0f), -20f, 20f, 0f)
        val custom = parseCustomPresets(p.getString(KEY_CUSTOM_PRESETS, null))
        val allPresets = BUILT_IN_PRESETS + custom
        val savedName = p.getString(KEY_ACTIVE_PRESET, null)
        val activeName = if (savedName != null && allPresets.any { it.name == savedName }) {
            savedName
        } else {
            BUILT_IN_PRESETS.first().name
        }
        val dirty = p.getBoolean(KEY_DIRTY, false)
        _state.value = EffectsUiState(
            eqOn = eqOn,
            eqGains = gains,
            compOn = compOn,
            threshold = threshold,
            ratio = ratio,
            attackMs = attackMs,
            releaseMs = releaseMs,
            makeup = makeup,
            activePresetName = activeName,
            dirty = dirty,
            presets = allPresets,
            revision = _state.value.revision + 1,
        )
    }

    private fun save(context: Context? = EngineHolder.appContext) {
        val ctx = context ?: return
        val current = _state.value
        val gainsJson = JSONArray().apply { current.eqGains.forEach { put(it.toDouble()) } }
        val customJson = JSONArray().apply {
            current.presets.filterNot { it.builtIn }.forEach { preset ->
                put(
                    JSONObject().apply {
                        put("name", preset.name)
                        put("gains", JSONArray().apply { preset.gains.forEach { put(it.toDouble()) } })
                        put("compEnabled", preset.compEnabled)
                        put("threshold", preset.threshold.toDouble())
                        put("ratio", preset.ratio.toDouble())
                        put("attackMs", preset.attackMs.toDouble())
                        put("releaseMs", preset.releaseMs.toDouble())
                        put("makeup", preset.makeup.toDouble())
                    },
                )
            }
        }
        prefs(ctx).edit()
            .putBoolean(KEY_EQ_ON, current.eqOn)
            .putString(KEY_EQ_GAINS, gainsJson.toString())
            .putBoolean(KEY_COMP_ON, current.compOn)
            .putFloat(KEY_COMP_THRESHOLD, current.threshold)
            .putFloat(KEY_COMP_RATIO, current.ratio)
            .putFloat(KEY_COMP_ATTACK, current.attackMs)
            .putFloat(KEY_COMP_RELEASE, current.releaseMs)
            .putFloat(KEY_COMP_MAKEUP, current.makeup)
            .putString(KEY_ACTIVE_PRESET, current.activePresetName)
            .putBoolean(KEY_DIRTY, current.dirty)
            .putString(KEY_CUSTOM_PRESETS, customJson.toString())
            .apply()
    }

    private fun parseGains(raw: String?): List<Float> {
        if (raw.isNullOrBlank()) return List(10) { 0f }
        return runCatching {
            val array = JSONArray(raw)
            List(10) { index ->
                val value = if (index < array.length()) array.optDouble(index, 0.0).toFloat() else 0f
                clamp(value, -12f, 12f, 0f)
            }
        }.getOrElse { List(10) { 0f } }
    }

    private fun parseCustomPresets(raw: String?): List<EffectPreset> {
        if (raw.isNullOrBlank()) return emptyList()
        val builtInNames = BUILT_IN_PRESETS.map { it.name }.toSet()
        return runCatching {
            val array = JSONArray(raw)
            buildList {
                val seen = mutableSetOf<String>()
                for (i in 0 until array.length()) {
                    val obj = array.optJSONObject(i) ?: continue
                    val name = obj.optString("name", "").trim()
                    if (name.isEmpty() || name in builtInNames || !seen.add(name)) continue
                    val gainsArray = obj.optJSONArray("gains")
                    val gains = List(10) { band ->
                        val v = if (gainsArray != null && band < gainsArray.length()) {
                            gainsArray.optDouble(band, 0.0).toFloat()
                        } else {
                            0f
                        }
                        clamp(v, -12f, 12f, 0f)
                    }
                    add(
                        EffectPreset(
                            name = name,
                            englishName = name,
                            builtIn = false,
                            gains = gains,
                            compEnabled = obj.optBoolean("compEnabled", false),
                            threshold = clamp(obj.optDouble("threshold", -20.0).toFloat(), -60f, 0f, -20f),
                            ratio = clamp(obj.optDouble("ratio", 4.0).toFloat(), 1f, 20f, 4f),
                            attackMs = clamp(obj.optDouble("attackMs", 10.0).toFloat(), 0.1f, 1000f, 10f),
                            releaseMs = clamp(obj.optDouble("releaseMs", 100.0).toFloat(), 1f, 5000f, 100f),
                            makeup = clamp(obj.optDouble("makeup", 0.0).toFloat(), -20f, 20f, 0f),
                        ),
                    )
                }
            }
        }.getOrDefault(emptyList())
    }

    fun ensureEqSlot(): UInt? {
        val engine = EngineHolder.engine ?: return null
        if (eqSlot == null) {
            eqSlot = engine.eqAlloc()
            eqSlot?.let { slot -> pushEqToSlot(slot) }
        }
        return eqSlot
    }

    private fun pushEqToSlot(slot: UInt) {
        val engine = EngineHolder.engine ?: return
        val current = _state.value
        current.eqGains.forEachIndexed { band, gain ->
            engine.eqSetBand(slot, band.toUInt(), gain)
        }
        engine.eqSetEnabled(slot, current.eqOn)
    }

    fun ensureCompSlot(): UInt? {
        val engine = EngineHolder.engine ?: return null
        if (compSlot == null) {
            compSlot = engine.compAlloc()
            compSlot?.let { slot -> pushCompToSlot(slot) }
        }
        return compSlot
    }

    private fun pushCompToSlot(slot: UInt) {
        val engine = EngineHolder.engine ?: return
        val current = _state.value
        engine.compSetParam(slot, "threshold", current.threshold)
        engine.compSetParam(slot, "ratio", current.ratio)
        engine.compSetParam(slot, "attack_ms", current.attackMs)
        engine.compSetParam(slot, "release_ms", current.releaseMs)
        engine.compSetParam(slot, "makeup", current.makeup)
        engine.compSetEnabled(slot, current.compOn)
    }

    /// 引擎启动或重建后恢复持久化音效；仅当实际启用且有调节时分配槽位，默认保持原始直通。
    fun applyToEngine(context: Context) {
        load(context)
        val current = _state.value
        val hasEqAdjustment = current.eqOn && current.eqGains.any { abs(it) > 0.01f }
        if (hasEqAdjustment) {
            ensureEqSlot()?.let { pushEqToSlot(it) }
        } else {
            eqSlot?.let { pushEqToSlot(it) }
        }
        if (current.compOn) {
            ensureCompSlot()?.let { pushCompToSlot(it) }
        } else {
            compSlot?.let { pushCompToSlot(it) }
        }
        EngineHolder.engine?.diagnosticLog(
            "effects_restore",
            "eq_on=${current.eqOn} eq_slot=$eqSlot comp_on=${current.compOn} comp_slot=$compSlot " +
                "preset=${current.activePresetName} gains=${current.eqGains.joinToString(",")}",
        )
    }

    fun setEqGain(band: Int, gain: Float, persist: Boolean = true, context: Context? = EngineHolder.appContext) {
        if (band !in 0 until 10) return
        val clamped = clamp(gain, -12f, 12f, 0f)
        val updated = _state.value.eqGains.toMutableList().apply { this[band] = clamped }
        _state.value = _state.value.copy(eqGains = updated, dirty = true)
        ensureEqSlot()?.let { slot -> EngineHolder.engine?.eqSetBand(slot, band.toUInt(), clamped) }
        if (persist) save(context)
    }

    fun boostBands(range: IntRange, delta: Float, context: Context? = EngineHolder.appContext) {
        val updated = _state.value.eqGains.toMutableList()
        for (band in range) {
            if (band in updated.indices) {
                updated[band] = clamp(updated[band] + delta, -12f, 12f, 0f)
            }
        }
        _state.value = _state.value.copy(
            eqGains = updated,
            dirty = true,
            revision = _state.value.revision + 1,
        )
        ensureEqSlot()?.let { pushEqToSlot(it) }
        save(context)
    }

    fun setEqEnabled(on: Boolean, context: Context? = EngineHolder.appContext) {
        _state.value = _state.value.copy(eqOn = on)
        if (on) {
            ensureEqSlot()?.let { pushEqToSlot(it) }
        } else {
            eqSlot?.let { EngineHolder.engine?.eqSetEnabled(it, false) }
        }
        save(context)
    }

    fun setCompParam(
        name: String,
        value: Float,
        persist: Boolean = true,
        context: Context? = EngineHolder.appContext,
    ) {
        val current = _state.value
        val next = when (name) {
            "threshold" -> current.copy(threshold = clamp(value, -60f, 0f, current.threshold), dirty = true)
            "ratio" -> current.copy(ratio = clamp(value, 1f, 20f, current.ratio), dirty = true)
            "attack_ms" -> current.copy(attackMs = clamp(value, 0.1f, 1000f, current.attackMs), dirty = true)
            "release_ms" -> current.copy(releaseMs = clamp(value, 1f, 5000f, current.releaseMs), dirty = true)
            "makeup" -> current.copy(makeup = clamp(value, -20f, 20f, current.makeup), dirty = true)
            else -> return
        }
        _state.value = next
        ensureCompSlot()?.let { slot ->
            val clamped = when (name) {
                "threshold" -> next.threshold
                "ratio" -> next.ratio
                "attack_ms" -> next.attackMs
                "release_ms" -> next.releaseMs
                else -> next.makeup
            }
            EngineHolder.engine?.compSetParam(slot, name, clamped)
        }
        if (persist) save(context)
    }

    fun setCompEnabled(on: Boolean, context: Context? = EngineHolder.appContext) {
        _state.value = _state.value.copy(compOn = on)
        if (on) {
            ensureCompSlot()?.let { pushCompToSlot(it) }
        } else {
            compSlot?.let { EngineHolder.engine?.compSetEnabled(it, false) }
        }
        save(context)
    }

    fun applyLimiter(context: Context? = EngineHolder.appContext) {
        _state.value = _state.value.copy(
            compOn = true,
            threshold = -8f,
            ratio = 12f,
            attackMs = 5f,
            releaseMs = 80f,
            makeup = 3f,
            dirty = true,
            revision = _state.value.revision + 1,
        )
        ensureCompSlot()?.let { pushCompToSlot(it) }
        save(context)
    }

    fun applyPreset(name: String, context: Context? = EngineHolder.appContext) {
        val preset = _state.value.presets.firstOrNull { it.name == name } ?: return
        _state.value = _state.value.copy(
            eqGains = preset.gains,
            compOn = preset.compEnabled,
            threshold = preset.threshold,
            ratio = preset.ratio,
            attackMs = preset.attackMs,
            releaseMs = preset.releaseMs,
            makeup = preset.makeup,
            activePresetName = preset.name,
            dirty = false,
            revision = _state.value.revision + 1,
        )
        if (_state.value.eqOn && preset.gains.any { abs(it) > 0.01f }) {
            ensureEqSlot()?.let { pushEqToSlot(it) }
        } else {
            eqSlot?.let { pushEqToSlot(it) }
        }
        if (preset.compEnabled) {
            ensureCompSlot()?.let { pushCompToSlot(it) }
        } else {
            compSlot?.let { pushCompToSlot(it) }
        }
        save(context)
    }

    fun cyclePreset(context: Context? = EngineHolder.appContext) {
        val list = _state.value.presets
        if (list.isEmpty()) return
        val index = list.indexOfFirst { it.name == _state.value.activePresetName }
        val next = list[(index + 1).coerceAtLeast(0) % list.size]
        applyPreset(next.name, context)
    }

    /// 保存为自定义预设（同名自定义预设覆写，禁止覆盖内置预设）。返回是否保存成功。
    fun saveCustomPreset(rawName: String, context: Context? = EngineHolder.appContext): Boolean {
        val name = rawName.trim()
        if (name.isEmpty()) return false
        if (BUILT_IN_PRESETS.any { it.name == name }) return false
        val current = _state.value
        val preset = EffectPreset(
            name = name,
            englishName = name,
            builtIn = false,
            gains = current.eqGains,
            compEnabled = current.compOn,
            threshold = current.threshold,
            ratio = current.ratio,
            attackMs = current.attackMs,
            releaseMs = current.releaseMs,
            makeup = current.makeup,
        )
        // 同名自定义预设原位覆写，保持列表顺序；自定义预设始终排在内置预设之后。
        val custom = current.presets.filterNot { it.builtIn }.toMutableList()
        val existingIndex = custom.indexOfFirst { it.name == name }
        if (existingIndex >= 0) custom[existingIndex] = preset else custom.add(preset)
        _state.value = current.copy(
            presets = BUILT_IN_PRESETS + custom,
            activePresetName = name,
            dirty = false,
            revision = current.revision + 1,
        )
        save(context)
        return true
    }

    /// 删除当前自定义预设并真正加载「平坦」；内置预设不可删除。
    fun deleteCustomPreset(name: String, context: Context? = EngineHolder.appContext): Boolean {
        val current = _state.value
        val target = current.presets.firstOrNull { it.name == name && !it.builtIn } ?: return false
        if (current.activePresetName == target.name) {
            applyPreset(BUILT_IN_PRESETS.first().name, context)
        }
        val remaining = current.presets.filterNot { it.name == target.name }
        _state.value = _state.value.copy(
            presets = remaining,
            revision = _state.value.revision + 1,
        )
        save(context)
        return true
    }

    fun persistCurrent(context: Context? = EngineHolder.appContext) {
        save(context)
    }

    fun eqFreqs(): List<Float> = eqFrequencies()

    /// 引擎销毁后槽位编号同时失效；下次引擎就绪时由 applyToEngine 按持久值重建。
    fun resetForEngineRecreation() {
        eqSlot = null
        compSlot = null
    }
}
