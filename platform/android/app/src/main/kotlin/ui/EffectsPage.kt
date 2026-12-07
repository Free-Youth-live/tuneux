package tuneux.android.stage0.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import java.io.File
import tuneux.android.stage0.EffectsStore
import tuneux.android.stage0.EngineHolder
import tuneux.android.stage0.FavoritesStore
import tuneux.android.stage0.LibraryStore
import tuneux.android.stage0.NowPlayingAssets
import tuneux.android.stage0.NowPlayingStore
import tuneux.android.stage0.PlaylistState
import tuneux.android.stage0.PlaylistStore
import tuneux.android.stage0.SettingsStore
import uniffi.tuneux_ffilayerx.TrackMetadata

// 音效面板（EQ 十段 / 压缩器五参数，直写 corex 槽位）。
@Composable
fun EffectsPage(modifier: Modifier) {
    var tab by androidx.compose.runtime.remember { androidx.compose.runtime.mutableIntStateOf(0) }
    var eqOn by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(EffectsStore.eqOn) }
    var presetIndex by androidx.compose.runtime.remember { androidx.compose.runtime.mutableIntStateOf(0) }
    var presetRevision by androidx.compose.runtime.remember { androidx.compose.runtime.mutableIntStateOf(0) }
    var compRevision by androidx.compose.runtime.remember { androidx.compose.runtime.mutableIntStateOf(0) }
    var dirty by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    val snapshot by EngineHolder.snapshot.collectAsState()
    val gains = EffectsStore.eqGains
    val freqs = EffectsStore.eqFreqs()
    val presets = listOf(
        "平坦" to floatArrayOf(0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f, 0f),
        "低音增强" to floatArrayOf(5f, 4f, 3f, 2f, 1f, 0f, 0f, 0f, 0f, 0f),
        "人声" to floatArrayOf(0f, 0f, 1f, 2f, 3f, 3f, 2f, 1f, 0f, -1f),
        "高音增强" to floatArrayOf(0f, 0f, 0f, 0f, 0f, 0f, 1f, 2f, 3f, 4f),
    )
    // 预设英文名（与中文逐项对应，仅显示用；预设数据本身保持中文键）。
    val presetNames = listOf("Flat", "Bass boost", "Vocal", "Treble boost")

    Column(modifier = modifier.fillMaxSize().padding(16.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = { tab = 0 }) {
                Icon(Icons.Filled.GraphicEq, contentDescription = null)
                Text(if (tab == 0) tr("· 均衡器 ·", "· EQ ·") else tr("均衡器", "EQ"))
            }
            Button(onClick = { tab = 1 }) {
                Icon(Icons.Filled.Tune, contentDescription = null)
                Text(if (tab == 1) tr("· 压缩器 ·", "· Compressor ·") else tr("压缩器", "Compressor"))
            }
        }
        Text(
            tr("输出：", "Output: ") + "AAudio / " +
                (snapshot?.srcSampleRate?.let { "$it Hz" } ?: tr("未知", "Unknown")) + " / " +
                (snapshot?.srcChannels?.let { "$it ${tr("声道", "ch")}" } ?: tr("未知声道", "Unknown ch")),
            style = MaterialTheme.typography.bodySmall,
        )
        if (dirty) {
            Text(tr("有未保存修改", "Unsaved changes"), color = MaterialTheme.colorScheme.tertiary)
        } else {
            Text(tr("预设：", "Preset: ") + tr(presets[presetIndex].first, presetNames[presetIndex]), style = MaterialTheme.typography.bodySmall)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = {
                presetIndex = (presetIndex + 1) % presets.size
                presets[presetIndex].second.forEachIndexed { band, gain ->
                    EffectsStore.setEqGain(band, gain)
                }
                presetRevision++
                dirty = false
            }) { Text(tr("切换预设", "Next preset")) }
            Button(onClick = {
                (0..2).forEach { band -> EffectsStore.setEqGain(band, gains[band] + 2f) }
                presetRevision++
                dirty = true
            }) { Text(tr("低音+", "Bass+")) }
            Button(onClick = {
                (7..9).forEach { band -> EffectsStore.setEqGain(band, gains[band] + 2f) }
                presetRevision++
                dirty = true
            }) { Text(tr("高音+", "Treble+")) }
            Button(onClick = {
                tab = 1
                EffectsStore.setCompParam("threshold", -8f)
                EffectsStore.setCompParam("ratio", 12f)
                EffectsStore.setCompParam("attack_ms", 5f)
                EffectsStore.setCompParam("release_ms", 80f)
                EffectsStore.setCompParam("makeup", 3f)
                compRevision++
                dirty = true
            }) { Text(tr("限幅", "Limiter")) }
        }
        if (tab == 0) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(tr("启用 EQ", "Enable EQ"))
                androidx.compose.material3.Switch(
                    checked = eqOn,
                    onCheckedChange = {
                        eqOn = it
                        EffectsStore.setEqEnabled(it)
                    },
                )
            }
            LazyColumn {
                items(freqs.size, key = { band -> "$presetRevision-$band" }) { band ->
                    var gain by androidx.compose.runtime.remember {
                        androidx.compose.runtime.mutableFloatStateOf(gains[band])
                    }
                    Text("${freqs[band].toInt()} Hz：${"%.1f".format(gain)} dB")
                    Slider(
                        value = gain,
                        onValueChange = {
                            gain = it
                            EffectsStore.setEqGain(band, it)
                            dirty = true
                        },
                        valueRange = -12f..12f,
                    )
                }
            }
        } else {
            data class CompParam(
                val name: String,
                val label: String,
                val min: Float,
                val max: Float,
                val initial: Float,
            )
            val current = EffectsStore.compParams()
            // 范围与 corex compressor.rs 的公开常量一致；初值直接回读当前槽位。
            val params = listOf(
                CompParam("threshold", tr("阈值 dB", "Threshold dB"), -60f, 0f, current?.threshold ?: -20f),
                CompParam("ratio", tr("压缩比", "Ratio"), 1f, 20f, current?.ratio ?: 4f),
                CompParam("attack_ms", tr("启动 ms", "Attack ms"), 0.1f, 1000f, current?.attackMs ?: 10f),
                CompParam("release_ms", tr("释放 ms", "Release ms"), 1f, 5000f, current?.releaseMs ?: 100f),
                CompParam("makeup", tr("补偿 dB", "Makeup dB"), -20f, 20f, current?.makeup ?: 0f),
            )
            LazyColumn {
                items(
                    params.size,
                    key = { index -> "${EffectsStore.compSlot}:${params[index].name}:$compRevision" },
                ) { index ->
                    val (name, label, min, max, initial) = params[index]
                    var value by androidx.compose.runtime.remember {
                        androidx.compose.runtime.mutableFloatStateOf(initial)
                    }
                    Text("$label：${"%.1f".format(value)}")
                    Slider(
                        value = value,
                        onValueChange = {
                            value = it
                            EffectsStore.setCompParam(name, it)
                            dirty = true
                        },
                        valueRange = min..max,
                    )
                }
            }
        }
    }
}

