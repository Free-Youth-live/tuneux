// 文件浏览器（移动端）：浏览系统授权目录内的全部文件；加入媒体库接受
// 可解码音频与可由 FFmpeg 读取音轨的视频容器，不显示视频画面。
package tuneux.android.stage0.ui

import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.PlaylistAdd
import androidx.compose.material.icons.automirrored.filled.PlaylistPlay
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.documentfile.provider.DocumentFile
import tuneux.android.stage0.EngineHolder
import tuneux.android.stage0.LibraryStore
import tuneux.android.stage0.MediaTypes
import tuneux.android.stage0.M3uStore
import tuneux.android.stage0.SafRoots

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun FileBrowserPage(modifier: Modifier, onClose: () -> Unit) {
    val context = LocalContext.current
    val roots by SafRoots.roots.collectAsState()
    var stack by remember { mutableStateOf<List<DocumentFile>>(emptyList()) }
    var message by remember { mutableStateOf<String?>(null) }
    // 双语标签在组合体内取好：clickable 回调不是 Composable 上下文。
    val titleLabel = tr("浏览设备文件", "Browse device files")
    val addFolderLabel = tr("添加文件夹", "Add folder")
    val emptyLabel = tr("尚未添加文件夹：点右上角添加系统授权目录", "No folders yet: use the top-right button")
    val addedLabel = tr("已加入媒体库", "Added to library")
    val notMediaLabel = tr("非音频/视频文件，不能加入媒体库", "Not an audio/video file; cannot be added")
    val importedTemplate = tr("已导入 %d 首，可在播放列表查看", "Imported %d tracks; open Play queue")
    val importFailedLabel = tr("M3U 导入失败", "Failed to import M3U")
    fun importPlaylist(entry: DocumentFile) {
        val uri = entry.uri.toString()
        Thread {
            val result = runCatching { M3uStore.read(context, uri) }
            android.util.Log.i("tuneux-engine", "m3u browser import: uri=$uri ok=${result.isSuccess} error=${result.exceptionOrNull()}")
            android.os.Handler(android.os.Looper.getMainLooper()).post {
                result.onSuccess {
                    EngineHolder.replacePlaylist(it.items, context)
                    message = importedTemplate.format(it.items.size)
                }.onFailure {
                    message = importFailedLabel
                }
            }
        }.start()
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) {
            runCatching {
                context.contentResolver.takePersistableUriPermission(
                    uri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION,
                )
            }
            SafRoots.add(context, uri.toString())
        }
    }
    val current = stack.lastOrNull()
    val entries = remember(current?.uri) {
        current?.let { dir ->
            runCatching {
                dir.listFiles().sortedWith(compareBy({ !it.isDirectory }, { it.name?.lowercase() ?: "" }))
            }.getOrElse { emptyList() }
        } ?: emptyList()
    }
    Column(modifier = modifier.fillMaxSize()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = { if (stack.isEmpty()) onClose() else stack = stack.dropLast(1) }) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("返回", "Back"))
            }
            Text(current?.name ?: titleLabel, style = MaterialTheme.typography.titleMedium)
            Spacer(Modifier.weight(1f))
            IconButton(onClick = { picker.launch(null) }) {
                Icon(Icons.Filled.CreateNewFolder, contentDescription = addFolderLabel)
            }
        }
        if (current == null) {
            if (roots.isEmpty()) {
                Text(emptyLabel, modifier = Modifier.padding(16.dp))
            }
            LazyColumn(modifier = Modifier.fillMaxWidth().weight(1f)) {
                items(roots) { uri ->
                    val doc = remember(uri) {
                        runCatching { DocumentFile.fromTreeUri(context, android.net.Uri.parse(uri)) }
                            .getOrNull()
                    }
                    ListItem(
                        headlineContent = { Text(doc?.name ?: uri.substringAfterLast('/')) },
                        leadingContent = { Icon(Icons.Filled.Folder, contentDescription = null) },
                        modifier = Modifier.combinedClickable(
                            onClick = { doc?.let { stack = stack + it } },
                            onLongClick = { SafRoots.remove(context, uri) },
                        ),
                    )
                }
            }
        } else {
            LazyColumn(modifier = Modifier.fillMaxWidth().weight(1f)) {
                items(entries) { entry ->
                    val name = entry.name ?: ""
                    val isDir = entry.isDirectory
                    val isAudio = MediaTypes.isAudio(name)
                    val isVideo = MediaTypes.isVideo(name)
                    val isPlayable = MediaTypes.isPlayable(name)
                    val isPlaylist = MediaTypes.isPlaylist(name)
                    ListItem(
                        headlineContent = { Text(name) },
                        leadingContent = {
                            Icon(
                                when {
                                    isDir -> Icons.Filled.Folder
                                    isPlaylist -> Icons.AutoMirrored.Filled.PlaylistPlay
                                    isAudio -> Icons.Filled.MusicNote
                                    isVideo -> Icons.Filled.Movie
                                    else -> Icons.Filled.Description
                                },
                                contentDescription = null,
                            )
                        },
                        trailingContent = {
                            when {
                                isPlaylist -> {
                                    IconButton(onClick = { importPlaylist(entry) }) {
                                        Icon(
                                            Icons.AutoMirrored.Filled.PlaylistAdd,
                                            contentDescription = tr("导入播放列表", "Import playlist"),
                                        )
                                    }
                                }
                                isPlayable -> {
                                    IconButton(onClick = {
                                        EngineHolder.playItem(entry.uri.toString())
                                    }) {
                                        Icon(
                                            Icons.Filled.PlayArrow,
                                            contentDescription = tr("播放", "Play"),
                                        )
                                    }
                                }
                            }
                        },
                        modifier = Modifier.combinedClickable(
                            onClick = {
                                when {
                                    isDir -> stack = stack + entry
                                    isPlaylist -> importPlaylist(entry)
                                    isPlayable -> {
                                        LibraryStore.addItems(context, listOf(entry.uri.toString()))
                                        message = "$addedLabel：$name"
                                    }
                                    else -> message = notMediaLabel
                                }
                            },
                            onLongClick = {
                                when {
                                    isPlaylist -> importPlaylist(entry)
                                    isPlayable -> {
                                        LibraryStore.addItems(context, listOf(entry.uri.toString()))
                                        message = "$addedLabel：$name"
                                    }
                                }
                            },
                        ),
                    )
                }
            }
        }
        message?.let {
            Text(
                it,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            )
        }
    }
}