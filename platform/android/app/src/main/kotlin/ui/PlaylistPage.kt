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

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun PlaylistPage(
    modifier: Modifier,
    playlist: List<String>,
    currentPath: String?,
    metadata: Map<String, uniffi.tuneux_ffilayerx.TrackMetadata>,
    onOpenTree: () -> Unit,
) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val listState = androidx.compose.foundation.lazy.rememberLazyListState()
    var selection by androidx.compose.runtime.remember {
        androidx.compose.runtime.mutableStateOf(setOf<String>())
    }
    var draggedIndex by androidx.compose.runtime.remember { androidx.compose.runtime.mutableIntStateOf(-1) }
    var dragOffset by androidx.compose.runtime.remember { androidx.compose.runtime.mutableFloatStateOf(0f) }
    var confirmClear by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }

    fun toast(text: String) {
        android.os.Handler(android.os.Looper.getMainLooper()).post {
            android.widget.Toast.makeText(context, text, android.widget.Toast.LENGTH_SHORT).show()
        }
    }
    val importedTemplate = tr("已导入 %d 首", "Imported %d tracks")
    val noValidM3u = tr("M3U 中没有有效路径", "No valid tracks in M3U")
    val exportedM3u = tr("M3U 已导出", "M3U exported")
    val exportFailedM3u = tr("M3U 导出失败", "Failed to export M3U")
    val importM3u = rememberM3uImportLauncher(
        onImported = { count ->
            selection = setOf()
            toast(importedTemplate.format(count))
        },
        onFailed = { toast(noValidM3u) },
    )
    val exportM3u = rememberM3uExportLauncher(
        playlist = playlist,
        onDone = { ok, error -> toast(if (ok) exportedM3u else (error ?: exportFailedM3u)) },
    )
    androidx.compose.runtime.LaunchedEffect(currentPath, playlist.size) {
        val index = playlist.indexOf(currentPath)
        if (index >= 0) listState.animateScrollToItem(index)
    }

    Column(modifier = modifier.fillMaxSize().padding(16.dp)) {
        Text(tr("播放队列", "Play queue"), style = MaterialTheme.typography.titleLarge)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = onOpenTree) { Text(tr("导入目录", "Import folder")) }
            Button(onClick = {
                importM3u.launch(arrayOf("audio/x-mpegurl", "application/x-mpegurl", "text/plain"))
            }) { Text(tr("导入 M3U", "Import M3U")) }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(
                onClick = { exportM3u.launch("tuneux-playlist.m3u") },
                enabled = playlist.isNotEmpty(),
            ) { Text(tr("导出 M3U", "Export M3U")) }
            val snapshotSaved = tr("快照已保存", "Snapshot saved")
            val snapshotFailed = tr("快照保存失败", "Snapshot save failed")
            Button(onClick = {
                val saved = PlaylistStore.saveExplicit(
                    context,
                    PlaylistState(playlist, currentPath, EngineHolder.savedPosition()),
                )
                toast(if (saved) snapshotSaved else snapshotFailed)
            }) { Text(tr("保存快照", "Save snapshot")) }
            Button(onClick = { confirmClear = true }) { Text(tr("清空", "Clear")) }
        }
        if (confirmClear) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(tr("确认清空整个队列？", "Clear the whole queue?"), modifier = Modifier.weight(1f))
                androidx.compose.material3.TextButton(onClick = {
                    EngineHolder.clearPlaylist()
                    selection = setOf()
                    confirmClear = false
                }) { Text(tr("确认", "Confirm")) }
                androidx.compose.material3.TextButton(onClick = { confirmClear = false }) {
                    Text(tr("取消", "Cancel"))
                }
            }
        }
        Text(tr("长按多选；拖动右侧手柄重排", "Long-press to select; drag the handle to reorder"), style = MaterialTheme.typography.bodySmall)
        if (selection.isNotEmpty()) {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                androidx.compose.material3.TextButton(onClick = {
                    playlist.firstOrNull { it in selection }?.let { EngineHolder.playNext(it) }
                    selection = setOf()
                }) { Text(tr("下一首", "Play next")) }
                androidx.compose.material3.TextButton(onClick = {
                    EngineHolder.enqueue(playlist.filter { it in selection }, playNext = true)
                    selection = setOf()
                }) { Text(tr("入队", "Enqueue")) }
                androidx.compose.material3.TextButton(onClick = {
                    EngineHolder.moveItemsToTop(selection)
                    selection = setOf()
                }) { Text(tr("置顶", "To top")) }
                androidx.compose.material3.TextButton(onClick = {
                    selection.forEach { FavoritesStore.toggle(context, it) }
                    selection = setOf()
                }) { Text(tr("收藏", "Favorite")) }
                androidx.compose.material3.TextButton(onClick = {
                    EngineHolder.removeItems(selection)
                    selection = setOf()
                }) { Text(tr("移除", "Remove")) }
                androidx.compose.material3.TextButton(onClick = { selection = setOf() }) {
                    Text(tr("取消", "Cancel"))
                }
            }
        }
        if (playlist.isEmpty()) {
            Text(tr("队列为空", "Queue is empty"), modifier = Modifier.padding(vertical = 24.dp))
        }
        LazyColumn(
            state = listState,
            verticalArrangement = Arrangement.spacedBy(4.dp),
            modifier = Modifier.weight(1f),
        ) {
            items(playlist.size) { index ->
                val path = playlist[index]
                val selected = path == currentPath
                val inSelection = path in selection
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .combinedClickable(
                            onClick = {
                                if (selection.isNotEmpty()) {
                                    selection = if (inSelection) selection - path else selection + path
                                } else {
                                    EngineHolder.playItem(path)
                                }
                            },
                            onLongClick = {
                                selection = if (inSelection) selection - path else selection + path
                            },
                        )
                        .background(
                            when {
                                index == draggedIndex -> MaterialTheme.colorScheme.primaryContainer
                                inSelection -> MaterialTheme.colorScheme.secondaryContainer
                                else -> androidx.compose.ui.graphics.Color.Transparent
                            },
                        )
                        .padding(vertical = 10.dp, horizontal = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (selected) {
                        Icon(
                            Icons.Filled.PlayArrow,
                            contentDescription = tr("正在播放", "Playing"),
                            modifier = Modifier.padding(end = 4.dp).width(18.dp),
                        )
                    }
                    Text(
                        displayTitle(path, metadata, tr("未在播放", "Not playing")),
                        color = if (inSelection) MaterialTheme.colorScheme.onSecondaryContainer
                        else androidx.compose.ui.graphics.Color.Unspecified,
                        modifier = Modifier.weight(1f),
                    )
                    Icon(
                        Icons.Filled.DragHandle,
                        contentDescription = tr("拖动排序", "Drag to reorder"),
                        modifier = Modifier
                            .pointerInput(path) {
                                detectDragGesturesAfterLongPress(
                                    onDragStart = {
                                        if (selection.isEmpty()) {
                                            draggedIndex = index
                                            dragOffset = 0f
                                        }
                                    },
                                    onDrag = { _, amount ->
                                        if (draggedIndex == index) dragOffset += amount.y
                                    },
                                    onDragEnd = {
                                        if (draggedIndex == index) {
                                            val target = (index + (dragOffset / 96f).roundToInt())
                                                .coerceIn(0, playlist.lastIndex)
                                            if (target != index) EngineHolder.moveItem(index, target)
                                        }
                                        draggedIndex = -1
                                        dragOffset = 0f
                                    },
                                    onDragCancel = {
                                        draggedIndex = -1
                                        dragOffset = 0f
                                    },
                                )
                            }
                            .padding(horizontal = 12.dp),
                    )
                }
            }
        }
    }
}

@Composable
fun MiniPlayerBar(
    title: String,
    playing: Boolean,
    assets: NowPlayingAssets,
    onOpen: () -> Unit,
) {
    androidx.compose.material3.Surface(tonalElevation = 3.dp) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .pointerInput(Unit) { detectTapGestures(onTap = { onOpen() }) }
                .padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            assets.cover?.let { bitmap ->
                androidx.compose.foundation.Image(
                    bitmap = bitmap.asImageBitmap(),
                    contentDescription = tr("封面", "Cover"),
                    modifier = Modifier.width(48.dp).height(48.dp),
                )
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.titleSmall, maxLines = 1)
                Text(if (playing) tr("正在播放", "Playing") else tr("已暂停", "Paused"), style = MaterialTheme.typography.bodySmall)
            }
            Button(onClick = { EngineHolder.togglePlayPause() }) {
                Icon(if (playing) Icons.Filled.Pause else Icons.Filled.PlayArrow, contentDescription = if (playing) tr("暂停", "Pause") else tr("播放", "Play"))
            }
            Button(onClick = { EngineHolder.next() }) { Icon(Icons.Filled.SkipNext, contentDescription = tr("下一曲", "Next")) }
        }
    }
}
