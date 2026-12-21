package tuneux.android.stage0.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale
import kotlin.math.log10
import uniffi.tuneux_ffilayerx.PlaybackSnapshot

private val MeterBackground = Color(0xFF121619)
private val MeterPanel = Color(0xFF1B2126)
private val MeterTrack = Color(0xFF0A0E10)
private val MeterFrame = Color(0xFF4C565C)
private val MeterDim = Color(0xFF7E8F94)
private val MeterGreen = Color(0xFF4CD3A0)
private val MeterCyan = Color(0xFF4DC5DD)
private val MeterAmber = Color(0xFFEBB146)
private val MeterRed = Color(0xFFE84F41)

@Composable
fun MeasurementPage(
    snapshot: PlaybackSnapshot?,
    referenceDb: Int,
    onReferenceChange: () -> Unit,
    modifier: Modifier = Modifier,
) {
    BoxWithConstraints(modifier = modifier.background(MeterBackground).padding(10.dp)) {
        Column(modifier = Modifier.fillMaxSize()) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = "TUNEUX / METERING",
                    color = MeterDim,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 12.sp,
                )
                Button(
                    onClick = onReferenceChange,
                    modifier = Modifier.height(36.dp),
                    colors = androidx.compose.material3.ButtonDefaults.buttonColors(
                        containerColor = MeterPanel,
                        contentColor = MeterCyan,
                    ),
                    border = androidx.compose.foundation.BorderStroke(1.dp, MeterFrame),
                ) {
                    Text("0 VU = $referenceDb dBFS", fontFamily = FontFamily.Monospace, fontSize = 11.sp)
                }
            }
            if (this@BoxWithConstraints.maxWidth > this@BoxWithConstraints.maxHeight) {
                Row(
                    modifier = Modifier.fillMaxSize().padding(top = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    SamplePeakGroup(snapshot, Modifier.weight(1f).fillMaxHeight())
                    RmsGroup(snapshot, referenceDb, Modifier.weight(1f).fillMaxHeight())
                    CorrelationGroup(snapshot?.correlation ?: 0f, Modifier.weight(0.9f).fillMaxHeight())
                }
            } else {
                Column(
                    modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(top = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    SamplePeakGroup(snapshot, Modifier.fillMaxWidth().height(174.dp))
                    RmsGroup(snapshot, referenceDb, Modifier.fillMaxWidth().height(174.dp))
                    CorrelationGroup(snapshot?.correlation ?: 0f, Modifier.fillMaxWidth().height(176.dp))
                }
            }
        }
    }
}

@Composable
private fun MeterGroup(
    title: String,
    modifier: Modifier = Modifier,
    content: @Composable androidx.compose.foundation.layout.ColumnScope.() -> Unit,
) {
    Column(
        modifier = modifier
            .background(MeterPanel, RoundedCornerShape(5.dp))
            .border(1.dp, MeterFrame, RoundedCornerShape(5.dp))
            .padding(10.dp),
    ) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Box(modifier = Modifier.size(4.dp).background(MeterFrame, RoundedCornerShape(2.dp)))
            Text(
                text = title,
                color = MeterDim,
                fontFamily = FontFamily.Monospace,
                fontSize = 11.sp,
                modifier = Modifier.padding(start = 7.dp),
            )
        }
        content()
    }
}

