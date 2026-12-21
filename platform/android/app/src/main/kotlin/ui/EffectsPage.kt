package tuneux.android.stage0.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import tuneux.android.stage0.EffectsStore
import tuneux.android.stage0.EngineHolder

// 音效面板（EQ 十段 / 压缩器五参数，直写 corex 槽位并跨进程持久化）。
@Composable
fun EffectsPage(modifier: Modifier) {
    val context = androidx.compose.ui.platform.LocalContext.current
    LaunchedEffect(Unit) {
        EffectsStore.load(context)
    }
    val state by EffectsStore.state.collectAsState()
    var tab by remember { mutableIntStateOf(0) }
    var saveDialogOpen by remember { mutableStateOf(false) }
    var presetInput by remember { mutableStateOf("") }
    var presetError by remember { mutableStateOf<String?>(null) }
    val snapshot by EngineHolder.snapshot.collectAsState()
    val freqs = remember { EffectsStore.eqFreqs() }
    val activePreset = state.presets.firstOrNull { it.name == state.activePresetName }
        ?: state.presets.first()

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
        val presetLabel = tr(activePreset.name, activePreset.englishName)
        if (state.dirty) {
            Text(
                tr("有未保存修改（基于：$presetLabel）", "Unsaved changes (based on: $presetLabel)"),
                color = MaterialTheme.colorScheme.tertiary,
                style = MaterialTheme.typography.bodySmall,
            )
        } else {
            Text(
                tr("预设：$presetLabel", "Preset: $presetLabel"),
                style = MaterialTheme.typography.bodySmall,
            )
        }
        Row(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.padding(vertical = 4.dp),
        ) {
            Button(onClick = { EffectsStore.cyclePreset(context) }) {
                Text(tr("切换预设", "Next preset"))
            }
            Button(onClick = {
                presetInput = if (activePreset.builtIn) "" else activePreset.name
                presetError = null
                saveDialogOpen = true
            }) {
                Text(tr("保存预设", "Save preset"))
            }
            if (!activePreset.builtIn) {
                OutlinedButton(onClick = { EffectsStore.deleteCustomPreset(activePreset.name, context) }) {
                    Text(tr("删除预设", "Delete"))
                }
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = { EffectsStore.boostBands(0..2, 2f, context) }) {
                Text(tr("低音+", "Bass+"))
            }
            Button(onClick = { EffectsStore.boostBands(7..9, 2f, context) }) {
                Text(tr("高音+", "Treble+"))
            }
            Button(onClick = {
                tab = 1
                EffectsStore.applyLimiter(context)
            }) {
                Text(tr("限幅", "Limiter"))
            }
        }
        if (tab == 0) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(tr("启用 EQ", "Enable EQ"))
                Switch(
                    checked = state.eqOn,
                    onCheckedChange = { EffectsStore.setEqEnabled(it, context) },
                )
            }
            LazyColumn {
                items(freqs.size, key = { band -> "${state.revision}-$band" }) { band ->
                    val gain = state.eqGains.getOrElse(band) { 0f }
                    Text("${freqs[band].toInt()} Hz：${"%.1f".format(gain)} dB")
                    Slider(
                        value = gain,
                        onValueChange = { EffectsStore.setEqGain(band, it, persist = false, context = context) },
                        onValueChangeFinished = { EffectsStore.persistCurrent(context) },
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
                val value: Float,
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(tr("启用压缩器", "Enable compressor"))
                Switch(
                    checked = state.compOn,
                    onCheckedChange = { EffectsStore.setCompEnabled(it, context) },
                )
            }
            // 范围与 corex compressor.rs 的公开常量一致；数值与持久化状态同步。
            val params = listOf(
                CompParam("threshold", tr("阈值 dB", "Threshold dB"), -60f, 0f, state.threshold),
                CompParam("ratio", tr("压缩比", "Ratio"), 1f, 20f, state.ratio),
                CompParam("attack_ms", tr("启动 ms", "Attack ms"), 0.1f, 1000f, state.attackMs),
                CompParam("release_ms", tr("释放 ms", "Release ms"), 1f, 5000f, state.releaseMs),
                CompParam("makeup", tr("补偿 dB", "Makeup dB"), -20f, 20f, state.makeup),
            )
            LazyColumn {
                items(
                    params.size,
                    key = { index -> "${params[index].name}:${state.revision}" },
                ) { index ->
                    val param = params[index]
                    Text("${param.label}：${"%.1f".format(param.value)}")
                    Slider(
                        value = param.value,
                        onValueChange = {
                            EffectsStore.setCompParam(param.name, it, persist = false, context = context)
                        },
                        onValueChangeFinished = { EffectsStore.persistCurrent(context) },
                        valueRange = param.min..param.max,
                    )
                }
            }
        }
    }

    if (saveDialogOpen) {
        val emptyNameMsg = tr("请输入预设名称", "Enter a preset name")
        val builtInConflictMsg = tr("不能覆盖内置预设名", "Cannot overwrite a built-in preset")
        AlertDialog(
            onDismissRequest = { saveDialogOpen = false },
            title = { Text(tr("保存音效预设", "Save effect preset")) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = presetInput,
                        onValueChange = {
                            presetInput = it
                            presetError = null
                        },
                        singleLine = true,
                        label = { Text(tr("预设名称", "Preset name")) },
                    )
                    presetError?.let {
                        Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    val trimmed = presetInput.trim()
                    if (trimmed.isEmpty()) {
                        presetError = emptyNameMsg
                    } else if (!EffectsStore.saveCustomPreset(trimmed, context)) {
                        presetError = builtInConflictMsg
                    } else {
                        saveDialogOpen = false
                    }
                }) {
                    Text(tr("保存", "Save"))
                }
            },
            dismissButton = {
                TextButton(onClick = { saveDialogOpen = false }) {
                    Text(tr("取消", "Cancel"))
                }
            },
        )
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
