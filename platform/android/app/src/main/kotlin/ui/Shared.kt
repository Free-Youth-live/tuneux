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
import tuneux.android.stage0.MediaNames
import tuneux.android.stage0.NowPlayingAssets
import tuneux.android.stage0.NowPlayingStore
import tuneux.android.stage0.PlaylistState
import tuneux.android.stage0.PlaylistStore
import tuneux.android.stage0.SettingsStore
import uniffi.tuneux_ffilayerx.TrackMetadata

/// 解析 LRC 行首连续时间戳；元数据标签不显示，无时间戳正文按 0 处理。
fun rememberLyricLines(text: String): List<Pair<Double, String>> {
    val stamps = Regex("""\[(\d+):(\d+(?:\.\d+)?)\]""")
    val prefix = Regex("""^((?:\[\d+:\d+(?:\.\d+)?\])+)(.*)$""")
    val metadata = Regex("""^\[(ar|ti|al|by|offset|re|ve|length):.*]$""", RegexOption.IGNORE_CASE)
    return text.lines().flatMap { raw ->
        val line = raw.trim()
        if (line.isEmpty() || metadata.matches(line)) return@flatMap emptyList()
        val match = prefix.find(line)
        if (match == null) {
            listOf(Pair(0.0, line))
        } else {
            val (tagText, lyric) = match.destructured
            val content = lyric.trim()
            if (content.isEmpty()) {
                emptyList()
            } else {
                stamps.findAll(tagText).map { stamp ->
                    val (minutes, seconds) = stamp.destructured
                    Pair(minutes.toDouble() * 60 + seconds.toDouble(), content)
                }.toList()
            }
        }
    }.sortedBy { it.first }
}

/// 显示标题：优先元数据标题（文件内部标签 / 媒体库 TITLE），为空才回退文件名（去扩展名）；
/// 空标题文案由调用方按语言传入。
fun displayTitle(
    path: String?,
    metadata: Map<String, uniffi.tuneux_ffilayerx.TrackMetadata>,
    notPlayingLabel: String,
): String {
    if (path == null) return notPlayingLabel
    return metadata[path]?.title?.takeIf { it.isNotBlank() }
        ?: MediaNames.baseName(EngineHolder.appContext, path)
}

fun formatTime(secs: Double): String {
    val total = secs.toInt().coerceAtLeast(0)
    return "%d:%02d".format(total / 60, total % 60)
}

// 媒体库页：分类浏览、搜索、排序、详情与多选操作。
