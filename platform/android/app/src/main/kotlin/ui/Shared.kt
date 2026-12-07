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

/// 解析 lrc 行：`[mm:ss.xx]文本` → (秒, 文本)；无时间戳行按 0 处理。
fun rememberLyricLines(text: String): List<Pair<Double, String>> {
    return text.lines().mapNotNull { raw ->
        val line = raw.trim()
        if (line.isEmpty()) return@mapNotNull null
        val match = Regex("""\[(\d+):(\d+(?:\.\d+)?)\](.*)""").find(line)
        if (match != null) {
            val (m, s, t) = match.destructured
            val secs = m.toDouble() * 60 + s.toDouble()
            Pair(secs, t.trim())
        } else {
            Pair(0.0, line)
        }
    }
}

/// 显示标题：优先元数据标题（ID3 / 媒体库 TITLE），无则回退文件名；
/// 空标题文案由调用方按语言传入。
fun displayTitle(
    path: String?,
    metadata: Map<String, uniffi.tuneux_ffilayerx.TrackMetadata>,
    notPlayingLabel: String,
): String {
    if (path == null) return notPlayingLabel
    return metadata[path]?.title?.takeIf { it.isNotBlank() }
        ?: path.substringAfterLast('/')
}

fun formatTime(secs: Double): String {
    val total = secs.toInt().coerceAtLeast(0)
    return "%d:%02d".format(total / 60, total % 60)
}

// 媒体库页：分类浏览、搜索、排序、详情与多选操作。
