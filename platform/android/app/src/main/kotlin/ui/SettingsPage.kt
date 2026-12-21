package tuneux.android.stage0.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.rememberScrollState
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

        // 已连接输出设备列表（AudioManager 实时枚举与热插拔监听）与系统音频输出设置入口。
        var outputDevices by remember { mutableStateOf(queryOutputDevices(context, zh)) }
        LaunchedEffect(zh) {
            outputDevices = queryOutputDevices(context, zh)
        }
        DisposableEffect(context, zh) {
            val manager = context.getSystemService(android.media.AudioManager::class.java)
            val callback = object : android.media.AudioDeviceCallback() {
                override fun onAudioDevicesAdded(addedDevices: Array<out android.media.AudioDeviceInfo>?) {
                    outputDevices = queryOutputDevices(context, zh)
                }

                override fun onAudioDevicesRemoved(removedDevices: Array<out android.media.AudioDeviceInfo>?) {
                    outputDevices = queryOutputDevices(context, zh)
                }
            }
            manager?.registerAudioDeviceCallback(callback, null)
            onDispose { manager?.unregisterAudioDeviceCallback(callback) }
        }
        Text(
            if (zh) "输出设备（由系统音频路由管理）" else "Output devices (managed by system audio routing)",
            style = MaterialTheme.typography.bodyMedium,
        )
        if (outputDevices.isEmpty()) {
            Text(
                if (zh) "未检测到可用输出设备" else "No output devices detected",
                style = MaterialTheme.typography.bodySmall,
            )
        } else {
            outputDevices.forEach { line ->
                Text("• $line", style = MaterialTheme.typography.bodySmall)
            }
        }
        Button(
            onClick = { openSystemAudioOutputSettings(context) },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(if (zh) "系统音频输出设置" else "System audio output settings")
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
                val styles = listOf("matrix", "blocks", "ascii", "hanzi")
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

        Text(if (zh) "关于与许可" else "About and licenses", style = MaterialTheme.typography.titleSmall)
        var ffmpegLicense by remember { mutableStateOf<String?>(null) }
        Button(
            onClick = {
                ffmpegLicense = runCatching {
                    fun asset(name: String) = context.assets.open(name).bufferedReader().use { it.readText() }
                    listOf(
                        "ffmpeg/NOTICE.txt",
                        "ffmpeg/VERSIONS.txt",
                        "ffmpeg/licenses/COPYING.LGPLv2.1",
                        "ffmpeg/licenses/COPYING.GPLv2",
                    )
                        .joinToString("\n\n") { asset(it) }
                }.getOrElse { it.message ?: "FFmpeg license unavailable" }
            },
            modifier = Modifier.fillMaxWidth(),
        ) { Text(if (zh) "FFmpeg 开源许可（LGPL）" else "FFmpeg open-source license (LGPL)") }
        ffmpegLicense?.let { text ->
            AlertDialog(
                onDismissRequest = { ffmpegLicense = null },
                confirmButton = {
                    TextButton(onClick = { ffmpegLicense = null }) {
                        Text(if (zh) "关闭" else "Close")
                    }
                },
                title = { Text(if (zh) "FFmpeg 开源许可" else "FFmpeg open-source license") },
                text = {
                    Column(modifier = Modifier.verticalScroll(rememberScrollState())) {
                        Text(text, style = MaterialTheme.typography.bodySmall)
                    }
                },
            )
        }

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

private fun queryOutputDevices(context: android.content.Context, zh: Boolean): List<String> {
    val manager = context.getSystemService(android.media.AudioManager::class.java) ?: return emptyList()
    val devices = manager.getDevices(android.media.AudioManager.GET_DEVICES_OUTPUTS)
    return devices.mapNotNull { info ->
        val kind = outputDeviceKind(info.type, zh) ?: return@mapNotNull null
        val name = info.productName?.toString()?.trim().orEmpty()
        val rates = info.sampleRates
            .filter { it > 0 }
            .sorted()
            .takeLast(3)
            .joinToString("/") { "${it / 1000}k" }
        buildString {
            append(kind)
            if (name.isNotEmpty()) append(" · ").append(name)
            if (rates.isNotEmpty()) append(" (").append(rates).append(" Hz)")
        }
    }.distinct()
}

private fun outputDeviceKind(type: Int, zh: Boolean): String? = when (type) {
    android.media.AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> if (zh) "内置扬声器" else "Built-in speaker"
    android.media.AudioDeviceInfo.TYPE_WIRED_HEADSET -> if (zh) "有线耳麦" else "Wired headset"
    android.media.AudioDeviceInfo.TYPE_WIRED_HEADPHONES -> if (zh) "有线耳机" else "Wired headphones"
    android.media.AudioDeviceInfo.TYPE_BLUETOOTH_A2DP -> if (zh) "蓝牙音频 (A2DP)" else "Bluetooth A2DP"
    android.media.AudioDeviceInfo.TYPE_USB_DEVICE -> if (zh) "USB 音频设备" else "USB audio device"
    android.media.AudioDeviceInfo.TYPE_USB_ACCESSORY -> if (zh) "USB 音频配件" else "USB accessory"
    android.media.AudioDeviceInfo.TYPE_USB_HEADSET -> if (zh) "USB 耳机" else "USB headset"
    android.media.AudioDeviceInfo.TYPE_HDMI,
    android.media.AudioDeviceInfo.TYPE_HDMI_ARC,
    -> if (zh) "HDMI 输出" else "HDMI output"
    android.media.AudioDeviceInfo.TYPE_LINE_ANALOG,
    android.media.AudioDeviceInfo.TYPE_LINE_DIGITAL,
    android.media.AudioDeviceInfo.TYPE_AUX_LINE,
    -> if (zh) "线路输出" else "Line output"
    android.media.AudioDeviceInfo.TYPE_HEARING_AID -> if (zh) "助听设备" else "Hearing aid"
    else -> if (android.os.Build.VERSION.SDK_INT >= 31 &&
        (type == android.media.AudioDeviceInfo.TYPE_BLE_HEADSET ||
            type == android.media.AudioDeviceInfo.TYPE_BLE_SPEAKER)
    ) {
        if (zh) "低功耗蓝牙音频" else "BLE Audio"
    } else {
        null
    }
}

private fun openSystemAudioOutputSettings(context: android.content.Context) {
    val intent = android.content.Intent(android.provider.Settings.ACTION_SOUND_SETTINGS)
        .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
    runCatching { context.startActivity(intent) }
}
