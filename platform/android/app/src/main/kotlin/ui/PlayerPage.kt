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
import androidx.compose.material.icons.automirrored.filled.QueueMusic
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
import tuneux.android.stage0.CueLoader
import tuneux.android.stage0.EngineHolder
import tuneux.android.stage0.FavoritesStore
import tuneux.android.stage0.LibraryStore
import tuneux.android.stage0.NowPlayingAssets
import tuneux.android.stage0.NowPlayingStore
import tuneux.android.stage0.PlaybackService
import tuneux.android.stage0.PlaylistState
import tuneux.android.stage0.PlaylistStore
import tuneux.android.stage0.SettingsStore
import uniffi.tuneux_ffilayerx.TrackMetadata

@Composable
fun NowPlayingPage(
    modifier: Modifier,
    title: String,
    position: Double,
    duration: Double,
    playing: Boolean,
    assets: NowPlayingAssets,
    onNavigate: (Int) -> Unit,
    tabletop: Boolean = false,
) {
    androidx.compose.foundation.layout.BoxWithConstraints(modifier = modifier.fillMaxSize()) {
        val landscape = maxWidth > maxHeight && maxWidth >= 600.dp
        val compactCover = if (maxHeight < 600.dp) {
            Modifier.height(maxHeight * 0.55f)
        } else {
            Modifier.fillMaxWidth()
        }
        if (landscape) {
            Row(modifier = Modifier.fillMaxSize().padding(24.dp)) {
                Box(modifier = Modifier.weight(1f), contentAlignment = Alignment.Center) {
                    NowPlayingCover(assets, Modifier.fillMaxHeight(0.55f))
                }
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .verticalScroll(androidx.compose.foundation.rememberScrollState())
                        .padding(start = 24.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    NowPlayingDetails(title, position, duration, playing, assets, onNavigate, false)
                }
            }
        } else {
            // 滑动切歌 / 双击暂停只挂在封面（NowPlayingCover）：页面级再挂
            // 一套会在封面上双重触发，且横屏只有封面级——
            // 单一挂载点保证两种方向行为一致。
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(androidx.compose.foundation.rememberScrollState())
                    .padding(24.dp),
                verticalArrangement = if (tabletop) Arrangement.Top else Arrangement.Center,
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                NowPlayingCover(assets, compactCover)
                NowPlayingDetails(title, position, duration, playing, assets, onNavigate, tabletop)
            }
        }
    }
}

