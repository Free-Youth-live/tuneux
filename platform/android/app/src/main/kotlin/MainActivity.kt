// Compose 多页面壳：媒体库 / 正在播放 / 队列 / 设置 / 音效 / 频谱。
// 引擎由 PlaybackService 持有；Activity 只读 StateFlow，重建不影响播放。
package tuneux.android.stage0

import android.Manifest
import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import kotlin.math.roundToInt
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.QueueMusic
import androidx.compose.material.icons.automirrored.outlined.QueueMusic
import androidx.compose.material.icons.filled.DragHandle
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.filled.FavoriteBorder
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.LibraryMusic
import androidx.compose.material.icons.filled.Repeat
import androidx.compose.material.icons.filled.RepeatOne
import androidx.compose.material.icons.filled.Shuffle
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.BarChart
import androidx.compose.material.icons.filled.CreateNewFolder
import androidx.compose.material.icons.filled.SkipNext
import androidx.compose.material.icons.filled.SkipPrevious
import androidx.compose.material.icons.outlined.LibraryMusic
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.BarChart
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import java.io.File
import tuneux.android.stage0.ui.*

class MainActivity : ComponentActivity() {
    /// 目录导入接受音频与可取音轨的视频容器；其余文件不进队列。
    private val PLAYABLE_EXTS = MediaTypes.PLAYABLE_EXTS

    private val notificationPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

