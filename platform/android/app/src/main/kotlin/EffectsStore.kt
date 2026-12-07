// 音效面板状态（EQ 十段 + 压缩器五参数）：打开面板时分配槽位，
// 调节即写引擎；槽位随 Service 生命周期。
package tuneux.android.stage0

import uniffi.tuneux_ffilayerx.eqFrequencies

object EffectsStore {
    var eqSlot: UInt? = null
    var compSlot: UInt? = null

    val eqGains = FloatArray(10)
    var eqOn = true

    fun ensureEqSlot(): UInt? {
        if (eqSlot == null) {
            eqSlot = EngineHolder.engine?.eqAlloc()
            eqSlot?.let { slot -> EngineHolder.engine?.eqSetEnabled(slot, eqOn) }
        }
        return eqSlot
    }

    fun setEqGain(band: Int, gain: Float) {
        val slot = ensureEqSlot() ?: return
        eqGains[band] = gain
        EngineHolder.engine?.eqSetBand(slot, band.toUInt(), gain)
    }

    fun setEqEnabled(on: Boolean) {
        eqOn = on
        eqSlot?.let { EngineHolder.engine?.eqSetEnabled(it, on) }
    }

    fun ensureCompSlot(): UInt? {
        if (compSlot == null) {
            compSlot = EngineHolder.engine?.compAlloc()
        }
        return compSlot
    }

    fun setCompParam(name: String, value: Float) {
        val slot = ensureCompSlot() ?: return
        EngineHolder.engine?.compSetParam(slot, name, value)
    }

    fun setCompEnabled(on: Boolean) {
        compSlot?.let { EngineHolder.engine?.compSetEnabled(it, on) }
    }

    fun compParams() = ensureCompSlot()?.let { slot -> EngineHolder.engine?.compParams(slot) }

    fun eqFreqs(): List<Float> = eqFrequencies()

    /// 引擎销毁后槽位编号同时失效；下次打开音效页时按新引擎重新分配。
    fun resetForEngineRecreation() {
        eqSlot = null
        compSlot = null
    }
}
