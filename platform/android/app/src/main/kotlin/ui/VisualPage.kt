package tuneux.android.stage0.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.LifecycleEventObserver
import kotlinx.coroutines.delay
import tuneux.android.stage0.EngineHolder
import tuneux.android.stage0.SettingsStore

private val MATRIX_POOL = listOf(
    "1", "l", "i", "I", "|", "'", ":", ".", "·", "•", "◦", ";", ",", "`", "´", "j",
    "J", "~", "/", "\\", "⁄", "-", "–", "—", "=", "│", "┆", "┊", "¦", "∣", "!", "?",
    "+", "×", "∗", "˖", "˗",
)
private val BLOCK_POOL = listOf("█", "▓", "▒", "░", "▄", "■", "●")
private val ASCII_POOL = listOf("#", "*", "=", "+", "x", "%", "@")
private val STYLE_POOLS = mapOf("matrix" to MATRIX_POOL, "blocks" to BLOCK_POOL, "ascii" to ASCII_POOL)
private val LEVEL_POOL = listOf("░", "▒", "▓", "█", "#", "@", "*", "+")
private val BAND_POOL = listOf("█", "▓", "▒", "░")

@Composable
fun VisualizationPage(modifier: Modifier, onBack: () -> Unit) {
    val snap by EngineHolder.snapshot.collectAsState()
    val currentPath by EngineHolder.currentPath.collectAsState()
    val colorMode by SettingsStore.colorModeFlow.collectAsState()
    val barStyle by SettingsStore.barStyleFlow.collectAsState()
    val drawMode by SettingsStore.drawModeFlow.collectAsState()
    val barColor = MaterialTheme.colorScheme.primary
    val darkTheme = when (colorMode) {
        "light" -> false
        "system" -> androidx.compose.foundation.isSystemInDarkTheme()
        else -> true
    }
    val peakColor = if (darkTheme) {
        androidx.compose.ui.graphics.Color.White
    } else {
        MaterialTheme.colorScheme.tertiary
    }
    val gridColor = MaterialTheme.colorScheme.outline
    val analysisCols = 64
    val peaks = remember { mutableStateOf(FloatArray(analysisCols)) }
    var frameTick by remember { mutableLongStateOf(0L) }
    var lastTickNs by remember { mutableStateOf<Long?>(null) }

    val left = snap?.spectrumLeft ?: emptyList()
    val right = snap?.spectrumRight ?: emptyList()
    val merged = FloatArray(minOf(left.size, right.size)) { i -> (left[i] + right[i]) / 2f }
    val pooled = FloatArray(analysisCols) { i ->
        val start = i * merged.size / analysisCols
        val end = ((i + 1) * merged.size / analysisCols).coerceAtMost(merged.size)
        var value = 0f
        for (j in start until end) value = maxOf(value, merged[j])
        value
    }
    val latestPooled by rememberUpdatedState(pooled)

    val lifecycleOwner = LocalLifecycleOwner.current
    var pageVisible by remember {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            pageVisible = event.targetState.isAtLeast(Lifecycle.State.RESUMED)
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    LaunchedEffect(currentPath) {
        peaks.value = FloatArray(analysisCols)
        frameTick = 0
        lastTickNs = null
    }
    LaunchedEffect(pageVisible) {
        lastTickNs = null
        while (pageVisible) {
            val now = System.nanoTime()
            val dt = lastTickNs?.let { ((now - it) / 1_000_000_000.0).toFloat() } ?: 0f
            lastTickNs = now
            val old = peaks.value
            peaks.value = FloatArray(analysisCols) { i ->
                maxOf(latestPooled[i], old[i] - 0.6f * dt)
            }
            if (EngineHolder.snapshot.value?.playing == true) frameTick++
            delay(100)
        }
    }

    val context = androidx.compose.ui.platform.LocalContext.current
    Column(modifier = modifier.fillMaxSize()) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = {
                val styles = listOf("matrix", "blocks", "ascii")
                val next = styles[(styles.indexOf(barStyle) + 1) % styles.size]
                SettingsStore.setBarStyle(context, next)
            }) {
                Text("· ${barStyle.uppercase()} ·")
            }
            Button(onClick = {
                SettingsStore.setDrawMode(context, if (drawMode == "char") "solid" else "char")
            }) {
                Text(if (drawMode == "char") tr("字符", "Chars") else tr("实心柱", "Solid"))
            }
        }
        val meterHigh = tr("高", "High")
        val meterMid = tr("中", "Mid ")
        val meterLow = tr("低", "Low ")
        Canvas(modifier = Modifier.fillMaxWidth().weight(1f).padding(horizontal = 12.dp, vertical = 8.dp)) {
            val canvas = drawContext.canvas.nativeCanvas
            val paint = android.graphics.Paint(
                android.graphics.Paint.ANTI_ALIAS_FLAG or android.graphics.Paint.SUBPIXEL_TEXT_FLAG,
            ).apply {
                typeface = android.graphics.Typeface.MONOSPACE
                textSize = 14f * density * fontScale
            }
            val lineHeight = 18f * density * fontScale
            val headerLineHeight = 20f * density * fontScale
            val headerHeight = headerLineHeight * 3
            val charWidth = paint.measureText("M").coerceAtLeast(1f)
            val cols = (size.width / charWidth).toInt().coerceIn(1, analysisCols)
            val cellWidth = size.width / cols
            val stylePool = STYLE_POOLS[barStyle] ?: MATRIX_POOL
            var rng = frameTick.toULong()

            fun nextRandom(): ULong {
                rng += 0x9E3779B97F4A7C15uL
                var value = rng
                value = (value xor (value shr 30)) * 0xBF58476D1CE4E5B9uL
                value = (value xor (value shr 27)) * 0x94D049BB133111EBuL
                return value xor (value shr 31)
            }

            fun drawCell(value: String, x: Float, top: Float, color: androidx.compose.ui.graphics.Color) {
                paint.color = color.toArgb()
                canvas.drawText(value, x, top - paint.ascent(), paint)
            }

            fun randomChar(pool: List<String>) = pool[(nextRandom() % pool.size.toULong()).toInt()]

            fun drawMeter(
                label: String,
                rawValue: Float,
                x: Float,
                top: Float,
                width: Float,
                level: Boolean,
            ) {
                val value = rawValue.coerceIn(0f, 1f)
                val labelColor = if (level) barColor else gridColor
                val prefix = if (level) "$label ${(value * 100).toInt()}% " else "$label "
                drawCell(prefix, x, top, labelColor)
                val barX = x + paint.measureText(prefix)
                val meterCols = ((width - (barX - x)) / cellWidth).toInt().coerceAtLeast(1)
                val active = kotlin.math.ceil(value * meterCols).toInt().coerceIn(0, meterCols)
                for (i in 0 until meterCols) {
                    val char = if (i < active) {
                        when {
                            level && barStyle == "matrix" -> randomChar(LEVEL_POOL)
                            !level && barStyle == "matrix" -> BAND_POOL[(i * BAND_POOL.size) / meterCols]
                            else -> randomChar(stylePool)
                        }
                    } else {
                        "·"
                    }
                    drawCell(char, barX + i * cellWidth, top, if (i < active) barColor else gridColor)
                }
            }

            fun bandMax(start: Int, end: Int): Float {
                var value = 0f
                for (i in start until end) value = maxOf(value, pooled[i])
                return value
            }

            val leftWidth = size.width * 0.52f
            val rightX = size.width * 0.58f
            drawMeter(meterHigh, bandMax(analysisCols * 2 / 3, analysisCols), 0f, 0f, leftWidth, false)
            drawMeter(meterMid, bandMax(analysisCols / 3, analysisCols * 2 / 3), 0f, headerLineHeight, leftWidth, false)
            drawMeter(meterLow, bandMax(0, analysisCols / 3), 0f, headerLineHeight * 2, leftWidth, false)
            drawMeter("L", snap?.levelLeft ?: 0f, rightX, 0f, size.width - rightX, true)
            drawMeter("R", snap?.levelRight ?: 0f, rightX, headerLineHeight, size.width - rightX, true)

            val spectrumRows = ((size.height - headerHeight) / lineHeight).toInt().coerceAtLeast(2)
            val spectrumTop = size.height - spectrumRows * lineHeight
            val dataRows = spectrumRows - 1
            val currentPeaks = peaks.value
            if (drawMode == "char") {
                for (row in 0 until dataRows) {
                    val fromBottom = dataRows - row
                    val top = spectrumTop + row * lineHeight
                    for (col in 0 until cols) {
                        val start = col * analysisCols / cols
                        val end = ((col + 1) * analysisCols / cols).coerceAtLeast(start + 1)
                        var value = 0f
                        var peakValue = 0f
                        for (i in start until end) {
                            value = maxOf(value, pooled[i])
                            peakValue = maxOf(peakValue, currentPeaks[i])
                        }
                        val barHeight = kotlin.math.ceil(value.coerceIn(0f, 1f) * dataRows).toInt()
                        val peakHeight = kotlin.math.ceil(peakValue.coerceIn(0f, 1f) * dataRows).toInt()
                        when {
                            peakHeight > 0 && fromBottom == peakHeight ->
                                drawCell(randomChar(stylePool), col * cellWidth, top, peakColor)
                            barHeight > 0 && fromBottom <= barHeight ->
                                drawCell(randomChar(stylePool), col * cellWidth, top, barColor)
                        }
                    }
                }
                val baselineTop = spectrumTop + dataRows * lineHeight
                for (col in 0 until cols) drawCell("─", col * cellWidth, baselineTop, gridColor)
            } else {
                val baselineY = spectrumTop + dataRows * lineHeight
                val fullHeight = (dataRows * lineHeight).coerceAtLeast(1f)
                for (col in 0 until cols) {
                    val start = col * analysisCols / cols
                    val end = ((col + 1) * analysisCols / cols).coerceAtLeast(start + 1)
                    var value = 0f
                    var peakValue = 0f
                    for (i in start until end) {
                        value = maxOf(value, pooled[i])
                        peakValue = maxOf(peakValue, currentPeaks[i])
                    }
                    val x0 = col * cellWidth + 1f
                    val x1 = (col + 1) * cellWidth - 1f
                    val barHeight = value.coerceIn(0f, 1f) * fullHeight
                    val peakHeight = peakValue.coerceIn(0f, 1f) * fullHeight
                    paint.color = barColor.toArgb()
                    canvas.drawRect(x0, baselineY - barHeight, x1, baselineY, paint)
                    if (peakHeight > barHeight) {
                        paint.color = peakColor.toArgb()
                        canvas.drawRect(x0, baselineY - peakHeight, x1, baselineY - barHeight, paint)
                    }
                }
                paint.color = gridColor.toArgb()
                canvas.drawRect(0f, baselineY, size.width, baselineY + 2f, paint)
            }
        }
    }
}
