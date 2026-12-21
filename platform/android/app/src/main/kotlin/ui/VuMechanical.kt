package tuneux.android.stage0.ui

import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.Typeface
import androidx.compose.foundation.Canvas
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.nativeCanvas
import java.util.Locale

private data class MechanicalStyle(
    val top: Int,
    val bottom: Int,
    val ink: Int,
    val muted: Int,
    val alert: Int,
    val metal: Int,
)

private fun mechanicalStyle(face: String): MechanicalStyle = when (face) {
    "precision" -> MechanicalStyle(
        Color.rgb(247, 246, 238),
        Color.rgb(205, 207, 197),
        Color.rgb(35, 37, 33),
        Color.rgb(105, 107, 98),
        Color.rgb(191, 52, 55),
        Color.rgb(133, 137, 132),
    )
    "amber" -> MechanicalStyle(
        Color.rgb(103, 83, 38),
        Color.rgb(48, 37, 15),
        Color.rgb(31, 24, 12),
        Color.rgb(72, 55, 24),
        Color.rgb(158, 45, 35),
        Color.rgb(99, 90, 69),
    )
    else -> MechanicalStyle(
        Color.rgb(229, 220, 172),
        Color.rgb(190, 174, 107),
        Color.rgb(39, 37, 25),
        Color.rgb(83, 75, 44),
        Color.rgb(195, 48, 40),
        Color.rgb(135, 132, 108),
    )
}

private fun mechanicalMaxDb(face: String) = if (face == "precision") 3f else 5f

private fun mechanicalDb(value: Float, maxDb: Float): Float {
    if (!value.isFinite() || value <= 0.0001f) return -20f
    return (20f * kotlin.math.log10(value)).coerceIn(-20f, maxDb)
}

private fun mechanicalAngle(db: Float, maxDb: Float): Double =
    Math.toRadians((220f + ((db + 20f) / (maxDb + 20f)).coerceIn(0f, 1f) * 100f).toDouble())

private fun fillPaint(color: Int, shader: Shader? = null) = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    this.color = color
    this.shader = shader
}

private fun frame(canvas: Canvas, width: Float, height: Float, face: String, style: MechanicalStyle): RectF {
    val base = minOf(width / 520f, height / 320f).coerceAtLeast(0.3f)
    val outer = RectF(2f * base, 2f * base, width - 2f * base, height - 2f * base)
    fun round(rect: RectF, radius: Float, color: Int) {
        canvas.drawRoundRect(rect, radius * base, radius * base, fillPaint(color))
    }
    when (face) {
        "precision" -> {
            round(outer, 7f, style.ink)
            round(RectF(outer).apply { inset(3f * base, 3f * base) }, 5f, style.metal)
            round(RectF(outer).apply { inset(6f * base, 6f * base) }, 3f, style.ink)
        }
        "amber" -> {
            round(outer, 4f, Color.rgb(19, 16, 11))
            val border = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                this.style = Paint.Style.STROKE
                strokeWidth = 2f * base
                color = style.metal
            }
            canvas.drawRoundRect(outer, 4f * base, 4f * base, border)
            round(RectF(outer).apply { inset(5f * base, 5f * base) }, 2f, style.ink)
        }
        else -> {
            round(outer, 8f, style.ink)
            round(RectF(outer).apply { inset(4f * base, 4f * base) }, 5f, style.metal)
            round(RectF(outer).apply { inset(8f * base, 8f * base) }, 3f, style.ink)
        }
    }
    val inset = (if (face == "precision" || face == "amber") 10f else 13f) * base
    val inner = RectF(outer).apply { inset(inset, inset) }
    val gradient = LinearGradient(0f, inner.top, 0f, inner.bottom, style.top, style.bottom, Shader.TileMode.CLAMP)
    canvas.drawRect(inner, fillPaint(style.top, gradient))
    if (face == "amber") {
        val glow = RadialGradient(
            inner.centerX(),
            inner.bottom + inner.height() * 0.08f,
            inner.height() * 1.15f,
            Color.argb(220, 238, 205, 120),
            Color.argb(0, 238, 205, 120),
            Shader.TileMode.CLAMP,
        )
        canvas.drawRect(inner, fillPaint(Color.WHITE, glow))
    }
    val border = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        this.style = Paint.Style.STROKE
        strokeWidth = base
        color = style.muted
    }
    canvas.drawRect(inner, border)
    return inner
}