    private val mediaPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (granted) {
                MediaStoreLoader.loadAll(this)
            }
        }

    /// 手动全库扫描：权限已授则直接扫，否则走运行时申请（回调内扫）。
    private fun rescanLibrary() {
        val perm = if (Build.VERSION.SDK_INT >= 33) {
            Manifest.permission.READ_MEDIA_AUDIO
        } else {
            Manifest.permission.READ_EXTERNAL_STORAGE
        }
        if (checkSelfPermission(perm) == android.content.pm.PackageManager.PERMISSION_GRANTED) {
            MediaStoreLoader.loadAll(this)
        } else {
            mediaPermission.launch(perm)
        }
    }

    // SAF 目录授权：浏览器只读，申请并持久化读取权限后递归枚举。
    private val openTree =
        registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
            if (uri == null) return@registerForActivityResult
            val granted = runCatching {
                contentResolver.takePersistableUriPermission(
                    uri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION,
                )
            }.isSuccess
            if (!granted) {
                android.widget.Toast.makeText(
                    applicationContext,
                    if (SettingsStore.lang(this) == "zh") "目录读取权限保存失败，请重新授权" else "Could not persist directory access. Please try again.",
                    android.widget.Toast.LENGTH_LONG,
                ).show()
                return@registerForActivityResult
            }
            // 登记为文件浏览器可见根目录（系统授权目录 = 系统让看的内容）。
            SafRoots.add(this, uri.toString())
            // 枚举移后台线程：递归整棵树 + 音频扩展过滤（历史缺陷：只列选中目录
            // 的直属文件、不递归、不过滤——子目录里的歌全漏，封面/文本混进队列）。
            Thread {
                val files = mutableListOf<String>()
                androidx.documentfile.provider.DocumentFile.fromTreeUri(this, uri)
                    ?.let { collectAudio(it, files, 0) }
                android.util.Log.i("tuneux-engine", "saf import: files=${files.size} target=${if (importTargetQueue) "queue" else "library"}")
                if (importTargetQueue) {
                    EngineHolder.importFiles(files)
                } else {
                    LibraryStore.addItems(applicationContext, files)
                }
            }.start()
        }

    /// SAF 导入目的地：false = 媒体库（默认），true = 播放队列。
    private var importTargetQueue = false

    /// 递归收集可播音源（.cue 由导入端展开分轨）；深度上限防病态目录树。
    private fun collectAudio(
        doc: androidx.documentfile.provider.DocumentFile,
        out: MutableList<String>,
        depth: Int,
    ) {
        if (depth > 32) return
        doc.listFiles().forEach { child ->
            if (child.isDirectory) {
                collectAudio(child, out, depth + 1)
            } else if (child.isFile) {
                val ext = child.name?.substringAfterLast('.', "")?.lowercase() ?: ""
                if (ext in PLAYABLE_EXTS) out.add(child.uri.toString())
            }
        }
    }

    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        android.util.Log.i(
            "tuneux-engine",
            "newIntent: hash=${intent.hasExtra("hash")} m3uImport=${intent.hasExtra("m3u_import")} m3uExport=${intent.hasExtra("m3u_export")}",
        )
        // 验证钩子：--es hash <路径> 计算解码一致性指纹。
        intent.getStringExtra("hash")?.let { path ->
            Thread {
                val result = runCatching {
                    val fp = uniffi.tuneux_ffilayerx.decodeFingerprint(path)
                    "hash=${fp.hash} samples=${fp.samples} rate=${fp.sampleRate} ch=${fp.channels} dur=${fp.durationS}"
                }
                android.util.Log.i("tuneux-engine", "fingerprint: ${result.getOrNull() ?: "FAILED ${result.exceptionOrNull()}"}")
            }.start()
        }
        intent.getStringExtra("m3u_import")?.let { item ->
            Thread {
                val result = runCatching { M3uStore.read(applicationContext, item) }
                result.onSuccess { EngineHolder.replacePlaylist(it.items, applicationContext) }
                android.util.Log.i(
                    "tuneux-engine",
                    "m3u import: items=${result.getOrNull()?.items?.size} skipped=${result.getOrNull()?.skipped} error=${result.exceptionOrNull()}",
                )
            }.start()
        }
        intent.getStringExtra("m3u_export")?.let { item ->
            Thread {
                val result = runCatching {
                    M3uStore.write(applicationContext, item, EngineHolder.playlist.value)
                }
                android.util.Log.i("tuneux-engine", "m3u export: ok=${result.isSuccess} error=${result.exceptionOrNull()}")
            }.start()
        }
    }

    /// 回到前台时补启动 Service：用户从通知「停止」或划掉任务后 Service 会销毁
    /// 引擎，而 Activity 若仍存活则不会再走 onCreate → 播放操作静默失败
    /// 。引擎已在时 startForegroundService 无害。
    override fun onStart() {
        super.onStart()
        if (EngineHolder.engine == null) {
            startForegroundService(Intent(this, PlaybackService::class.java))
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // 前台 Service 持引擎；API 33+ 通知权限按系统规范运行时申请。
        if (Build.VERSION.SDK_INT >= 33) {
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
            mediaPermission.launch(Manifest.permission.READ_MEDIA_AUDIO)
        } else {
            mediaPermission.launch(Manifest.permission.READ_EXTERNAL_STORAGE)
        }
        startForegroundService(Intent(this, PlaybackService::class.java))
        // 冷启动也走同一验证钩子（hash 对拍等）。
        onNewIntent(intent)

        // 界面状态流以持久值初始化，设置变更后立即驱动重组。
        SettingsStore.colorModeFlow.value = SettingsStore.colorMode(this)
        SettingsStore.barStyleFlow.value = SettingsStore.barStyle(this)
        SettingsStore.drawModeFlow.value = SettingsStore.drawMode(this)
        SettingsStore.vuFaceFlow.value = SettingsStore.vuFace(this)
        SettingsStore.meterReferenceDbFlow.value = SettingsStore.meterReferenceDb(this)
        EffectsStore.load(this)
        setContent {
            // 终端原生配色：默认深色（对齐桌面深色终端的黑底白字观感），
            // 设置里可切浅色 / 跟随系统；其它主题后续批次移植。
            val colorMode by SettingsStore.colorModeFlow.collectAsState()
            val darkTheme = when (colorMode) {
                "light" -> false
                "system" -> androidx.compose.foundation.isSystemInDarkTheme()
                else -> true
            }
            MaterialTheme(
                colorScheme = terminalColorScheme(darkTheme),
            ) {
                var page by rememberSaveable { mutableIntStateOf(0) }
                val snap by EngineHolder.snapshot.collectAsState()
                val currentPath by EngineHolder.currentPath.collectAsState()
                // CUE 分轨：引擎 position 为源文件绝对时间轴，界面进度按区间起点换算。
                val playPosition = ((snap?.positionS ?: 0.0) - CueLoader.cueStart(currentPath))
                    .coerceAtLeast(0.0)
                val playlist by EngineHolder.playlist.collectAsState()
                val library by LibraryStore.items.collectAsState()
                val sampleDir = getExternalFilesDir(null) ?: filesDir

                // 语言：中文 / English（持久化，影响导航与设置文案）。
                var lang by androidx.compose.runtime.remember {
                    androidx.compose.runtime.mutableStateOf(SettingsStore.lang(this@MainActivity))
                }
                val metadata by LibraryStore.metadata.collectAsState()
                androidx.compose.runtime.LaunchedEffect(playlist, library) {
                    (playlist + library).distinct().forEach { LibraryStore.ensure(it) }
                }

                val assets by NowPlayingStore.assets.collectAsState()
                androidx.compose.runtime.LaunchedEffect(currentPath) {
                    currentPath?.let { NowPlayingStore.load(it) }
                }

                // 平板 / 大折叠横屏布局之上的全屏页面（抽屉与菜单入口）；返回键先关页面。
                var tabletOverlay by androidx.compose.runtime.remember {
                    androidx.compose.runtime.mutableStateOf<String?>(null)
                }
                androidx.activity.compose.BackHandler(enabled = tabletOverlay != null) { tabletOverlay = null }
                androidx.compose.foundation.layout.BoxWithConstraints {
                    // 平板与大折叠横屏（`20261220_004` §四）：PC 同骨架布局；其余形态走下面的原有分支。
                    if (isTabletLandscape(maxWidth.value, maxHeight.value)) {
                        Box(modifier = Modifier.fillMaxSize()) {
                            TabletLayout(
                                modifier = Modifier.fillMaxSize(),
                                actions = TabletActions(
                                    onOpenPlayer = { tabletOverlay = "player" },
                                    onOpenBrowser = { tabletOverlay = "browser" },
                                    onOpenSettings = { tabletOverlay = "settings" },
                                    onOpenEffects = { tabletOverlay = "effects" },
                                    onImportLibrary = {
                                        importTargetQueue = false
                                        openTree.launch(null)
                                    },
                                    onRescanLibrary = { rescanLibrary() },
                                    onImportQueue = {
                                        importTargetQueue = true
                                        openTree.launch(null)
                                    },
                                ),
                                overlayOpen = tabletOverlay != null,
                            )
                            tabletOverlay?.let { page ->
                                TabletOverlay(
                                    page = page,
                                    onBack = { tabletOverlay = null },
                                    title = displayTitle(currentPath, metadata, tr("未在播放", "Not playing")),
                                    position = playPosition,
                                    duration = snap?.durationS ?: 0.0,
                                    playing = snap?.playing == true,
                                    assets = assets,
                                    lang = lang,
                                    onLangChange = {
                                        lang = it
                                        SettingsStore.setLang(this@MainActivity, it)
                                    },
                                    sampleDir = sampleDir,
                                    onOpenTree = {
                                        importTargetQueue = false
                                        openTree.launch(null)
                                    },
                                )
                            }
                        }
                        return@BoxWithConstraints
                    }
                    val expanded = maxWidth >= 840.dp
                    if (expanded) {
                        // Expanded（平板/折叠展开）：左侧导航轨 + 双栏（列表 + 正在播放）。
                        Row {
                            NavigationRail {
                                NavigationRailItem(
                                    selected = page == 0,
                                    onClick = { page = 0 },
                                    icon = {
                                        Icon(
                                            if (page == 0) Icons.Filled.LibraryMusic else Icons.Outlined.LibraryMusic,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "媒体库" else "Library") },
                                )
                                NavigationRailItem(
                                    selected = page == 1,
                                    onClick = { page = 1 },
                                    icon = {
                                        Icon(
                                            if (page == 1) Icons.Filled.PlayArrow else Icons.Outlined.PlayArrow,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "正在播放" else "Playing") },
                                )
                                NavigationRailItem(
                                    selected = page == 2,
                                    onClick = { page = 2 },
                                    icon = {
                                        Icon(
                                            if (page == 2) Icons.AutoMirrored.Filled.QueueMusic else Icons.AutoMirrored.Outlined.QueueMusic,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "播放列表" else "Playlist") },
                                )
                                NavigationRailItem(
                                    selected = page == 5,
                                    onClick = { page = 5 },
                                    icon = {
                                        Icon(
                                            if (page == 5) Icons.Filled.BarChart else Icons.Outlined.BarChart,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "频谱" else "Spectrum") },
                                )
                                // 设置固定压底：其余条目在上，中间留弹性空白。
                                androidx.compose.foundation.layout.Spacer(Modifier.weight(1f))
                                NavigationRailItem(
                                    selected = page == 3,
                                    onClick = { page = 3 },
                                    icon = {
                                        Icon(
                                            if (page == 3) Icons.Filled.Settings else Icons.Outlined.Settings,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "设置" else "Settings") },
                                )
                            }
                            when (page) {
                                0 -> MediaLibraryPage(
                                    modifier = Modifier.weight(1f),
                                    library = library,
                                    metadata = metadata,
                                    onOpenTree = {
                                        importTargetQueue = false
                                        openTree.launch(null)
                                    },
                                    onRescan = { rescanLibrary() },
                                    onOpenQueue = { page = 2 },
                                )
                                1 -> NowPlayingPage(
                                    modifier = Modifier.weight(1f),
                                    title = displayTitle(currentPath, metadata, tr("未在播放", "Not playing")),
                                    position = playPosition,
                                    duration = snap?.durationS ?: 0.0,
                                    playing = snap?.playing == true,
                                    assets = assets,
                                    onNavigate = { page = it },
                                )
                                2 -> PlaylistPage(
                                    modifier = Modifier.weight(1f),
                                    playlist = playlist,
                                    currentPath = currentPath,
                                    metadata = metadata,
                                    onOpenTree = {
                                        importTargetQueue = true
                                        openTree.launch(null)
                                    },
                                )
                                3 -> SettingsPage(
                                    modifier = Modifier.weight(1f),
                                    lang = lang,
                                    onLangChange = {
                                        lang = it
                                        SettingsStore.setLang(this@MainActivity, it)
                                    },
                                    onOpenEffects = { page = 4 },
                                    sampleDir = sampleDir,
                                    onOpenTree = {
                                        importTargetQueue = false
                                        openTree.launch(null)
                                    },
                                )
                                4 -> EffectsPage(modifier = Modifier.weight(1f))
                                else -> VisualizationPage(
                                    modifier = Modifier.weight(1f),
                                    onBack = { page = 1 },
                                )
                            }
                            if (page == 0 || page == 2) {
                                NowPlayingPage(
                                    modifier = Modifier.weight(1f),
                                    title = displayTitle(currentPath, metadata, tr("未在播放", "Not playing")),
                                    position = playPosition,
                                    duration = snap?.durationS ?: 0.0,
                                    playing = snap?.playing == true,
                                    assets = assets,
                                    onNavigate = { page = it },
                                )
                            }
                        }
                        return@BoxWithConstraints
                    }

                val foldingInfo by androidx.window.layout.WindowInfoTracker
                    .getOrCreate(this@MainActivity)
                    .windowLayoutInfo(this@MainActivity)
                    .collectAsState(initial = null)
                val tabletop = foldingInfo?.displayFeatures?.any { feature ->
                    feature is androidx.window.layout.FoldingFeature &&
                        feature.state == androidx.window.layout.FoldingFeature.State.HALF_OPENED &&
                        feature.orientation == androidx.window.layout.FoldingFeature.Orientation.HORIZONTAL
                } == true

                val mediumTwoPane = maxWidth >= 600.dp && maxWidth < 840.dp && (page == 0 || page == 2)

                val isLandscape = maxWidth > maxHeight
                val rotation = this@MainActivity.windowManager.defaultDisplay.getRotation()
                val showRail = isLandscape && !expanded
                // 布局日志只在形态变化时打一次（历史缺陷：写在组合体里，
                // 快照每 100ms 更新触发重组 → 每秒约 10 行刷屏）。
                androidx.compose.runtime.LaunchedEffect(expanded, isLandscape, rotation, mediumTwoPane) {
                    android.util.Log.i("tuneux-engine", "layout: w=$maxWidth h=$maxHeight expanded=$expanded landscape=$isLandscape rotation=$rotation showRail=$showRail")
                }
                // 横屏方向：导航轨固定落在充电口一侧——90° 旋转时充电口在右、
                // 270° 时在左（竖屏底栏本身即在充电口一侧，无需处理）。
                val railOnRight = rotation == android.view.Surface.ROTATION_90

                Scaffold(
                    bottomBar = {
                        Column {
                                // 迷你条仅竖屏显示：横屏下与导航轨的「正在播放」入口
                                // 功能重叠，且横贯底部挡住可视化页与轨底「设置」按钮。
                                if (!isLandscape && !mediumTwoPane && currentPath != null && page != 1) {
                                    MiniPlayerBar(
                                        title = displayTitle(currentPath, metadata, tr("未在播放", "Not playing")),
                                        playing = snap?.playing == true,
                                        assets = assets,
                                        onOpen = { page = 1 },
                                    )
                                }
                                if (!isLandscape) {
                                NavigationBar {
                                    NavigationBarItem(
                                        selected = page == 0,
                                        onClick = { page = 0 },
                                        icon = {
                                        Icon(
                                            if (page == 0) Icons.Filled.LibraryMusic else Icons.Outlined.LibraryMusic,
                                            contentDescription = null,
                                        )
                                    },
                                        label = { Text(if (lang == "zh") "媒体库" else "Library") },
                                    )
                                    NavigationBarItem(
                                        selected = page == 1,
                                        onClick = { page = 1 },
                                        icon = {
                                        Icon(
                                            if (page == 1) Icons.Filled.PlayArrow else Icons.Outlined.PlayArrow,
                                            contentDescription = null,
                                        )
                                    },
                                        label = { Text(if (lang == "zh") "正在播放" else "Playing") },
                                    )
                                    NavigationBarItem(
                                        selected = page == 2,
                                        onClick = { page = 2 },
                                        icon = {
                                        Icon(
                                            if (page == 2) Icons.AutoMirrored.Filled.QueueMusic else Icons.AutoMirrored.Outlined.QueueMusic,
                                            contentDescription = null,
                                        )
                                    },
                                        label = { Text(if (lang == "zh") "播放列表" else "Playlist") },
                                    )
                                    NavigationBarItem(
                                        selected = page == 5,
                                        onClick = { page = 5 },
                                        icon = {
                                            Icon(
                                                if (page == 5) Icons.Filled.BarChart else Icons.Outlined.BarChart,
                                                contentDescription = null,
                                            )
                                        },
                                        label = { Text(if (lang == "zh") "频谱" else "Spectrum") },
                                    )
                                    NavigationBarItem(
                                        selected = page == 3,
                                        onClick = { page = 3 },
                                        icon = {
                                            Icon(
                                                if (page == 3) Icons.Filled.Settings else Icons.Outlined.Settings,
                                                contentDescription = null,
                                            )
                                        },
                                        label = { Text(if (lang == "zh") "设置" else "Settings") },
                                    )
                                }
                            }
                        }
                    },
                ) { padding ->
                    Box(modifier = Modifier.fillMaxWidth()) {
                        Box(
                            modifier = Modifier.padding(
                                start = if (showRail && !railOnRight) 96.dp else 0.dp,
                                end = if (showRail && railOnRight) 96.dp else 0.dp,
                            ),
                        ) {
                            when (page) {
                        0 -> if (mediumTwoPane) {
                            Row {
                                MediaLibraryPage(
                                    modifier = Modifier.weight(1f),
                                    library = library,
                                    metadata = metadata,
                                    onOpenTree = {
                                        importTargetQueue = false
                                        openTree.launch(null)
                                    },
                                    onRescan = { rescanLibrary() },
                                    onOpenQueue = { page = 2 },
                                )
                                NowPlayingPage(
                                    modifier = Modifier.weight(1f),
                                    title = displayTitle(currentPath, metadata, tr("未在播放", "Not playing")),
                                    position = playPosition,
                                    duration = snap?.durationS ?: 0.0,
                                    playing = snap?.playing == true,
                                    assets = assets,
                                    onNavigate = { page = it },
                                )
                            }
                        } else {
                            MediaLibraryPage(
                                modifier = Modifier.padding(padding),
                                library = library,
                                metadata = metadata,
                                onOpenTree = {
                                    importTargetQueue = false
                                    openTree.launch(null)
                                },
                                onRescan = { rescanLibrary() },
                                onOpenQueue = { page = 2 },
                            )
                        }
                        1 -> {
                            val assets by NowPlayingStore.assets.collectAsState()
                            androidx.compose.runtime.LaunchedEffect(currentPath) {
                                currentPath?.let { NowPlayingStore.load(it) }
                            }
                            NowPlayingPage(
                                modifier = Modifier.padding(padding),
                                title = displayTitle(currentPath, metadata, tr("未在播放", "Not playing")),
                                position = playPosition,
                                duration = snap?.durationS ?: 0.0,
                                playing = snap?.playing == true,
                                assets = assets,
                                    onNavigate = { page = it },
                                tabletop = tabletop,
                            )
                        }
                        2 -> if (mediumTwoPane) {
                            Row {
                                PlaylistPage(
                                    modifier = Modifier.weight(1f),
                                    playlist = playlist,
                                    currentPath = currentPath,
                                    metadata = metadata,
                                    onOpenTree = {
                                        importTargetQueue = true
                                        openTree.launch(null)
                                    },
                                )
                                NowPlayingPage(
                                    modifier = Modifier.weight(1f),
                                    title = displayTitle(currentPath, metadata, tr("未在播放", "Not playing")),
                                    position = playPosition,
                                    duration = snap?.durationS ?: 0.0,
                                    playing = snap?.playing == true,
                                    assets = assets,
                                    onNavigate = { page = it },
                                )
                            }
                        } else {
                            PlaylistPage(
                                modifier = Modifier.padding(padding),
                                playlist = playlist,
                                currentPath = currentPath,
                                metadata = metadata,
                                onOpenTree = {
                                    importTargetQueue = true
                                    openTree.launch(null)
                                },
                            )
                        }
                        3 -> SettingsPage(
                            modifier = Modifier.padding(padding),
                            lang = lang,
                            onLangChange = {
                                lang = it
                                SettingsStore.setLang(this@MainActivity, it)
                            },
                            onOpenEffects = { page = 4 },
                            sampleDir = sampleDir,
                            onOpenTree = {
                                importTargetQueue = false
                                openTree.launch(null)
                            },
                        )
                        4 -> EffectsPage(modifier = Modifier.padding(padding))
                        else -> VisualizationPage(
                            modifier = Modifier.padding(padding),
                            onBack = { page = 1 },
                        )
                    }
                        }
                        if (showRail) {
                            // 横屏导航轨：90° 在左、270° 在右（按屏幕边缘对齐）。
                            NavigationRail(
                                modifier = Modifier
                                    .align(if (railOnRight) Alignment.CenterEnd else Alignment.CenterStart)
                                    .width(96.dp)
                                    .fillMaxHeight(),
                            ) {
                                NavigationRailItem(
                                    selected = page == 0,
                                    onClick = { page = 0 },
                                    icon = {
                                        Icon(
                                            if (page == 0) Icons.Filled.LibraryMusic else Icons.Outlined.LibraryMusic,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "媒体库" else "Library") },
                                )
                                NavigationRailItem(
                                    selected = page == 1,
                                    onClick = { page = 1 },
                                    icon = {
                                        Icon(
                                            if (page == 1) Icons.Filled.PlayArrow else Icons.Outlined.PlayArrow,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "正在播放" else "Playing") },
                                )
                                NavigationRailItem(
                                    selected = page == 2,
                                    onClick = { page = 2 },
                                    icon = {
                                        Icon(
                                            if (page == 2) Icons.AutoMirrored.Filled.QueueMusic else Icons.AutoMirrored.Outlined.QueueMusic,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "播放列表" else "Playlist") },
                                )
                                NavigationRailItem(
                                    selected = page == 5,
                                    onClick = { page = 5 },
                                    icon = {
                                        Icon(
                                            if (page == 5) Icons.Filled.BarChart else Icons.Outlined.BarChart,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "频谱" else "Spectrum") },
                                )
                                // 设置固定压底：其余条目在上，中间留弹性空白。
                                androidx.compose.foundation.layout.Spacer(Modifier.weight(1f))
                                NavigationRailItem(
                                    selected = page == 3,
                                    onClick = { page = 3 },
                                    icon = {
                                        Icon(
                                            if (page == 3) Icons.Filled.Settings else Icons.Outlined.Settings,
                                            contentDescription = null,
                                        )
                                    },
                                    label = { Text(if (lang == "zh") "设置" else "Settings") },
                                )
                            }
                        }
                    }
                }
                }
            }
        }
    }
}