@Composable
private fun SamplePeakGroup(snapshot: PlaybackSnapshot?, modifier: Modifier = Modifier) {
    MeterGroup(tr("样本峰值 / SAMPLE PEAK", "SAMPLE PEAK"), modifier) {
        ChannelLevel(
            label = "L",
            valueDb = amplitudeDb(snapshot?.levelLeft ?: 0f),
            detail = "CLIP ${snapshot?.clipLeft ?: 0u}",
            color = if ((snapshot?.levelLeft ?: 0f) >= 1f) MeterRed else MeterGreen,
            modifier = Modifier.weight(1f),
        )
        ChannelLevel(
            label = "R",
            valueDb = amplitudeDb(snapshot?.levelRight ?: 0f),
            detail = "CLIP ${snapshot?.clipRight ?: 0u}",
            color = if ((snapshot?.levelRight ?: 0f) >= 1f) MeterRed else MeterGreen,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun RmsGroup(snapshot: PlaybackSnapshot?, referenceDb: Int, modifier: Modifier = Modifier) {
    MeterGroup("300ms RMS / VU", modifier) {
        ChannelLevel(
            label = "L",
            valueDb = amplitudeDb(snapshot?.rmsLeft ?: 0f) - referenceDb,
            detail = "0 VU = $referenceDb dBFS",
            color = MeterCyan,
            unit = "VU",
            rangeStart = -20f,
            rangeEnd = 3f,
            modifier = Modifier.weight(1f),
        )
        ChannelLevel(
            label = "R",
            valueDb = amplitudeDb(snapshot?.rmsRight ?: 0f) - referenceDb,
            detail = "0 VU = $referenceDb dBFS",
            color = MeterCyan,
            unit = "VU",
            rangeStart = -20f,
            rangeEnd = 3f,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun ChannelLevel(
    label: String,
    valueDb: Float,
    detail: String,
    color: Color,
    modifier: Modifier = Modifier,
    unit: String = "dBFS",
    rangeStart: Float = -60f,
    rangeEnd: Float = 0f,
) {
    Column(modifier = modifier.fillMaxWidth().padding(top = 5.dp)) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(label, color = MeterDim, fontFamily = FontFamily.Monospace, fontSize = 12.sp)
            Text(
                text = String.format(Locale.US, "%+.1f %s", valueDb, unit),
                color = color,
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.Medium,
                fontSize = 18.sp,
                modifier = Modifier.padding(start = 10.dp),
            )
        }
        Text(detail, color = MeterDim, fontFamily = FontFamily.Monospace, fontSize = 10.sp)
        MeterBar(
            fraction = ((valueDb - rangeStart) / (rangeEnd - rangeStart)).coerceIn(0f, 1f),
            color = color,
            modifier = Modifier.fillMaxWidth().height(13.dp).padding(top = 3.dp),
        )
    }
}

@Composable
private fun MeterBar(fraction: Float, color: Color, modifier: Modifier = Modifier) {
    Canvas(modifier = modifier) {
        drawRoundRect(MeterTrack, size = size, cornerRadius = androidx.compose.ui.geometry.CornerRadius(3.dp.toPx()))
        if (fraction > 0f) {
            drawRoundRect(
                color,
                size = size.copy(width = size.width * fraction),
                cornerRadius = androidx.compose.ui.geometry.CornerRadius(3.dp.toPx()),
            )
        }
        for (tick in listOf(0f, 0.25f, 0.5f, 0.75f, 1f)) {
            val x = size.width * tick
            drawLine(MeterFrame, Offset(x, 0f), Offset(x, size.height), strokeWidth = 0.7.dp.toPx())
        }
    }
}

@Composable
private fun CorrelationGroup(correlation: Float, modifier: Modifier = Modifier) {
    val value = if (correlation.isFinite()) correlation.coerceIn(-1f, 1f) else 0f
    val color = if (value < 0f) MeterAmber else MeterGreen
    MeterGroup(tr("立体声相关性 / CORRELATION", "STEREO CORRELATION"), modifier) {
        Column(modifier = Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
            Text(
                text = String.format(Locale.US, "%+.3f", value),
                color = color,
                fontFamily = FontFamily.Monospace,
                fontSize = 28.sp,
                modifier = Modifier.padding(top = 8.dp),
            )
            Text(
                text = if (value < 0f) tr("反相风险", "PHASE RISK") else tr("单声道兼容", "MONO SAFE"),
                color = color,
                fontFamily = FontFamily.Monospace,
                fontSize = 11.sp,
            )
            Canvas(modifier = Modifier.fillMaxWidth().weight(1f).padding(horizontal = 8.dp, vertical = 12.dp)) {
                val y = size.height / 2f
                drawRoundRect(MeterTrack, topLeft = Offset(0f, y - 4.dp.toPx()), size = size.copy(height = 8.dp.toPx()))
                drawLine(MeterDim, Offset(size.width / 2f, y - 12.dp.toPx()), Offset(size.width / 2f, y + 12.dp.toPx()))
                val x = size.width / 2f + value * size.width / 2f
                drawLine(color, Offset(x, y - 10.dp.toPx()), Offset(x, y + 10.dp.toPx()), strokeWidth = 2.dp.toPx())
                drawCircle(color, radius = 3.dp.toPx(), center = Offset(x, y))
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text("-1", color = MeterDim, fontFamily = FontFamily.Monospace, fontSize = 10.sp)
                Text("+1", color = MeterDim, fontFamily = FontFamily.Monospace, fontSize = 10.sp)
            }
        }
    }
}

private fun amplitudeDb(value: Float): Float {
    if (!value.isFinite() || value <= 0.000001f) return -60f
    return (20f * log10(value)).coerceAtLeast(-60f)
}