@Composable
fun VuMechanicalGauge(
    face: String,
    label: String,
    value: Float,
    peakValue: Float,
    modifier: Modifier = Modifier,
) {
    val style = mechanicalStyle(face)
    Canvas(modifier = modifier) {
        val canvas = drawContext.canvas.nativeCanvas
        val inner = frame(canvas, size.width, size.height, face, style)
        if (inner.width() < 80f || inner.height() < 60f) return@Canvas
        val unit = minOf(inner.width() / 520f, inner.height() / 320f).coerceAtLeast(0.3f)
        val centerX = inner.centerX()
        val centerY = inner.bottom - 8f * unit
        val radius = minOf(inner.width() * 0.38f, inner.height() * 0.69f)
        val maxDb = mechanicalMaxDb(face)
        val bounds = RectF(centerX - radius, centerY - radius, centerX + radius, centerY + radius)
        val linePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            this.style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
        }
        val textPaint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG).apply {
            typeface = Typeface.create(Typeface.SANS_SERIF, Typeface.NORMAL)
            textAlign = Paint.Align.CENTER
        }
        fun xAt(angle: Double, scale: Float) = centerX + kotlin.math.cos(angle).toFloat() * radius * scale
        fun yAt(angle: Double, scale: Float) = centerY + kotlin.math.sin(angle).toFloat() * radius * scale
        fun line(x0: Float, y0: Float, x1: Float, y1: Float, color: Int, width: Float) {
            linePaint.color = color
            linePaint.strokeWidth = width
            canvas.drawLine(x0, y0, x1, y1, linePaint)
        }
        fun arc(start: Float, sweep: Float, color: Int, width: Float) {
            linePaint.color = color
            linePaint.strokeWidth = width
            canvas.drawArc(bounds, start, sweep, false, linePaint)
        }
        fun text(text: String, x: Float, y: Float, sizePx: Float, color: Int, align: Paint.Align = Paint.Align.CENTER, centered: Boolean = true) {
            textPaint.textSize = sizePx
            textPaint.color = color
            textPaint.textAlign = align
            val baseline = if (centered) y - (textPaint.ascent() + textPaint.descent()) / 2f else y + textPaint.textSize
            canvas.drawText(text, x, baseline, textPaint)
        }
        fun tick(db: Float, from: Float, to: Float, color: Int, width: Float) {
            val angle = mechanicalAngle(db, maxDb)
            line(xAt(angle, from), yAt(angle, from), xAt(angle, to), yAt(angle, to), color, width)
        }

        val darkWidth = if (face == "precision") 1.4f * unit else radius * 0.045f
        arc(220f, 2000f / (maxDb + 20f), style.ink, darkWidth)
        arc(220f + 2000f / (maxDb + 20f), maxDb * 100f / (maxDb + 20f), style.alert, if (face == "precision") radius * 0.07f else darkWidth)
        val ticks = if (face == "precision") {
            listOf(-20f, -10f, -7f, -5f, -3f, -2f, -1f, 0f, 1f, 2f, 3f)
        } else {
            listOf(-20f, -10f, -7f, -5f, -3f, -1f, 0f, 3f, 5f)
        }
        ticks.forEach { db ->
            val major = db == -20f || db == -10f || db == -5f || db == 0f || db == maxDb
            val color = if (db > 0f) style.alert else style.ink
            tick(db, if (face == "precision" || major) 0.87f else 0.91f, 1.07f, color, if (major) 1.8f * unit else 1.2f * unit)
            val angle = mechanicalAngle(db, maxDb)
            val labelText = if (db > 0f) "+${db.toInt()}" else "${db.toInt()}"
            text(labelText, xAt(angle, 1.23f), yAt(angle, 1.23f), (if (face == "precision") 12f else 14f) * unit, color)
        }

        if (face == "precision") {
            listOf(0, 20, 40, 60, 80, 100).forEach { percent ->
                val db = -20f + percent * 0.2f
                val angle = mechanicalAngle(db, maxDb)
                text(percent.toString(), xAt(angle, 0.77f), yAt(angle, 0.77f), 10f * unit, style.muted)
            }
        } else {
            listOf(Triple(-10f, "0", 0.69f), Triple(-7f, "30", 0.69f), Triple(-5f, "50", 0.69f), Triple(-3f, "70", 0.69f), Triple(0f, "100", 0.69f)).forEach { (db, label, scale) ->
                val angle = mechanicalAngle(db, maxDb)
                canvas.drawCircle(xAt(angle, 0.82f), yAt(angle, 0.82f), 2.2f * unit, fillPaint(style.ink))
                text(label, xAt(angle, scale), yAt(angle, scale), 13f * unit, style.ink)
            }
            val low = mechanicalAngle(-20f, maxDb)
            val high = mechanicalAngle(maxDb, maxDb)
            text("%", xAt(low, 0.62f), yAt(low, 0.62f), 13f * unit, style.ink)
            text("−", xAt(low, 1.12f), yAt(low, 1.12f), 20f * unit, style.ink)
            text("+", xAt(high, 1.12f), yAt(high, 1.12f), 20f * unit, style.alert)
            val zero = mechanicalAngle(0f, maxDb)
            canvas.drawCircle(xAt(zero, 0.65f), yAt(zero, 0.65f), 5f * unit, fillPaint(style.alert))
        }

        textPaint.typeface = Typeface.create(Typeface.SANS_SERIF, Typeface.BOLD)
        text("VU", centerX, centerY - radius * 0.38f, 42f * unit, style.ink)
        textPaint.typeface = Typeface.create(Typeface.SANS_SERIF, Typeface.NORMAL)
        val currentAngle = mechanicalAngle(mechanicalDb(value, maxDb), maxDb)
        if (face == "precision") {
            val peakAngle = mechanicalAngle(mechanicalDb(peakValue, maxDb), maxDb)
            line(xAt(peakAngle, -0.02f), yAt(peakAngle, -0.02f), xAt(peakAngle, 0.96f), yAt(peakAngle, 0.96f), Color.argb(105, Color.red(style.alert), Color.green(style.alert), Color.blue(style.alert)), unit)
        } else {
            line(xAt(currentAngle, -0.02f) + 1.2f * unit, yAt(currentAngle, -0.02f) + 1.2f * unit, xAt(currentAngle, 0.96f) + 1.2f * unit, yAt(currentAngle, 0.96f) + 1.2f * unit, Color.argb(55, Color.red(style.ink), Color.green(style.ink), Color.blue(style.ink)), 1.1f * unit)
        }
        line(xAt(currentAngle, -0.02f), yAt(currentAngle, -0.02f), xAt(currentAngle, 0.96f), yAt(currentAngle, 0.96f), style.ink, if (face == "precision") 1.7f * unit else 1.4f * unit)

        when (face) {
            "precision" -> {
                canvas.drawCircle(centerX, centerY, 27f * unit, fillPaint(style.ink))
                canvas.drawCircle(centerX, centerY, 19f * unit, fillPaint(style.metal))
                canvas.drawCircle(centerX, centerY, 13f * unit, fillPaint(Color.rgb(55, 58, 53)))
                canvas.drawCircle(centerX - 4f * unit, centerY - 5f * unit, 3f * unit, fillPaint(Color.rgb(196, 199, 188)))
            }
            "amber" -> {
                canvas.drawCircle(centerX, centerY, 5f * unit, fillPaint(style.ink))
                canvas.drawCircle(centerX, centerY, 2f * unit, fillPaint(style.metal))
            }
        }

        text(label, inner.left + 8f * unit, inner.top + 5f * unit, 14f * unit, style.ink, Paint.Align.LEFT, centered = false)
        val currentText = String.format(Locale.US, "%+.1f dB", mechanicalDb(value, maxDb))
        text(currentText, inner.right - 8f * unit, inner.top + 5f * unit, 14f * unit, style.ink, Paint.Align.RIGHT, centered = false)
        if (face == "precision") {
            val left = inner.left + 12f * unit
            val right = inner.right - 12f * unit
            val top = inner.bottom - 47f * unit
            text("CURRENT", left, top, 10f * unit, style.muted, Paint.Align.LEFT, centered = false)
            text(String.format(Locale.US, "%.1f", mechanicalDb(value, maxDb)), left, top + 13f * unit, 22f * unit, style.alert, Paint.Align.LEFT, centered = false)
            text("PEAK", right, top, 10f * unit, style.muted, Paint.Align.RIGHT, centered = false)
            text(String.format(Locale.US, "%.1f", mechanicalDb(peakValue, maxDb)), right, top + 13f * unit, 22f * unit, style.alert, Paint.Align.RIGHT, centered = false)
            canvas.drawCircle(inner.right - 24f * unit, inner.top + 32f * unit, 4f * unit, fillPaint(style.alert))
        }
        if (face == "amber") {
            val lampX = inner.centerX()
            val lampY = inner.bottom + 5f * unit
            canvas.drawCircle(lampX, lampY, 6f * unit, fillPaint(style.ink))
            canvas.drawCircle(lampX, lampY, 4f * unit, fillPaint(Color.rgb(222, 153, 54)))
            canvas.drawCircle(lampX - unit, lampY - unit, 1.5f * unit, fillPaint(Color.rgb(255, 230, 160)))
        }
    }
}
