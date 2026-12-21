package tuneux.android.stage0.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.horizontalScroll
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

internal val MATRIX_POOL = listOf(
    "1", "l", "i", "I", "|", "'", ":", ".", "·", "•", "◦", ";", ",", "`", "´", "j",
    "J", "~", "/", "\\", "⁄", "-", "–", "—", "=", "│", "┆", "┊", "¦", "∣", "!", "?",
    "+", "×", "∗", "˖", "˗",
)
internal val BLOCK_POOL = listOf("█", "▓", "▒", "░", "▄", "■", "●")
internal val ASCII_POOL = listOf("#", "*", "=", "+", "x", "%", "@")
internal val HANZI_POOL = listOf(
    "音", "声", "波", "频", "人", "生", "得", "意", "须", "尽", "欢", "莫", "使", "金",
    "樽", "空", "对", "月", "天", "生", "我", "材", "必", "有", "用", "千", "金", "散",
    "还", "复", "来",
)
internal val STYLE_POOLS = mapOf(
    "matrix" to MATRIX_POOL,
    "blocks" to BLOCK_POOL,
    "ascii" to ASCII_POOL,
    "hanzi" to HANZI_POOL,
)
internal val LEVEL_POOL = listOf("░", "▒", "▓", "█", "#", "@", "*", "+")
internal val BAND_POOL = listOf("█", "▓", "▒", "░")

