package tuneux.android.stage0.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.verticalScroll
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

@Composable
fun SettingsPage(
    modifier: Modifier,
    lang: String,
    onLangChange: (String) -> Unit,
    onOpenEffects: () -> Unit,
    sampleDir: File,
    onOpenTree: () -> Unit,
) {
    val context = androidx.compose.ui.platform.LocalContext.current
    var volume by androidx.compose.runtime.remember {
        androidx.compose.runtime.mutableFloatStateOf(SettingsStore.volume(context))
    }
    var rg by androidx.compose.runtime.remember {
        androidx.compose.runtime.mutableStateOf(SettingsStore.replayGain(context))
    }
    var medium by androidx.compose.runtime.remember {
        androidx.compose.runtime.mutableStateOf(SettingsStore.medium(context))
    }
    val zh = lang == "zh"

    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(androidx.compose.foundation.rememberScrollState())
            .padding(16.dp),
    ) {
        Text(if (zh) "设置" else "Settings", style = MaterialTheme.typography.titleLarge)
        Text(if (zh) "播放" else "Playback", style = MaterialTheme.typography.titleSmall)

        Text(if (zh) "音量：${(volume * 100).toInt()}%" else "Volume: ${(volume * 100).toInt()}%")
        Slider(
            value = volume,
            onValueChange = { volume = it },
            onValueChangeFinished = { SettingsStore.setVolume(context, volume) },
        )

        Text(if (zh) "音频" else "Audio", style = MaterialTheme.typography.titleSmall)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(if (zh) "ReplayGain 响度归一" else "ReplayGain")
            androidx.compose.material3.Switch(
                checked = rg,
                onCheckedChange = {
                    rg = it
                    SettingsStore.setReplayGain(context, it)
                },
            )
        }

        Text(if (zh) "介质风格" else "Playback medium")
        Button(
            onClick = {
                val next = when (medium) {
                    "none" -> "tape_classic"
                    "tape_classic" -> "vinyl_standard"
                    else -> "none"
                }
                medium = next
                SettingsStore.setMedium(context, next)
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                when (medium) {
                    "tape_classic" -> if (zh) "磁带·深棕（经典）" else "Tape · Classic"
                    "vinyl_standard" -> if (zh) "黑胶·黑色（标准）" else "Vinyl · Standard"
                    else -> if (zh) "关闭（原始输出）" else "Off (bit-transparent)"
                },
            )
        }

        Text(if (zh) "播放方式" else "Playback mode", style = MaterialTheme.typography.titleSmall)
        Text(if (zh) "随机与循环" else "Shuffle and repeat")
        var shuffle by androidx.compose.runtime.remember {
            androidx.compose.runtime.mutableStateOf(SettingsStore.shuffle(context))
        }
        var repeat by androidx.compose.runtime.remember {
            androidx.compose.runtime.mutableStateOf(SettingsStore.repeat(context))
        }
        Button(
            onClick = {
                val next = !shuffle
                shuffle = next
                SettingsStore.setShuffle(context, next)
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                if (shuffle) {
                    if (zh) "随机：开" else "Shuffle: on"
                } else {
                    if (zh) "随机：关" else "Shuffle: off"
                },
            )
        }
        Button(
            onClick = {
                val next = when (repeat) {
                    "list" -> "single"
                    "single" -> "order"
                    else -> "list"
                }
                repeat = next
                SettingsStore.setRepeat(context, next)
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(
                when (repeat) {
                    "single" -> if (zh) "循环：单曲" else "Repeat: one"
                    "order" -> if (zh) "循环：顺序（末尾停止）" else "Repeat: sequential (stop at end)"
                    else -> if (zh) "循环：列表" else "Repeat: all"
                },
            )
        }

        Text(if (zh) "界面" else "Interface", style = MaterialTheme.typography.titleSmall)
        Text(if (zh) "配色：终端原生 · 经典灰阶" else "Theme: Terminal native · Classic grayscale")
        // 深浅色三选：默认深色（对齐桌面深色终端观感）。
        var colorMode by androidx.compose.runtime.remember {
            androidx.compose.runtime.mutableStateOf(SettingsStore.colorMode(context))
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf(
                "dark" to (if (zh) "深色" else "Dark"),
                "light" to (if (zh) "浅色" else "Light"),
                "system" to (if (zh) "跟随系统" else "System"),
            ).forEach { (mode, label) ->
                Button(onClick = {
                    colorMode = mode
                    SettingsStore.setColorMode(context, mode)
                }) { Text(if (colorMode == mode) "· $label ·" else label) }
            }
        }

        val barStyle by SettingsStore.barStyleFlow.collectAsState()
        val drawMode by SettingsStore.drawModeFlow.collectAsState()
        Button(
            onClick = {
                val styles = listOf("matrix", "blocks", "ascii")
                SettingsStore.setBarStyle(context, styles[(styles.indexOf(barStyle) + 1) % styles.size])
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(if (zh) "频谱字符：${barStyle.uppercase()}" else "Spectrum style: ${barStyle.uppercase()}")
        }
        Button(
            onClick = { SettingsStore.setDrawMode(context, if (drawMode == "char") "solid" else "char") },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(if (drawMode == "char") {
                if (zh) "绘制方式：字符" else "Drawing: characters"
            } else {
                if (zh) "绘制方式：实心柱" else "Drawing: solid bars"
            })
        }

        Text(if (zh) "语言 / Language" else "Language / 语言")
        Button(
            onClick = { onLangChange(if (zh) "en" else "zh") },
            modifier = Modifier.fillMaxWidth(),
        ) { Text(if (zh) "切换到 English" else "切换到中文") }

        Text(if (zh) "音效" else "Effects", style = MaterialTheme.typography.titleSmall)
        Button(
            onClick = onOpenEffects,
            modifier = Modifier.fillMaxWidth(),
        ) { Text(if (zh) "均衡器 / 压缩器" else "Equalizer / Compressor") }

        Text(if (zh) "开发者" else "Developer", style = MaterialTheme.typography.titleSmall)
        Button(onClick = onOpenTree, modifier = Modifier.fillMaxWidth()) {
            Text(if (zh) "SAF 目录导入" else "Import SAF directory")
        }
        Button(
            onClick = {
                val files = sampleDir.listFiles()
                    ?.filter { it.isFile }
                    ?.map { it.absolutePath }
                    ?: emptyList()
                LibraryStore.addItems(context, files)
            },
            modifier = Modifier.fillMaxWidth(),
        ) { Text(if (zh) "从样本目录导入" else "Import sample directory") }
        Button(
            onClick = {
                val dir = File(sampleDir, "plugins").absolutePath
                Thread {
                    val report = EngineHolder.engine?.pluginSmoke(dir)
                    report?.items?.forEach {
                        android.util.Log.i(
                            "tuneux-engine",
                            "plugin ${it.name} loaded=${it.loaded} init=${it.initOk} ${it.detail}",
                        )
                    }
                }.start()
            },
            modifier = Modifier.fillMaxWidth(),
        ) { Text(if (zh) "wasmi 插件验证（结果见 logcat）" else "wasmi plugin smoke test (logcat)") }
    }
}

// 音效面板（EQ 十段 / 压缩器五参数，直写 corex 槽位）。
