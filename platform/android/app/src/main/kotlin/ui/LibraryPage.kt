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
import tuneux.android.stage0.EngineHolder
import tuneux.android.stage0.FavoritesStore
import tuneux.android.stage0.LibraryStore
import tuneux.android.stage0.NowPlayingAssets
import tuneux.android.stage0.NowPlayingStore
import tuneux.android.stage0.PlaylistState
import tuneux.android.stage0.PlaylistStore
import tuneux.android.stage0.SettingsStore
import uniffi.tuneux_ffilayerx.TrackMetadata

// 媒体库页：分类浏览、搜索、排序、详情与多选操作。
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun MediaLibraryPage(
    modifier: Modifier,
    library: List<String>,
    metadata: Map<String, uniffi.tuneux_ffilayerx.TrackMetadata>,
    onOpenTree: () -> Unit,
    onRescan: () -> Unit,
    onOpenQueue: () -> Unit,
) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val isZh = SettingsStore.lang(context) == "zh"
    // 排序 lambda 非 Composable 上下文，空标题文案先取好再传入。
    val notPlayingLabel = tr("未在播放", "Not playing")
    val categoryLabels = listOf(
        tr("歌曲", "Songs"),
        tr("专辑", "Albums"),
        tr("艺术家", "Artists"),
        tr("流派", "Genres"),
        tr("文件夹", "Folders"),
        tr("最近播放", "Recent"),
    )
    var showCategories by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(true) }
    var tab by androidx.compose.runtime.remember { androidx.compose.runtime.mutableIntStateOf(0) }
    var query by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf("") }
    var sortMode by androidx.compose.runtime.remember { androidx.compose.runtime.mutableIntStateOf(0) }
    var gridMode by androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    var detail by androidx.compose.runtime.remember {
        androidx.compose.runtime.mutableStateOf<Pair<String, List<String>>?>(null)
    }
    var selection by androidx.compose.runtime.remember {
        androidx.compose.runtime.mutableStateOf(setOf<String>())
    }
    val genres by LibraryStore.genres.collectAsState()
    val covers by LibraryStore.covers.collectAsState()
    val recent by LibraryStore.recent.collectAsState()
    // 文件浏览器（SAF 授权目录内全量浏览）：与媒体库并列的入口，
    // 浏览器不按类型过滤，加入媒体库按媒体类型判据（跨产品约定）。
    var browserOpen by androidx.compose.runtime.remember {
        androidx.compose.runtime.mutableStateOf(false)
    }
    if (browserOpen) {
        FileBrowserPage(modifier, onClose = { browserOpen = false })
        return
    }

    fun matches(item: String): Boolean {
        if (query.isBlank()) return true
        val meta = metadata[item]
        return listOfNotNull(meta?.title, meta?.artist, meta?.album, genres[item], item)
            .any { it.contains(query, ignoreCase = true) }
    }

    // 最近播放默认按历史新到旧展示；用户仍可主动切换名称或时长排序。
    val filtered = if (tab == 5) {
        recent.filter { it in library }.filter(::matches)
    } else {
        library.filter(::matches)
    }
    val groups = rememberGroups(isZh, tab, filtered, metadata, genres, sortMode <= 1)
        .let { if (sortMode == 1) it.reversed() else it }
    val currentDetail = detail
    val unsortedTracks = when {
        currentDetail != null -> currentDetail.second.filter(::matches)
        tab == 0 || tab == 5 -> filtered
        else -> emptyList()
    }
    val actionTracks = when (sortMode) {
        0 -> unsortedTracks.sortedBy { displayTitle(it, metadata, notPlayingLabel).lowercase() }
        1 -> unsortedTracks.sortedByDescending { displayTitle(it, metadata, notPlayingLabel).lowercase() }
        2 -> unsortedTracks.sortedByDescending { metadata[it]?.durationS ?: 0.0 }
        else -> unsortedTracks
    }
    val listStates = androidx.compose.runtime.remember {
        mutableMapOf<String, androidx.compose.foundation.lazy.LazyListState>()
    }
    val stateKey = "$tab/${currentDetail?.first ?: ""}"
    val listState = listStates.getOrPut(stateKey) {
        androidx.compose.foundation.lazy.LazyListState()
    }

    Column(modifier = modifier.fillMaxSize().padding(16.dp)) {
        Box(modifier = Modifier.fillMaxWidth()) {
            Text(
                tr("媒体库", "Library"),
                style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.align(Alignment.CenterStart),
            )
            Row(modifier = Modifier.align(Alignment.CenterEnd)) {
            androidx.compose.material3.IconButton(onClick = {
                tab = 0
                showCategories = false
            }) {
                Icon(
                    Icons.Filled.Search,
                    contentDescription = tr("搜索媒体库", "Search library"),
                )
            }
            androidx.compose.material3.IconButton(onClick = onRescan) {
                Icon(
                    Icons.Filled.Refresh,
                    contentDescription = tr("重新扫描媒体库", "Rescan library"),
                )
            }
            androidx.compose.material3.IconButton(onClick = onOpenTree) {
                Icon(
                    Icons.Filled.CreateNewFolder,
                    contentDescription = tr("导入文件夹", "Import folder"),
                )
            }
            androidx.compose.material3.IconButton(onClick = { browserOpen = true }) {
                Icon(
                    Icons.Filled.FolderOpen,
                    contentDescription = tr("浏览设备文件", "Browse device files"),
                )
            }
            }
        }
        if (showCategories) {
            val entries = listOf(
                Triple(2, categoryLabels[2], Icons.Filled.Person),
                Triple(1, categoryLabels[1], Icons.Filled.Album),
                Triple(0, categoryLabels[0], Icons.Filled.MusicNote),
                Triple(3, categoryLabels[3], Icons.Filled.Category),
                Triple(4, categoryLabels[4], Icons.Filled.Folder),
                Triple(5, categoryLabels[5], Icons.Filled.History),
            )
            LazyColumn(modifier = Modifier.fillMaxSize()) {
                item {
                    LibraryHomeRow(tr("播放列表", "Playlist"), Icons.AutoMirrored.Filled.QueueMusic, onOpenQueue)
                }
                items(entries.size) { index ->
                    val (category, label, icon) = entries[index]
                    LibraryHomeRow(label, icon) {
                        tab = category
                        detail = null
                        selection = setOf()
                        showCategories = false
                    }
                }
            }
            return@Column
        }
        androidx.compose.material3.OutlinedTextField(
            value = query,
            onValueChange = { query = it },
            label = { Text(tr("搜索标题、艺术家、专辑或流派", "Search title, artist, album or genre")) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp),
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = { sortMode = (sortMode + 1) % 4 }) {
                Text(
                    when (sortMode) {
                        0 -> tr("名称 ↑", "Name ↑")
                        1 -> tr("名称 ↓", "Name ↓")
                        2 -> tr("时长", "Duration")
                        else -> tr("原顺序", "Default")
                    },
                )
            }
            Button(onClick = { gridMode = !gridMode }) {
                Text(if (gridMode) tr("列表视图", "List view") else tr("网格视图", "Grid view"))
            }
        }
        // 分类切换：下拉菜单（历史缺陷：六个分类一行放不下，尾项要横滑
        // 才能发现）。分类名 + ▾，菜单内六项全览。
        androidx.compose.foundation.layout.Box(modifier = Modifier.padding(vertical = 8.dp)) {
            var menuOpen by androidx.compose.runtime.remember {
                androidx.compose.runtime.mutableStateOf(false)
            }
            androidx.compose.material3.OutlinedButton(onClick = { menuOpen = true }) {
                Text(tr("分类：", "Category: ") + categoryLabels[tab])
                Icon(Icons.Filled.ArrowDropDown, contentDescription = null)
            }
            androidx.compose.material3.DropdownMenu(
                expanded = menuOpen,
                onDismissRequest = { menuOpen = false },
            ) {
                categoryLabels.forEachIndexed { index, label ->
                    androidx.compose.material3.DropdownMenuItem(
                        text = { Text(label) },
                        onClick = {
                            if (index == 5 && tab != 5) sortMode = 3
                            tab = index
                            detail = null
                            selection = setOf()
                            menuOpen = false
                        },
                    )
                }
            }
        }

        if (currentDetail != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                currentDetail.second.firstOrNull()?.let { first ->
                    LibraryCover(first, covers[first], 96.dp)
                }
                Column(modifier = Modifier.padding(start = 12.dp)) {
                    Text(currentDetail.first, style = MaterialTheme.typography.titleMedium)
                    Text("${actionTracks.size} ${tr("首", "tracks")}")
                    Button(onClick = {
                        detail = null
                        selection = setOf()
                    }) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = null)
                        Text(tr("返回", "Back"))
                    }
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = {
                    EngineHolder.playGroup(actionTracks)
                }) {
                    Icon(Icons.Filled.PlayArrow, contentDescription = null)
                    Text(tr("播放整组", "Play group"))
                }
                Button(onClick = { EngineHolder.enqueue(actionTracks) }) {
                    Icon(Icons.AutoMirrored.Filled.QueueMusic, contentDescription = null)
                    Text(tr("整组入队", "Enqueue group"))
                }
            }
        }

        if (selection.isNotEmpty()) {
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                androidx.compose.material3.TextButton(onClick = {
                    actionTracks.firstOrNull { it in selection }?.let { EngineHolder.playItem(it) }
                    selection = setOf()
                }) { Text(tr("播放", "Play")) }
                androidx.compose.material3.TextButton(onClick = {
                    EngineHolder.importFiles(actionTracks.filter { it in selection })
                    selection = setOf()
                }) { Text(tr("加入队列", "Add to queue")) }
                androidx.compose.material3.TextButton(onClick = {
                    selection.forEach { FavoritesStore.toggle(context, it) }
                    selection = setOf()
                }) { Text(tr("收藏", "Favorite")) }
                androidx.compose.material3.TextButton(onClick = {
                    LibraryStore.removeItems(context, selection)
                    selection = setOf()
                }) { Text(tr("移除", "Remove")) }
                androidx.compose.material3.TextButton(onClick = { selection = setOf() }) {
                    Text(tr("取消", "Cancel"))
                }
            }
        }

        if (currentDetail != null || tab == 0 || tab == 5) {
            LibraryTrackList(
                tracks = actionTracks,
                metadata = metadata,
                covers = covers,
                selection = selection,
                gridMode = gridMode,
                listState = listState,
                onToggle = { path, longClick ->
                    if (longClick || selection.isNotEmpty()) {
                        selection = if (path in selection) selection - path else selection + path
                    } else {
                        EngineHolder.playFromLibrary(path)
                    }
                },
            )
        } else {
            LazyColumn(state = listState, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (gridMode) {
                    items(groups.chunked(2)) { rowItems ->
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            rowItems.forEach { (name, tracks) ->
                                Column(
                                    modifier = Modifier
                                        .weight(1f)
                                        .combinedClickable(onClick = {
                                            detail = name to tracks
                                            selection = setOf()
                                        })
                                        .padding(8.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                ) {
                                    LibraryCover(tracks.first(), covers[tracks.first()], 96.dp)
                                    Text("$name\n${tracks.size} ${tr("首", "tracks")}", maxLines = 2)
                                }
                            }
                            if (rowItems.size == 1) {
                                androidx.compose.foundation.layout.Spacer(Modifier.weight(1f))
                            }
                        }
                    }
                } else {
                    items(groups) { (name, tracks) ->
                        Button(
                            onClick = {
                                detail = name to tracks
                                selection = setOf()
                            },
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text("$name (${tracks.size} ${tr("首", "tracks")})")
                        }
                    }
                }
            }
        }
    }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun LibraryHomeRow(
    label: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    onClick: () -> Unit,
) {
    ListItem(
        headlineContent = { Text(label) },
        leadingContent = { Icon(icon, contentDescription = null) },
        trailingContent = { Icon(Icons.Filled.ChevronRight, contentDescription = null) },
        modifier = Modifier.combinedClickable(onClick = onClick),
    )
    HorizontalDivider(thickness = 0.5.dp)
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun LibraryTrackList(
    tracks: List<String>,
    metadata: Map<String, uniffi.tuneux_ffilayerx.TrackMetadata>,
    covers: Map<String, android.graphics.Bitmap?>,
    selection: Set<String>,
    gridMode: Boolean,
    listState: androidx.compose.foundation.lazy.LazyListState,
    onToggle: (String, Boolean) -> Unit,
) {
    LazyColumn(state = listState, verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (gridMode) {
            items(tracks.chunked(2)) { rowItems ->
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    rowItems.forEach { path ->
                        Column(
                            modifier = Modifier
                                .weight(1f)
                                .combinedClickable(
                                    onClick = { onToggle(path, false) },
                                    onLongClick = { onToggle(path, true) },
                                )
                                .background(
                                    if (path in selection) MaterialTheme.colorScheme.secondaryContainer
                                    else androidx.compose.ui.graphics.Color.Transparent,
                                )
                                .padding(8.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            LibraryCover(path, covers[path], 96.dp)
                            Text(
                                displayTitle(path, metadata, tr("未在播放", "Not playing")),
                                maxLines = 2,
                                color = if (path in selection) MaterialTheme.colorScheme.onSecondaryContainer
                                else androidx.compose.ui.graphics.Color.Unspecified,
                            )
                        }
                    }
                    if (rowItems.size == 1) {
                        androidx.compose.foundation.layout.Spacer(Modifier.weight(1f))
                    }
                }
            }
        } else {
            items(tracks) { path ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .combinedClickable(
                            onClick = { onToggle(path, false) },
                            onLongClick = { onToggle(path, true) },
                        )
                        .background(
                            if (path in selection) MaterialTheme.colorScheme.secondaryContainer
                            else androidx.compose.ui.graphics.Color.Transparent,
                        )
                        .padding(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    LibraryCover(path, covers[path], 48.dp)
                    Column(modifier = Modifier.padding(start = 8.dp)) {
                        Text(
                            displayTitle(path, metadata, tr("未在播放", "Not playing")),
                            maxLines = 1,
                            color = if (path in selection) MaterialTheme.colorScheme.onSecondaryContainer
                            else androidx.compose.ui.graphics.Color.Unspecified,
                        )
                        Text(
                            metadata[path]?.artist ?: tr("未知艺术家", "Unknown artist"),
                            style = MaterialTheme.typography.bodySmall,
                            color = if (path in selection) MaterialTheme.colorScheme.onSecondaryContainer
                            else androidx.compose.ui.graphics.Color.Unspecified,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun LibraryCover(item: String, cover: android.graphics.Bitmap?, size: androidx.compose.ui.unit.Dp) {
    androidx.compose.runtime.LaunchedEffect(item) { LibraryStore.ensureCover(item) }
    if (cover != null) {
        androidx.compose.foundation.Image(
            bitmap = cover.asImageBitmap(),
            contentDescription = tr("封面", "Cover"),
            modifier = Modifier.width(size).height(size),
        )
    } else {
        Box(
            modifier = Modifier
                .width(size)
                .height(size)
                .background(MaterialTheme.colorScheme.secondaryContainer),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Filled.MusicNote, contentDescription = null)
        }
    }
}

fun rememberGroups(
    isZh: Boolean,
    tab: Int,
    playlist: List<String>,
    metadata: Map<String, uniffi.tuneux_ffilayerx.TrackMetadata>,
    genres: Map<String, String>,
    sortNames: Boolean,
): List<Pair<String, List<String>>> {
    val map = LinkedHashMap<String, MutableList<String>>()
    playlist.forEach { item ->
        val meta = metadata[item]
        val key = when (tab) {
            1 -> meta?.album ?: tr(isZh, "未知专辑", "Unknown album")
            2 -> meta?.artist ?: tr(isZh, "未知艺术家", "Unknown artist")
            3 -> genres[item] ?: tr(isZh, "未知流派", "Unknown genre")
            else -> item.substringBeforeLast('/', tr(isZh, "（根目录）", "(root)"))
        }
        map.getOrPut(key) { mutableListOf() }.add(item)
    }
    val entries = if (sortNames) map.entries.sortedBy { it.key } else map.entries
    return entries.map { it.key to it.value }
}