@Composable
fun VisualizationPage(modifier: Modifier, onBack: () -> Unit) {
    val snap by EngineHolder.snapshot.collectAsState()
    val currentPath by EngineHolder.currentPath.collectAsState()
    val colorMode by SettingsStore.colorModeFlow.collectAsState()
    val barStyle by SettingsStore.barStyleFlow.collectAsState()
    val drawMode by SettingsStore.drawModeFlow.collectAsState()
    val vuFace by SettingsStore.vuFaceFlow.collectAsState()
    val barColor = MaterialTheme.colorScheme.onSurfaceVariant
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
    var vuLeft by remember { mutableStateOf(0f) }
    var vuRight by remember { mutableStateOf(0f) }
    var vuGhostLeft by remember { mutableStateOf(0f) }
    var vuGhostRight by remember { mutableStateOf(0f) }
    var vuPeakLeft by remember { mutableStateOf(0f) }
    var vuPeakRight by remember { mutableStateOf(0f) }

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
    val latestLevelLeft by rememberUpdatedState(snap?.levelLeft ?: 0f)
    val latestLevelRight by rememberUpdatedState(snap?.levelRight ?: 0f)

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
        vuLeft = 0f
        vuRight = 0f
        vuGhostLeft = 0f
        vuGhostRight = 0f
        vuPeakLeft = 0f
        vuPeakRight = 0f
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
            vuLeft = smoothLevel(vuLeft, latestLevelLeft, dt)
            vuRight = smoothLevel(vuRight, latestLevelRight, dt)
            if (latestLevelLeft.isFinite()) vuPeakLeft = maxOf(vuPeakLeft, latestLevelLeft)
            if (latestLevelRight.isFinite()) vuPeakRight = maxOf(vuPeakRight, latestLevelRight)
            val ghostFactor = if (dt.isFinite() && dt > 0f) (1f - kotlin.math.exp(-dt / 0.65f)).coerceIn(0f, 1f) else 0f
            vuGhostLeft += (vuLeft - vuGhostLeft) * ghostFactor
            vuGhostRight += (vuRight - vuGhostRight) * ghostFactor
            if (EngineHolder.snapshot.value?.playing == true) frameTick++
            delay(100)
        }
    }

    val context = androidx.compose.ui.platform.LocalContext.current
    var viewMode by androidx.compose.runtime.saveable.rememberSaveable {
        mutableStateOf("spectrum")
    }
    Column(modifier = modifier.fillMaxSize()) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.horizontalScroll(androidx.compose.foundation.rememberScrollState()),
        ) {
            Button(onClick = {
                viewMode = when (viewMode) {
                    "spectrum" -> "waveform"
                    "waveform" -> "vu"
                    "vu" -> "meter"
                    else -> "spectrum"
                }
            }) {
                Text(
                    when (viewMode) {
                        "spectrum" -> tr("频谱", "Spectrum")
                        "waveform" -> tr("波形", "Waveform")
                        "vu" -> tr("VU 表", "VU")
                        else -> tr("测量", "Meter")
                    },
                )
            }
            if (viewMode == "spectrum") {
                Button(onClick = {
                    val styles = listOf("matrix", "blocks", "ascii", "hanzi")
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
            if (viewMode == "vu") {
                Button(onClick = {
                    val faces = listOf("auto", "warm", "precision", "amber")
                    val next = faces[(faces.indexOf(vuFace) + 1) % faces.size]
                    SettingsStore.setVuFace(context, next)
                }) {
                    val label = when (vuFace) {
                        "warm" -> tr("暖黄", "Warm")
                        "precision" -> tr("瓷白", "Porcelain")
                        "amber" -> tr("琥珀", "Amber")
                        else -> tr("自动", "Auto")
                    }
                    Text("· $label ·")
                }
            }
        }
        if (viewMode == "waveform") {
            PcmWaveform(
                left = snap?.waveformLeft ?: emptyList(),
                right = snap?.waveformRight ?: emptyList(),
                lineColor = barColor,
                gridColor = gridColor,
                modifier = Modifier.fillMaxWidth().weight(1f).padding(horizontal = 12.dp, vertical = 8.dp),
            )
            return@Column
        }
        if (viewMode == "vu") {
            VuMetersView(
                left = vuLeft,
                right = vuRight,
                ghostLeft = vuGhostLeft,
                ghostRight = vuGhostRight,
                peakLeft = vuPeakLeft,
                peakRight = vuPeakRight,
                face = if (vuFace == "auto") {
                    if (darkTheme) "lcd" else "analog"
                } else {
                    vuFace
                },
                lineColor = barColor,
                gridColor = gridColor,
                modifier = Modifier.fillMaxWidth().weight(1f).padding(horizontal = 12.dp, vertical = 8.dp),
            )
            return@Column
        }
        if (viewMode == "meter") {
            val meterReference by SettingsStore.meterReferenceDbFlow.collectAsState()
            MeasurementPage(
                snapshot = snap,
                referenceDb = meterReference,
                onReferenceChange = {
                    SettingsStore.setMeterReferenceDb(context, if (meterReference == -18) -20 else -18)
                },
                modifier = Modifier.fillMaxWidth().weight(1f),
            )
            return@Column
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
            val charWidth = paint.measureText(if (barStyle == "hanzi") "音" else "M").coerceAtLeast(1f)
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
                val baselineChar = if (barStyle == "hanzi") "──" else "─"
                for (col in 0 until cols) drawCell(baselineChar, col * cellWidth, baselineTop, gridColor)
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


internal fun smoothLevel(old: Float, target: Float, dt: Float): Float {
    if (!target.isFinite() || !dt.isFinite() || dt <= 0f) return old
    val clamped = target.coerceIn(0f, 1f)
    val tau = if (clamped > old) 0.30f else 0.60f
    val factor = (1f - kotlin.math.exp(-dt / tau)).coerceIn(0f, 1f)
    return old + (clamped - old) * factor
}

private fun levelDb(value: Float): Float {
    if (!value.isFinite() || value <= 0.0001f) return -20f
    return (20f * kotlin.math.log10(value)).coerceIn(-20f, 3f)
}

@Composable
internal fun PcmWaveform(
    left: List<Float>,
    right: List<Float>,
    lineColor: androidx.compose.ui.graphics.Color,
    gridColor: androidx.compose.ui.graphics.Color,
    modifier: Modifier,
) {
    val autoLabel = tr("自动增益", "Auto")
    Canvas(modifier = modifier) {
        val canvas = drawContext.canvas.nativeCanvas
        val wavePaint = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
            style = android.graphics.Paint.Style.STROKE
            strokeWidth = 1.5f * density
            strokeCap = android.graphics.Paint.Cap.ROUND
            color = lineColor.toArgb()
        }
        val gridPaint = android.graphics.Paint().apply {
            style = android.graphics.Paint.Style.STROKE
            strokeWidth = density
            color = gridColor.toArgb()
        }
        val textPaint = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
            textSize = 14f * density * fontScale
            color = lineColor.toArgb()
        }

        fun peak(samples: List<Float>): Float =
            samples.maxOfOrNull { if (it.isFinite()) kotlin.math.abs(it) else 0f } ?: 0f
        val peak = maxOf(peak(left), peak(right))
        val displayGain = if (peak > 0.0001f) minOf(0.85f / peak, 100f) else 1f
        if (displayGain > 1.01f) {
            textPaint.textAlign = android.graphics.Paint.Align.RIGHT
            canvas.drawText(autoLabel, size.width, textPaint.textSize, textPaint)
            textPaint.textAlign = android.graphics.Paint.Align.LEFT
        }

        fun drawChannel(samples: List<Float>, top: Float, height: Float, label: String) {
            val centerY = top + height / 2f
            val amplitude = height * 0.42f
            canvas.drawText(label, 0f, top + textPaint.textSize, textPaint)
            canvas.drawLine(0f, centerY, size.width, centerY, gridPaint)
            if (samples.isEmpty()) return
            val path = android.graphics.Path()
            samples.forEachIndexed { index, sample ->
                val x = if (samples.size == 1) 0f else index * size.width / (samples.size - 1)
                val value = if (sample.isFinite()) (sample * displayGain).coerceIn(-1f, 1f) else 0f
                val y = centerY - value * amplitude
                if (index == 0) path.moveTo(x, y) else path.lineTo(x, y)
            }
            canvas.drawPath(path, wavePaint)
        }

        val half = size.height / 2f
        drawChannel(left, 0f, half, "L")
        drawChannel(right, half, size.height - half, "R")
    }
}

@Composable
internal fun VuMetersView(
    left: Float,
    right: Float,
    ghostLeft: Float,
    ghostRight: Float,
    peakLeft: Float,
    peakRight: Float,
    face: String,
    lineColor: androidx.compose.ui.graphics.Color,
    gridColor: androidx.compose.ui.graphics.Color,
    modifier: Modifier,
) {
    androidx.compose.foundation.layout.BoxWithConstraints(modifier = modifier) {
        if (maxWidth > maxHeight) {
            Row(
                modifier = Modifier.fillMaxSize(),
                horizontalArrangement = Arrangement.spacedBy(32.dp),
            ) {
                VuGauge("L", left, ghostLeft, peakLeft, face, lineColor, gridColor, Modifier.weight(1f).fillMaxSize())
                VuGauge("R", right, ghostRight, peakRight, face, lineColor, gridColor, Modifier.weight(1f).fillMaxSize())
            }
        } else {
            Column(modifier = Modifier.fillMaxSize()) {
                VuGauge("L", left, ghostLeft, peakLeft, face, lineColor, gridColor, Modifier.fillMaxWidth().weight(1f))
                VuGauge("R", right, ghostRight, peakRight, face, lineColor, gridColor, Modifier.fillMaxWidth().weight(1f))
            }
        }
    }
}

@Composable
private fun VuGauge(
    label: String,
    value: Float,
    ghostValue: Float,
    peakValue: Float,
    face: String,
    lineColor: androidx.compose.ui.graphics.Color,
    gridColor: androidx.compose.ui.graphics.Color,
    modifier: Modifier,
) {
    if (face != "analog" && face != "lcd") {
        VuMechanicalGauge(face, label, value, peakValue, modifier)
        return
    }
    val lcd = face == "lcd"
    val panelColor = MaterialTheme.colorScheme.surfaceVariant
    val alertColor = MaterialTheme.colorScheme.tertiary
    Canvas(modifier = modifier) {
        val canvas = drawContext.canvas.nativeCanvas
        val centerX = size.width / 2f
        val centerY = size.height * 0.82f
        val radius = minOf(size.width * 0.42f, size.height * 0.65f)
        val frameFill = android.graphics.Paint().apply {
            color = panelColor.toArgb()
        }
        val arcPaint = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
            style = android.graphics.Paint.Style.STROKE
            strokeWidth = 1.5f * density
            color = gridColor.toArgb()
        }
        val alertPaint = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
            style = android.graphics.Paint.Style.STROKE
            strokeWidth = 2f * density
            color = alertColor.toArgb()
        }
        val needlePaint = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
            style = android.graphics.Paint.Style.STROKE
            strokeWidth = 2.2f * density
            strokeCap = android.graphics.Paint.Cap.ROUND
            color = lineColor.toArgb()
        }
        val textPaint = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
            textSize = 11f * density * fontScale
            color = gridColor.toArgb()
            textAlign = android.graphics.Paint.Align.CENTER
        }
        canvas.drawRoundRect(0f, 0f, size.width, size.height, 6f * density, 6f * density, frameFill)
        canvas.drawRoundRect(0f, 0f, size.width, size.height, 6f * density, 6f * density, arcPaint)

        fun angleFor(db: Float): Double =
            Math.toRadians((220f + ((db + 20f) / 23f).coerceIn(0f, 1f) * 100f).toDouble())
        fun xAt(angle: Double, scale: Float): Float =
            centerX + kotlin.math.cos(angle).toFloat() * radius * scale
        fun yAt(angle: Double, scale: Float): Float =
            centerY + kotlin.math.sin(angle).toFloat() * radius * scale
        fun tick(db: Float, from: Float, to: Float, paint: android.graphics.Paint) {
            val angle = angleFor(db)
            canvas.drawLine(xAt(angle, from), yAt(angle, from), xAt(angle, to), yAt(angle, to), paint)
        }

        val bounds = android.graphics.RectF(
            centerX - radius,
            centerY - radius,
            centerX + radius,
            centerY + radius,
        )
        canvas.drawArc(bounds, 220f, 100f, false, arcPaint)
        canvas.drawArc(bounds, 220f + 2000f / 23f, 300f / 23f, false, alertPaint)

        listOf(-20f, -17.5f, -15f, -12.5f, -10f, -7.5f, -5f, -2.5f, 0f, 1f, 2f, 3f).forEach { db ->
            val major = db == -20f || db == -15f || db == -10f || db == -5f || db == 0f || db == 3f
            tick(db, if (major) 0.82f else 0.88f, 0.96f, if (major) needlePaint else arcPaint)
            if (major) {
                val angle = angleFor(db)
                val text = if (db > 0f) "+${db.toInt()}" else "${db.toInt()}"
                canvas.drawText(
                    text,
                    xAt(angle, 1.08f),
                    yAt(angle, 1.08f) + textPaint.textSize / 3f,
                    textPaint,
                )
            }
        }

        canvas.drawText("VU", centerX, centerY - radius * 0.42f, textPaint)
        val db = levelDb(value)
        val angle = angleFor(db)
        if (lcd && ghostValue.isFinite() && kotlin.math.abs(ghostValue - value) > 0.0001f) {
            val ghostAngle = angleFor(levelDb(ghostValue))
            val ghostPaint = android.graphics.Paint(needlePaint).apply {
                color = lineColor.copy(alpha = 0.18f).toArgb()
                strokeWidth = 1.4f * density
            }
            canvas.drawLine(
                xAt(ghostAngle, -0.16f),
                yAt(ghostAngle, -0.16f),
                xAt(ghostAngle, 0.86f),
                yAt(ghostAngle, 0.86f),
                ghostPaint,
            )
        }
        if (lcd) {
            for (index in 0..11) {
                val from = -0.16f + index * 1.02f / 12f
                canvas.drawLine(
                    xAt(angle, from),
                    yAt(angle, from),
                    xAt(angle, from + 0.065f),
                    yAt(angle, from + 0.065f),
                    needlePaint,
                )
            }
            canvas.drawRect(
                centerX - 5f * density,
                centerY - 5f * density,
                centerX + 5f * density,
                centerY + 5f * density,
                needlePaint,
            )
            canvas.drawRect(
                centerX - 2f * density,
                centerY - 2f * density,
                centerX + 2f * density,
                centerY + 2f * density,
                frameFill,
            )
        } else {
            canvas.drawLine(
                xAt(angle, -0.16f),
                yAt(angle, -0.16f),
                xAt(angle, 0.86f),
                yAt(angle, 0.86f),
                needlePaint,
            )
            canvas.drawCircle(centerX, centerY, 5f * density, needlePaint)
            canvas.drawCircle(centerX, centerY, 2f * density, frameFill)
        }

        textPaint.color = lineColor.toArgb()
        textPaint.textAlign = android.graphics.Paint.Align.LEFT
        canvas.drawText(label, 0f, textPaint.textSize, textPaint)
        textPaint.textAlign = android.graphics.Paint.Align.RIGHT
        val dbText = if (value <= 0.0001f) "-∞" else "%+.1f dB".format(db)
        canvas.drawText(dbText, size.width, textPaint.textSize, textPaint)
    }
}