@Composable
fun NowPlayingCover(assets: NowPlayingAssets, modifier: Modifier = Modifier.fillMaxWidth()) {
    Box(
        modifier = modifier
            .padding(bottom = 12.dp)
            .aspectRatio(1f)
            .background(MaterialTheme.colorScheme.surfaceVariant)
            .pointerInput(Unit) {
                var drag = 0f
                detectHorizontalDragGestures(
                    onDragStart = { drag = 0f },
                    onHorizontalDrag = { _, amount -> drag += amount },
                    onDragEnd = {
                        if (drag > 80f) EngineHolder.prev()
                        else if (drag < -80f) EngineHolder.next()
                    },
                )
            }
            .pointerInput(Unit) {
                detectTapGestures(onDoubleTap = { EngineHolder.togglePlayPause() })
            },
        contentAlignment = Alignment.Center,
    ) {
        assets.cover?.let { bitmap ->
            androidx.compose.foundation.Image(
                bitmap = bitmap.asImageBitmap(),
                contentDescription = tr("封面", "Cover"),
                modifier = Modifier.fillMaxSize(),
                contentScale = androidx.compose.ui.layout.ContentScale.Fit,
            )
        } ?: Icon(
            Icons.Filled.MusicNote,
            contentDescription = tr("暂无封面", "No cover"),
            modifier = Modifier.size(72.dp),
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
fun NowPlayingDetails(
    title: String,
    position: Double,
    duration: Double,
    playing: Boolean,
    assets: NowPlayingAssets,
    onNavigate: (Int) -> Unit,
    tabletop: Boolean,
) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val snapshot by EngineHolder.snapshot.collectAsState()
    val currentPath by EngineHolder.currentPath.collectAsState()
    val library by LibraryStore.metadata.collectAsState()
    val track = library[currentPath]
    val cue = CueLoader.parseEntry(currentPath)
    var shuffle by androidx.compose.runtime.remember {
        androidx.compose.runtime.mutableStateOf(SettingsStore.shuffle(context))
    }
    var repeat by androidx.compose.runtime.remember {
        androidx.compose.runtime.mutableStateOf(SettingsStore.repeat(context))
    }
    var favorite by androidx.compose.runtime.remember(currentPath) {
        androidx.compose.runtime.mutableStateOf(FavoritesStore.isFavorite(context, currentPath))
    }
    var showInfo by androidx.compose.runtime.remember(currentPath) {
        androidx.compose.runtime.mutableStateOf(false)
    }
    // 歌词开关是全局会话偏好：默认有词即开，手动选择跨曲目保留但不写盘。
    var lyricsChoice by androidx.compose.runtime.saveable.rememberSaveable {
        androidx.compose.runtime.mutableStateOf<Boolean?>(null)
    }
    val showLyrics = lyricsChoice ?: (assets.lyrics != null)
    var sleepDialog by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    var seekPreview by androidx.compose.runtime.remember(title) {
        androidx.compose.runtime.mutableStateOf<Float?>(null)
    }

    Text(title, style = MaterialTheme.typography.titleLarge)
    (cue?.performer ?: track?.artist)?.takeIf { it.isNotBlank() }?.let {
        Text(it, style = MaterialTheme.typography.bodyLarge)
    }
    (cue?.albumTitle ?: track?.album)?.takeIf { it.isNotBlank() }?.let {
        Text(it, style = MaterialTheme.typography.bodyMedium)
    }
    (cue?.trackNumber?.toString() ?: track?.trackNumber?.toString())?.let {
        Text(tr("曲号：$it", "Track: $it"), style = MaterialTheme.typography.bodyMedium)
    }
    Text(
        "${formatTime(seekPreview?.let { it * duration } ?: position)} / ${formatTime(duration)}",
        modifier = Modifier.padding(vertical = 8.dp),
    )
    if (tabletop) {
        androidx.compose.foundation.layout.Spacer(Modifier.height(16.dp))
    }
    Slider(
        value = seekPreview
            ?: if (duration > 0.0) (position / duration).toFloat().coerceIn(0f, 1f) else 0f,
        onValueChange = { seekPreview = it },
        onValueChangeFinished = {
            val target = seekPreview
            seekPreview = null
            if (target != null && duration > 0.0) EngineHolder.seek(target * duration)
        },
        modifier = Modifier.fillMaxWidth(),
    )
    // 传输控制行：上一曲 / 播放暂停 / 下一曲。
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Button(onClick = { EngineHolder.prev() }) { Icon(Icons.Filled.SkipPrevious, contentDescription = tr("上一曲", "Previous")) }
        Button(onClick = { EngineHolder.togglePlayPause() }) {
            Icon(if (playing) Icons.Filled.Pause else Icons.Filled.PlayArrow, contentDescription = if (playing) tr("暂停", "Pause") else tr("播放", "Play"))
        }
        Button(onClick = { EngineHolder.next() }) { Icon(Icons.Filled.SkipNext, contentDescription = tr("下一曲", "Next")) }
    }
    // 次级控制行（图标行，可横向滚动）：循环 / 随机 / 音效 / 睡眠定时 /
    // 歌词开关 / 频谱 / 队列 / 信息 / 收藏。状态以填充图标与主题色表达。
    androidx.compose.foundation.lazy.LazyRow(
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        item {
            androidx.compose.material3.IconButton(onClick = {
                val next = when (repeat) {
                    "list" -> "single"
                    "single" -> "order"
                    else -> "list"
                }
                repeat = next
                SettingsStore.setRepeat(context, next)
            }) {
                Icon(
                    if (repeat == "single") Icons.Filled.RepeatOne else Icons.Filled.Repeat,
                    contentDescription = tr("循环：", "Repeat: ") + when (repeat) {
                        "single" -> tr("单曲", "single")
                        "order" -> tr("顺序", "order")
                        else -> tr("列表", "list")
                    },
                )
            }
        }
        item {
            androidx.compose.material3.IconButton(onClick = {
                val next = !shuffle
                shuffle = next
                SettingsStore.setShuffle(context, next)
            }) {
                Icon(
                    Icons.Filled.Shuffle,
                    contentDescription = if (shuffle) tr("随机：开", "Shuffle: on") else tr("随机：关", "Shuffle: off"),
                    tint = if (shuffle) MaterialTheme.colorScheme.primary
                    else androidx.compose.material3.LocalContentColor.current,
                )
            }
        }
        item {
            androidx.compose.material3.IconButton(onClick = { onNavigate(4) }) {
                Icon(Icons.Filled.GraphicEq, contentDescription = tr("音效", "Effects"))
            }
        }
        item {
            androidx.compose.material3.IconButton(onClick = { sleepDialog = true }) {
                Icon(Icons.Filled.Bedtime, contentDescription = tr("睡眠定时", "Sleep timer"))
            }
        }
        item {
            androidx.compose.material3.IconButton(onClick = { lyricsChoice = !showLyrics }) {
                Icon(
                    Icons.Filled.Lyrics,
                    contentDescription = tr("歌词", "Lyrics"),
                    tint = if (showLyrics) MaterialTheme.colorScheme.primary
                    else androidx.compose.material3.LocalContentColor.current,
                )
            }
        }
        item {
            androidx.compose.material3.IconButton(onClick = { onNavigate(5) }) {
                Icon(Icons.Filled.BarChart, contentDescription = tr("频谱", "Spectrum"))
            }
        }
        item {
            androidx.compose.material3.IconButton(onClick = { onNavigate(2) }) {
                Icon(Icons.AutoMirrored.Filled.QueueMusic, contentDescription = tr("队列", "Queue"))
            }
        }
        item {
            androidx.compose.material3.IconButton(onClick = { showInfo = !showInfo }) {
                Icon(Icons.Filled.Info, contentDescription = tr("信息", "Info"))
            }
        }
        item {
            androidx.compose.material3.IconButton(onClick = { favorite = FavoritesStore.toggle(context, currentPath) }) {
                Icon(
                    if (favorite) Icons.Filled.Favorite else Icons.Filled.FavoriteBorder,
                    contentDescription = tr("收藏", "Favorite"),
                )
            }
        }
    }
    if (showInfo) {
        Column(modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
            Text(tr("编码：", "Codec: ") + (snapshot?.srcCodec ?: tr("未知", "Unknown")))
            Text(tr("采样率：", "Sample rate: ") + (snapshot?.srcSampleRate?.let { "$it Hz" } ?: tr("未知", "Unknown")))
            Text(tr("声道：", "Channels: ") + (snapshot?.srcChannels?.let { "$it" } ?: tr("未知", "Unknown")))
            Text(tr("位深：", "Bits: ") + (snapshot?.srcBits?.let { "$it bit" } ?: tr("未知", "Unknown")))
            Text(tr("输出：", "Output: ") + "AAudio / " + tr(if (snapshot?.bitstream == true) "原生采样率" else "系统重采样", if (snapshot?.bitstream == true) "native rate" else "resampled"))
            currentPath?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
        }
    }
    if (showLyrics) {
        assets.lyrics?.let { text ->
            val lines = remember(text) { rememberLyricLines(text) }
            // 纯文本歌词不高亮跟随、不自动滚动；时间歌词优先保证当前行可见。
            val timed = lines.any { it.first > 0.0 }
            val current = if (timed) {
                lines.indexOfLast { it.first <= position }.coerceAtLeast(0)
            } else {
                0
            }
            val listState = androidx.compose.foundation.lazy.rememberLazyListState()
            androidx.compose.runtime.LaunchedEffect(text) {
                listState.scrollToItem(0)
            }
            androidx.compose.runtime.LaunchedEffect(current, text) {
                if (timed && lines.isNotEmpty()) {
                    listState.animateScrollToItem(current)
                }
            }
            // 高度必须有上限，避免外层 verticalScroll 的无限高约束。时间歌词
            // 约三行高，确保当前行能在内部跟随滚动；纯文本不跟随，保持自适应。
            androidx.compose.foundation.lazy.LazyColumn(
                state = listState,
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = 16.dp)
                    .heightIn(max = if (timed) 240.dp else 360.dp),
                contentPadding = PaddingValues(vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                items(lines.size) { index ->
                    val active = timed && index == current
                    Text(
                        lines[index].second,
                        style = if (active) MaterialTheme.typography.titleMedium else MaterialTheme.typography.bodyLarge,
                        fontWeight = if (active) androidx.compose.ui.text.font.FontWeight.Bold else null,
                        color = if (active) MaterialTheme.colorScheme.primary
                        else MaterialTheme.colorScheme.onBackground.copy(alpha = 0.72f),
                        textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(
                                if (active) MaterialTheme.colorScheme.surfaceVariant
                                else androidx.compose.ui.graphics.Color.Transparent,
                                androidx.compose.foundation.shape.RoundedCornerShape(10.dp),
                            )
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                }
            }
        }
    }
    if (sleepDialog) {
        // 睡眠定时：选分钟数发给前台服务倒计时（到点停播）；0 = 取消。
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { sleepDialog = false },
            title = { Text(tr("睡眠定时", "Sleep timer")) },
            text = {
                Column {
                    listOf(15, 30, 45, 60).forEach { m ->
                        androidx.compose.material3.TextButton(onClick = {
                            context.startService(
                                android.content.Intent(context, PlaybackService::class.java)
                                    .setAction(PlaybackService.ACTION_SLEEP)
                                    .putExtra("minutes", m),
                            )
                            sleepDialog = false
                        }) { Text(tr("$m 分钟", "$m minutes")) }
                    }
                    androidx.compose.material3.TextButton(onClick = {
                        context.startService(
                            android.content.Intent(context, PlaybackService::class.java)
                                .setAction(PlaybackService.ACTION_SLEEP)
                                .putExtra("minutes", 0),
                        )
                        sleepDialog = false
                    }) { Text(tr("取消定时", "Cancel timer")) }
                }
            },
            confirmButton = {
                androidx.compose.material3.TextButton(onClick = { sleepDialog = false }) {
                    Text(tr("关闭", "Close"))
                }
            },
        )
    }
}

// 可视化面板：固定字符网格。顶部三行显示频段与电平，频谱基线锚定底边。