// 终端原生采用 Classic Mac OS 铂金灰阶：浅灰窗口、白色内容面、
// 石墨灰深色模式；支持手动深浅色与跟随系统，选中项反白。
// 电平三档统一使用正文色；彩色主题后续各自定义阈值色。
fun terminalColorScheme(darkTheme: Boolean) =
    if (darkTheme) {
        androidx.compose.material3.darkColorScheme().copy(
            primary = androidx.compose.ui.graphics.Color.White,
            onPrimary = androidx.compose.ui.graphics.Color.Black,
            primaryContainer = androidx.compose.ui.graphics.Color(0xFF303030),
            onPrimaryContainer = androidx.compose.ui.graphics.Color.White,
            secondary = androidx.compose.ui.graphics.Color(0xFFCCCCCC),
            onSecondary = androidx.compose.ui.graphics.Color.Black,
            tertiary = androidx.compose.ui.graphics.Color(0xFFAAAAAA),
            onTertiary = androidx.compose.ui.graphics.Color.Black,
            background = androidx.compose.ui.graphics.Color(0xFF1B1B1B),
            onBackground = androidx.compose.ui.graphics.Color.White,
            surface = androidx.compose.ui.graphics.Color(0xFF2A2A2A),
            onSurface = androidx.compose.ui.graphics.Color.White,
            surfaceVariant = androidx.compose.ui.graphics.Color(0xFF383838),
            onSurfaceVariant = androidx.compose.ui.graphics.Color(0xFFBBBBBB),
            surfaceContainer = androidx.compose.ui.graphics.Color(0xFF242424),
            surfaceContainerHigh = androidx.compose.ui.graphics.Color(0xFF2A2A2A),
            surfaceContainerHighest = androidx.compose.ui.graphics.Color(0xFF383838),
            secondaryContainer = androidx.compose.ui.graphics.Color.White,
            onSecondaryContainer = androidx.compose.ui.graphics.Color.Black,
            outline = androidx.compose.ui.graphics.Color(0xFF555555),
        )
    } else {
        androidx.compose.material3.lightColorScheme().copy(
            primary = androidx.compose.ui.graphics.Color.Black,
            onPrimary = androidx.compose.ui.graphics.Color.White,
            primaryContainer = androidx.compose.ui.graphics.Color(0xFFE0E0E0),
            onPrimaryContainer = androidx.compose.ui.graphics.Color.Black,
            secondary = androidx.compose.ui.graphics.Color(0xFF333333),
            onSecondary = androidx.compose.ui.graphics.Color.White,
            tertiary = androidx.compose.ui.graphics.Color(0xFF555555),
            onTertiary = androidx.compose.ui.graphics.Color.White,
            background = androidx.compose.ui.graphics.Color(0xFFD6D6D6),
            onBackground = androidx.compose.ui.graphics.Color.Black,
            surface = androidx.compose.ui.graphics.Color(0xFFF2F2F2),
            onSurface = androidx.compose.ui.graphics.Color.Black,
            surfaceVariant = androidx.compose.ui.graphics.Color(0xFFE2E2E2),
            onSurfaceVariant = androidx.compose.ui.graphics.Color(0xFF444444),
            surfaceContainer = androidx.compose.ui.graphics.Color(0xFFE6E6E6),
            surfaceContainerHigh = androidx.compose.ui.graphics.Color(0xFFF2F2F2),
            surfaceContainerHighest = androidx.compose.ui.graphics.Color.White,
            secondaryContainer = androidx.compose.ui.graphics.Color.Black,
            onSecondaryContainer = androidx.compose.ui.graphics.Color.White,
            outline = androidx.compose.ui.graphics.Color(0xFF999999),
        )
    }
