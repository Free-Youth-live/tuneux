// 平板 / 大折叠横屏布局：骨架与 PC tuneux-max 一致——顶部三栏条（当前曲目 / 频段 / 电平）、
// 左面板（封面 / 媒体库）、播放列表、底部频谱（可切全屏）、功能键栏；控件用 Material 3，
// 一级导航走抽屉。触发规则见 isTabletLandscape；手机与竖屏仍走壳层原有布局。
package tuneux.android.stage0.ui

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.graphics.Typeface
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.window.layout.FoldingFeature
import androidx.window.layout.WindowInfoTracker
import androidx.window.layout.WindowLayoutInfo
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.launch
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
import uniffi.tuneux_ffilayerx.PlaybackSnapshot
import uniffi.tuneux_ffilayerx.TrackMetadata
import kotlin.math.ceil
import kotlin.math.floor

/** 平板 / 大折叠横屏判定（`20261220_004` §四）：横向、短边 ≥600dp、宽 ≥700dp。 */
fun isTabletLandscape(widthDp: Float, heightDp: Float): Boolean =
    widthDp > heightDp && minOf(widthDp, heightDp) >= 600f && widthDp >= 700f

/** 平板布局需要壳层提供的动作：全屏页面与目录导入。 */
class TabletActions(
    val onOpenPlayer: () -> Unit,
    val onOpenBrowser: () -> Unit,
    val onOpenSettings: () -> Unit,
    val onOpenEffects: () -> Unit,
    val onImportLibrary: () -> Unit,
    val onRescanLibrary: () -> Unit,
    val onImportQueue: () -> Unit,
)

internal fun Context.findActivity(): Activity? {
    var ctx: Context = this
    while (ctx is ContextWrapper) {
        if (ctx is Activity) return ctx
        ctx = ctx.baseContext
    }
    return null
}

internal fun toastOnMain(context: Context, text: String) {
    Handler(Looper.getMainLooper()).post {
        Toast.makeText(context, text, Toast.LENGTH_SHORT).show()
    }
}

/** 左右声道平均合并（与 PC 共享渲染同口径）。 */
internal fun mergedSpectrum(snap: PlaybackSnapshot?): FloatArray {
    val left = snap?.spectrumLeft ?: emptyList()
    val right = snap?.spectrumRight ?: emptyList()
    val size = minOf(left.size, right.size)
    return FloatArray(size) { i -> (left[i] + right[i]) / 2f }
}

private fun maxRange(values: FloatArray, start: Int, end: Int): Float {
    var value = 0f
    for (i in start until end) value = maxOf(value, values[i])
    return value
}

/** 低 / 中 / 高三桶各取最大值（三等分频段；平均会把纯音峰值稀释为零）。 */
internal fun bandThirds(values: FloatArray): FloatArray {
    val size = values.size
    if (size == 0) return FloatArray(3)
    val first = size / 3
    val second = size * 2 / 3
    return floatArrayOf(maxRange(values, 0, first), maxRange(values, first, second), maxRange(values, second, size))
}

/** 可视化共用的时间态：峰帽按秒衰减、VU 平滑与残影、字符时间槽；参数与 VisualizationPage 一致。 */
internal class TabletVisualState(val bands: Int) {
    var peaks by mutableStateOf(FloatArray(bands))
    var vuLeft by mutableFloatStateOf(0f)
    var vuRight by mutableFloatStateOf(0f)
    var ghostLeft by mutableFloatStateOf(0f)
    var ghostRight by mutableFloatStateOf(0f)
    var peakLeft by mutableFloatStateOf(0f)
    var peakRight by mutableFloatStateOf(0f)
    var tick by mutableLongStateOf(0L)

    fun reset() {
        peaks = FloatArray(bands)
        vuLeft = 0f
        vuRight = 0f
        ghostLeft = 0f
        ghostRight = 0f
        peakLeft = 0f
        peakRight = 0f
        tick = 0L
    }

    fun advance(dt: Float, merged: FloatArray, left: Float, right: Float, playing: Boolean) {
        val old = peaks
        if (old.size == merged.size) {
            peaks = FloatArray(bands) { i -> maxOf(merged[i], old[i] - 0.6f * dt) }
        }
        vuLeft = smoothLevel(vuLeft, left, dt)
        vuRight = smoothLevel(vuRight, right, dt)
        if (left.isFinite()) peakLeft = maxOf(peakLeft, left.coerceAtLeast(0f))
        if (right.isFinite()) peakRight = maxOf(peakRight, right.coerceAtLeast(0f))
        val ghostFactor = if (dt.isFinite() && dt > 0f) {
            (1f - kotlin.math.exp(-dt / 0.65f)).coerceIn(0f, 1f)
        } else {
            0f
        }
        ghostLeft += (vuLeft - ghostLeft) * ghostFactor
        ghostRight += (vuRight - ghostRight) * ghostFactor
        if (playing) tick++
    }
}

/** 页面可见时每 100ms 推进一次可视化时间态；换曲清零。 */
@Composable
internal fun TabletVisualLoop(state: TabletVisualState, resetKey: String?) {
    val snap by EngineHolder.snapshot.collectAsState()
    val lifecycleOwner = LocalLifecycleOwner.current
    var visible by remember {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
    }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            visible = event.targetState.isAtLeast(Lifecycle.State.RESUMED)
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    LaunchedEffect(resetKey) { state.reset() }
    val latest by rememberUpdatedState(snap)
    LaunchedEffect(visible) {
        var lastNs: Long? = null
        while (visible) {
            val now = System.nanoTime()
            val dt = lastNs?.let { ((now - it) / 1_000_000_000.0).toFloat() } ?: 0f
            lastNs = now
            val current = latest
            state.advance(
                dt,
                mergedSpectrum(current),
                current?.levelLeft ?: 0f,
                current?.levelRight ?: 0f,
                current?.playing == true,
            )
            delay(100)
        }
    }
}

internal data class CharMeterRow(val label: String, val value: Float, val percent: Boolean)

/** 画布内共用的等宽字符画笔与确定性随机源（同时间槽重绘不变）。 */
private class CharGlyphs(density: Float, fontScale: Float, tick: Long) {
    val paint = android.graphics.Paint(
        android.graphics.Paint.ANTI_ALIAS_FLAG or android.graphics.Paint.SUBPIXEL_TEXT_FLAG,
    ).apply {
        typeface = Typeface.MONOSPACE
        textSize = 14f * density * fontScale
    }
    var rng = tick.toULong() + 0x9E3779B97F4A7C15uL

    fun nextRandom(): ULong {
        rng += 0x9E3779B97F4A7C15uL
        var value = rng
        value = (value xor (value shr 30)) * 0xBF58476D1CE4E5B9uL
        value = (value xor (value shr 27)) * 0x94D049BB133111EBuL
        return value xor (value shr 31)
    }

    fun randomChar(pool: List<String>) = pool[(nextRandom() % pool.size.toULong()).toInt()]
}

/** 字符计量条（频段 / 电平）：每行「标签 百分比 + 字符条」，字符池与配色随风格。 */
@Composable
internal fun CharMetersCanvas(
    rows: List<CharMeterRow>,
    tick: Long,
    style: String,
    barColor: Color,
    gridColor: Color,
    modifier: Modifier,
) {
    Canvas(modifier) {
        val canvas = drawContext.canvas.nativeCanvas
        val glyphs = CharGlyphs(density, fontScale, tick)
        val paint = glyphs.paint
        val lineHeight = 20f * density * fontScale
        val charWidth = paint.measureText(if (style == "hanzi") "音" else "M").coerceAtLeast(1f)
        val stylePool = STYLE_POOLS[style] ?: MATRIX_POOL
        rows.forEachIndexed { index, row ->
            val top = index * lineHeight
            val value = if (row.value.isFinite()) row.value.coerceIn(0f, 1f) else 0f
            val prefix = if (row.percent) "${row.label} ${(value * 100).toInt()}% " else "${row.label} "
            paint.color = (if (row.percent) barColor else gridColor).toArgb()
            canvas.drawText(prefix, 0f, top - paint.ascent(), paint)
            val barX = paint.measureText(prefix)
            val meterCols = (((size.width - barX) / charWidth).toInt()).coerceAtLeast(1)
            val active = ceil(value * meterCols).toInt().coerceIn(0, meterCols)
            for (i in 0 until meterCols) {
                val lit = i < active
                val char = when {
                    !lit -> "·"
                    row.percent && style == "matrix" -> glyphs.randomChar(LEVEL_POOL)
                    !row.percent && style == "matrix" -> BAND_POOL[(i * BAND_POOL.size) / meterCols]
                    else -> glyphs.randomChar(stylePool)
                }
                paint.color = (if (lit) barColor else gridColor).toArgb()
                canvas.drawText(char, barX + i * charWidth, top - paint.ascent(), paint)
            }
        }
    }
}

/**
 * 字符频谱画布：每显示列对应一段连续频段并取最大值（与 PC 的 max-pooling 同口径），
 * 柱高 = 能量 × 可用行数，峰帽在上；底部一行 `─` 基线。列数随宽度变化，上限为频段数。
 */
@Composable
internal fun CharSpectrumCanvas(
    merged: FloatArray,
    peaks: FloatArray,
    tick: Long,
    style: String,
    solid: Boolean,
    barColor: Color,
    peakColor: Color,
    gridColor: Color,
    modifier: Modifier,
) {
    Canvas(modifier) {
        val canvas = drawContext.canvas.nativeCanvas
        val glyphs = CharGlyphs(density, fontScale, tick)
        val paint = glyphs.paint
        val lineHeight = 18f * density * fontScale
        val charWidth = paint.measureText(if (style == "hanzi") "音" else "M").coerceAtLeast(1f)
        val cols = (size.width / charWidth).toInt().coerceIn(1, merged.size.coerceAtLeast(1))
        val cellWidth = size.width / cols
        val dataRows = ((size.height / lineHeight).toInt() - 1).coerceAtLeast(2)
        val spectrumTop = size.height - (dataRows + 1) * lineHeight
        val baselineTop = size.height - lineHeight
        val stylePool = STYLE_POOLS[style] ?: MATRIX_POOL
        fun columnValue(values: FloatArray, col: Int): Float {
            if (values.isEmpty()) return 0f
            val start = col * values.size / cols
            val end = ((col + 1) * values.size / cols).coerceAtLeast(start + 1)
            var value = 0f
            for (i in start until end) value = maxOf(value, values[i])
            return value
        }
        fun drawCell(text: String, x: Float, top: Float, color: Color) {
            paint.color = color.toArgb()
            canvas.drawText(text, x, top - paint.ascent(), paint)
        }
        if (merged.isNotEmpty()) {
            if (solid) {
                val fullHeight = (dataRows * lineHeight).coerceAtLeast(1f)
                for (col in 0 until cols) {
                    val barHeight = columnValue(merged, col).coerceIn(0f, 1f) * fullHeight
                    val peakHeight = columnValue(peaks, col).coerceIn(0f, 1f) * fullHeight
                    val x0 = col * cellWidth + 1f
                    val x1 = (col + 1) * cellWidth - 1f
                    paint.color = barColor.toArgb()
                    canvas.drawRect(x0, baselineTop - barHeight, x1, baselineTop, paint)
                    if (peakHeight > barHeight) {
                        paint.color = peakColor.toArgb()
                        canvas.drawRect(x0, baselineTop - peakHeight, x1, baselineTop - barHeight, paint)
                    }
                }
            } else {
                for (row in 0 until dataRows) {
                    val fromBottom = dataRows - row
                    val top = spectrumTop + row * lineHeight
                    for (col in 0 until cols) {
                        val barHeight = ceil(columnValue(merged, col).coerceIn(0f, 1f) * dataRows).toInt()
                        val peakHeight = ceil(columnValue(peaks, col).coerceIn(0f, 1f) * dataRows).toInt()
                        when {
                            peakHeight > 0 && fromBottom == peakHeight ->
                                drawCell(glyphs.randomChar(stylePool), col * cellWidth, top, peakColor)
                            barHeight > 0 && fromBottom <= barHeight ->
                                drawCell(glyphs.randomChar(stylePool), col * cellWidth, top, barColor)
                        }
                    }
                }
            }
        }
        val baselineChar = if (style == "hanzi") "──" else "─"
        for (col in 0 until cols) drawCell(baselineChar, col * cellWidth, baselineTop, gridColor)
    }
}

/** 技术信息行：编码 · 码率 · 采样率 · 位深（与 PC 顶条同口径，缺项跳过）。 */
internal fun techLine(snap: PlaybackSnapshot?, track: TrackMetadata?): String {
    // FFI 的 TrackMetadata 记录暂未带码率，这里只拼编码 · 采样率 · 位深。
    val codec = snap?.srcCodec ?: track?.codecName
    val hz = (snap?.srcSampleRate ?: track?.sampleRate)?.toDouble()
    val bits = snap?.srcBits ?: track?.bitsPerSample
    val rate = hz?.let { value ->
        val kHz = value / 1000.0
        when {
            value >= 1_000_000.0 -> String.format(java.util.Locale.ROOT, "%.1f MHz", value / 1_000_000.0)
            kHz == floor(kHz) -> "${kHz.toInt()} kHz"
            else -> String.format(java.util.Locale.ROOT, "%.1f kHz", kHz)
        }
    }
    return listOfNotNull(codec, rate, bits?.let { "$it bit" }).joinToString(" · ")
}

internal fun formatLong(secs: Double): String {
    val total = secs.toLong().coerceAtLeast(0)
    val hours = total / 3600
    return if (hours > 0) {
        "%d:%02d:%02d".format(hours, (total % 3600) / 60, total % 60)
    } else {
        formatTime(total.toDouble())
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun TabletLayout(modifier: Modifier, actions: TabletActions, overlayOpen: Boolean) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val drawerState = rememberDrawerState(DrawerValue.Closed)
    val snap by EngineHolder.snapshot.collectAsState()
    val currentPath by EngineHolder.currentPath.collectAsState()
    val playlist by EngineHolder.playlist.collectAsState()
    val library by LibraryStore.items.collectAsState()
    val metadata by LibraryStore.metadata.collectAsState()
    val assets by NowPlayingStore.assets.collectAsState()
    LaunchedEffect(currentPath) {
        currentPath?.let { NowPlayingStore.load(it) }
    }
    LaunchedEffect(playlist, library) {
        (playlist + library).distinct().forEach { LibraryStore.ensure(it) }
    }

    var leftPane by rememberSaveable { mutableStateOf("cover") }
    var spectrumVisible by rememberSaveable { mutableStateOf(true) }
    var spectrumFull by rememberSaveable { mutableStateOf(false) }
    var viewMode by rememberSaveable { mutableStateOf("spectrum") }
    var filterRequest by remember { mutableIntStateOf(0) }
    // 系统返回键：先退出全屏频谱，再交给系统；叠页打开时让位给壳层的叠页返回，
    // 否则 BackHandler 按组合逆序生效，返回键会先关掉被叠页挡住的全屏。
    BackHandler(enabled = spectrumFull && !overlayOpen) { spectrumFull = false }

    val visual = remember {
        TabletVisualState(EngineHolder.snapshot.value?.spectrumLeft?.size ?: 256)
    }
    TabletVisualLoop(visual, currentPath)

    val cueStart = remember(currentPath) { CueLoader.cueStart(currentPath) }
    val position = ((snap?.positionS ?: 0.0) - cueStart).coerceAtLeast(0.0)
    val duration = snap?.durationS ?: 0.0
    val playing = snap?.playing == true
    val title = displayTitle(currentPath, metadata, tr("未在播放", "Not playing"))

    // 竖向铰链（折叠展开横放）：左面板与播放列表的分界线对齐铰链。
    val activity = context.findActivity()
    val foldingInfo by remember(activity) {
        if (activity == null) {
            flowOf<WindowLayoutInfo>()
        } else {
            WindowInfoTracker.getOrCreate(context).windowLayoutInfo(activity)
        }
    }.collectAsState(initial = null)
    val hinge = foldingInfo?.displayFeatures?.filterIsInstance<FoldingFeature>()?.firstOrNull()
    var workspaceX by remember { mutableFloatStateOf(0f) }
    val density = LocalDensity.current

    val drawerItems = listOf(
        Triple(Icons.Filled.PlayArrow, tr("正在播放", "Now playing"), actions.onOpenPlayer),
        Triple(Icons.Filled.FolderOpen, tr("浏览设备文件", "Browse device files"), actions.onOpenBrowser),
        Triple(Icons.Filled.GraphicEq, tr("音效", "Effects"), actions.onOpenEffects),
        Triple(Icons.Filled.CreateNewFolder, tr("导入目录到媒体库", "Import folder to library"), actions.onImportLibrary),
        Triple(Icons.Filled.Refresh, tr("重新扫描媒体库", "Rescan library"), actions.onRescanLibrary),
        Triple(Icons.Filled.Settings, tr("设置", "Settings"), actions.onOpenSettings),
    )

    ModalNavigationDrawer(
        drawerState = drawerState,
        drawerContent = {
            ModalDrawerSheet {
                Spacer(Modifier.height(16.dp))
                Text(
                    "tuneux-x",
                    style = MaterialTheme.typography.titleLarge,
                    modifier = Modifier.padding(horizontal = 24.dp),
                )
                Spacer(Modifier.height(8.dp))
                drawerItems.forEach { (icon, label, open) ->
                    NavigationDrawerItem(
                        icon = { Icon(icon, contentDescription = null) },
                        label = { Text(label) },
                        selected = false,
                        onClick = {
                            scope.launch { drawerState.close() }
                            open()
                        },
                        modifier = Modifier.padding(horizontal = 12.dp),
                    )
                }
            }
        },
    ) {
        Scaffold(
            topBar = {
                TabletTopBar(
                    onMenu = { scope.launch { drawerState.open() } },
                    onImportQueue = actions.onImportQueue,
                    onSearch = { filterRequest++ },
                    entries = drawerItems,
                )
            },
            bottomBar = {
                TabletFunctionBar(position = position, duration = duration, playing = playing)
            },
        ) { padding ->
            BoxWithConstraints(modifier.fillMaxSize().padding(padding)) {
                // 底部频谱高度：工作区余量的约三分之一，设上下限避免挤没列表或矮成一条线。
                val spectrumHeight = ((maxHeight - 108.dp) * 0.34f).coerceIn(120.dp, 280.dp)
                val leftWidth: Dp = run {
                    val default = if (maxWidth >= 1000.dp) 320.dp else maxWidth * 0.38f
                    if (hinge != null && hinge.orientation == FoldingFeature.Orientation.VERTICAL && hinge.isSeparating) {
                        val px = ((hinge.bounds.left + hinge.bounds.right) / 2f - workspaceX).coerceAtLeast(0f)
                        with(density) { px.toDp() }.coerceIn(240.dp, maxWidth * 0.6f)
                    } else {
                        default
                    }
                }
                Column(modifier = Modifier.fillMaxSize()) {
                    TabletTopStrip(
                        title = title,
                        currentPath = currentPath,
                        snap = snap,
                        tick = visual.tick,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .weight(1f)
                            .onGloballyPositioned { workspaceX = it.positionInWindow().x },
                    ) {
                        if (spectrumFull) {
                            TabletVisualPanel(
                                modifier = Modifier.weight(1f).fillMaxHeight(),
                                visual = visual,
                                viewMode = viewMode,
                                full = true,
                                onViewMode = { viewMode = it },
                                onToggleFull = { spectrumFull = false },
                                onToggleVisible = null,
                            )
                        } else {
                            TabletLeftPane(
                                modifier = Modifier.width(leftWidth).fillMaxHeight(),
                                pane = leftPane,
                                onPane = { leftPane = it },
                                assets = assets,
                                library = library,
                                metadata = metadata,
                                actions = actions,
                            )
                            VerticalDivider()
                            TabletPlaylist(
                                modifier = Modifier.weight(1f).fillMaxHeight(),
                                playlist = playlist,
                                currentPath = currentPath,
                                metadata = metadata,
                                playing = playing,
                                filterRequest = filterRequest,
                                onImportQueue = actions.onImportQueue,
                            )
                        }
                    }
                    if (spectrumVisible && !spectrumFull) {
                        HorizontalDivider()
                        TabletVisualPanel(
                            modifier = Modifier.fillMaxWidth().height(spectrumHeight),
                            visual = visual,
                            viewMode = viewMode,
                            full = false,
                            onViewMode = { viewMode = it },
                            onToggleFull = { spectrumFull = true },
                            onToggleVisible = { spectrumVisible = false },
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TabletTopBar(
    onMenu: () -> Unit,
    onImportQueue: () -> Unit,
    onSearch: () -> Unit,
    entries: List<Triple<androidx.compose.ui.graphics.vector.ImageVector, String, () -> Unit>>,
) {
    var menuOpen by remember { mutableStateOf(false) }
    TopAppBar(
        title = { Text("tuneux-x", style = MaterialTheme.typography.titleMedium) },
        navigationIcon = {
            IconButton(onClick = onMenu) {
                Icon(Icons.Filled.Menu, contentDescription = tr("菜单", "Menu"))
            }
        },
        actions = {
            IconButton(onClick = onImportQueue) {
                Icon(Icons.Filled.CreateNewFolder, contentDescription = tr("添加文件夹到播放列表", "Add folder to playlist"))
            }
            IconButton(onClick = onSearch) {
                Icon(Icons.Filled.Search, contentDescription = tr("过滤播放列表", "Filter playlist"))
            }
            Box {
                IconButton(onClick = { menuOpen = true }) {
                    Icon(Icons.Filled.MoreVert, contentDescription = tr("更多", "More"))
                }
                DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                    entries.forEach { (_, label, open) ->
                        DropdownMenuItem(
                            text = { Text(label) },
                            onClick = {
                                menuOpen = false
                                open()
                            },
                        )
                    }
                }
            }
        },
    )
}

/** 顶部三栏条：当前曲目（60%）｜频段（15%）｜电平（25%），与 PC 顶条同一分区。 */
@Composable
private fun TabletTopStrip(
    title: String,
    currentPath: String?,
    snap: PlaybackSnapshot?,
    tick: Long,
    modifier: Modifier,
) {
    val metadata by LibraryStore.metadata.collectAsState()
    val barStyle by SettingsStore.barStyleFlow.collectAsState()
    val isZh = SettingsStore.lang(LocalContext.current) == "zh"
    val barColor = MaterialTheme.colorScheme.onSurfaceVariant
    val gridColor = MaterialTheme.colorScheme.outline
    val track = metadata[currentPath]
    val cue = remember(currentPath) { CueLoader.parseEntry(currentPath) }
    // 艺人与专辑只来自文件内部标签：缺失时留空，不以「未知」占位。
    val artist = (cue?.performer ?: track?.artist)?.takeIf { it.isNotBlank() } ?: ""
    val album = (cue?.albumTitle ?: track?.album)?.takeIf { it.isNotBlank() } ?: ""
    val trackNo = cue?.trackNumber?.toString() ?: track?.trackNumber?.toString()
    val bands = bandThirds(mergedSpectrum(snap))
    val bandLabels = if (isZh) listOf("高", "中", "低") else listOf("High", "Mid ", "Low ").map { it.padEnd(4) }
    val stateLabel = if (snap?.playing == true) tr("[播]", "[>]") else tr("[停]", "[.]")
    val body = MaterialTheme.typography.bodySmall
    val tech = techLine(snap, track).ifEmpty { tr("等待播放", "Waiting") }
    Row(
        modifier.height(108.dp).padding(4.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Column(
            modifier = Modifier
                .weight(0.6f)
                .fillMaxHeight()
                .border(1.dp, gridColor)
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalArrangement = Arrangement.SpaceBetween,
        ) {
            Text("$stateLabel $title", style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(tr("表演者：", "Artist: ") + artist, style = body, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                tr("专辑：", "Album: ") + album + (trackNo?.let { " · " + tr("曲号 ", "No. ") + it } ?: ""),
                style = body,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(tech, style = body, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Column(
            modifier = Modifier
                .weight(0.15f)
                .fillMaxHeight()
                .border(1.dp, gridColor)
                .padding(horizontal = 6.dp, vertical = 4.dp),
        ) {
            Text(tr("频段", "Bands"), style = MaterialTheme.typography.labelSmall, color = gridColor)
            CharMetersCanvas(
                rows = listOf(
                    CharMeterRow(bandLabels[0], bands[2], false),
                    CharMeterRow(bandLabels[1], bands[1], false),
                    CharMeterRow(bandLabels[2], bands[0], false),
                ),
                tick = tick,
                style = barStyle,
                barColor = barColor,
                gridColor = gridColor,
                modifier = Modifier.fillMaxWidth().weight(1f),
            )
        }
        Column(
            modifier = Modifier
                .weight(0.25f)
                .fillMaxHeight()
                .border(1.dp, gridColor)
                .padding(horizontal = 6.dp, vertical = 4.dp),
        ) {
            Text(tr("电平", "Level"), style = MaterialTheme.typography.labelSmall, color = gridColor)
            CharMetersCanvas(
                rows = listOf(
                    CharMeterRow("L", snap?.levelLeft ?: 0f, true),
                    CharMeterRow("R", snap?.levelRight ?: 0f, true),
                ),
                tick = tick,
                style = barStyle,
                barColor = barColor,
                gridColor = gridColor,
                modifier = Modifier.fillMaxWidth().weight(1f),
            )
        }
    }
}

/** 左面板：封面 / 媒体库二选一（PC 左面板的封面与浏览器两态）。 */
@Composable
private fun TabletLeftPane(
    modifier: Modifier,
    pane: String,
    onPane: (String) -> Unit,
    assets: NowPlayingAssets,
    library: List<String>,
    metadata: Map<String, TrackMetadata>,
    actions: TabletActions,
) {
    Column(modifier) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            FilterChip(
                selected = pane == "cover",
                onClick = { onPane("cover") },
                label = { Text(tr("封面", "Cover")) },
            )
            FilterChip(
                selected = pane == "library",
                onClick = { onPane("library") },
                label = { Text(tr("媒体库", "Library")) },
            )
        }
        if (pane == "cover") {
            BoxWithConstraints(Modifier.fillMaxSize().padding(16.dp)) {
                // 封面边长取「面板内宽」与「可用高减按钮高度」中的较小者，窄矮面板下不溢出。
                val side = minOf(maxWidth, maxHeight - 56.dp) * 0.92f
                Column(
                    modifier = Modifier.fillMaxSize(),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    NowPlayingCover(assets, Modifier.width(side))
                    TextButton(onClick = actions.onOpenPlayer) {
                        Text(tr("正在播放 · 歌词", "Now playing · Lyrics"))
                    }
                }
            }
        } else {
            MediaLibraryPage(
                modifier = Modifier.fillMaxSize(),
                library = library,
                metadata = metadata,
                onOpenTree = actions.onImportLibrary,
                onRescan = actions.onRescanLibrary,
                onOpenQueue = {},
            )
        }
    }
}

internal data class AlbumHeader(val key: String, val album: String, val artist: String, val count: Int, val total: Double, val complete: Boolean)

/** `groupKey` 非空表示该条目属于一个带组头的专辑段（折叠判断 O(1)，不逐项回溯）。 */
internal data class QueueEntry(val index: Int, val path: String, val header: AlbumHeader?, val groupKey: String?)

/** 按队列顺序排出条目；相邻且同一专辑（≥2 首）的连续段前插一个专辑组头（不重排播放顺序）。 */
internal fun buildQueueEntries(order: List<Int>, playlist: List<String>, metadata: Map<String, TrackMetadata>): List<QueueEntry> {
    class Run(val album: String, val artist: String, val indexes: MutableList<Int> = mutableListOf())
    val runs = mutableListOf<Run>()
    order.forEach { index ->
        val track = metadata[playlist[index]]
        val album = track?.album?.takeIf { it.isNotBlank() } ?: ""
        val last = runs.lastOrNull()
        if (album.isNotBlank() && last != null && last.album == album) {
            last.indexes.add(index)
        } else {
            runs.add(Run(album, track?.artist.orEmpty()).also { it.indexes.add(index) })
        }
    }
    val entries = mutableListOf<QueueEntry>()
    runs.forEach { run ->
        val group = if (run.album.isNotBlank() && run.indexes.size >= 2) {
            val durations = run.indexes.map { metadata[playlist[it]]?.durationS }
            AlbumHeader(
                key = "${run.album}\u0000${run.artist}",
                album = run.album,
                artist = run.artist,
                count = run.indexes.size,
                total = durations.sumOf { it ?: 0.0 },
                complete = durations.all { it != null },
            )
        } else {
            null
        }
        run.indexes.forEachIndexed { position, index ->
            entries.add(QueueEntry(index, playlist[index], if (position == 0) group else null, group?.key))
        }
    }
    return entries
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TabletPlaylist(
    modifier: Modifier,
    playlist: List<String>,
    currentPath: String?,
    metadata: Map<String, TrackMetadata>,
    playing: Boolean,
    filterRequest: Int,
    onImportQueue: () -> Unit,
) {
    val context = LocalContext.current
    // 点击回调不是组合环境：双语文案按语言标志用普通函数版取好。
    val isZh = SettingsStore.lang(context) == "zh"
    var filter by rememberSaveable { mutableStateOf("") }
    var selection by remember { mutableStateOf(setOf<String>()) }
    var collapsed by remember { mutableStateOf(setOf<String>()) }
    var confirmClear by remember { mutableStateOf(false) }
    val focusRequester = remember { FocusRequester() }
    LaunchedEffect(filterRequest) {
        if (filterRequest > 0) focusRequester.requestFocus()
    }
    val notPlaying = tr("未在播放", "Not playing")
    val order = remember(playlist, filter, metadata) {
        playlist.indices.filter { index ->
            val path = playlist[index]
            if (filter.isBlank()) return@filter true
            val meta = metadata[path]
            listOfNotNull(meta?.title, meta?.artist, meta?.album, path).any { it.contains(filter, ignoreCase = true) }
        }
    }
    val entries = remember(order, playlist, metadata) { buildQueueEntries(order, playlist, metadata) }
    val listState = androidx.compose.foundation.lazy.rememberLazyListState()
    LaunchedEffect(currentPath, playlist.size) {
        val row = entries.indexOfFirst { it.path == currentPath }
        if (row >= 0) listState.animateScrollToItem(row)
    }
    val importM3u = rememberM3uImportLauncher(
        onImported = { count ->
            selection = setOf()
            toastOnMain(context, tr(isZh, "已导入 %d 首", "Imported %d tracks").format(count))
        },
        onFailed = { toastOnMain(context, tr(isZh, "M3U 中没有有效路径", "No valid tracks in M3U")) },
    )
    val exportM3u = rememberM3uExportLauncher(
        playlist = playlist,
        onDone = { ok, error ->
            toastOnMain(
                context,
                if (ok) tr(isZh, "M3U 已导出", "M3U exported") else (error ?: tr(isZh, "M3U 导出失败", "Failed to export M3U")),
            )
        },
    )

    Column(modifier) {
        // 面板头：标题 + 操作（窄栏内可横向滚动）+ 过滤框，功能与 PC 播放列表面板头对齐。
        Row(
            modifier = Modifier.fillMaxWidth().padding(start = 12.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(tr("播放列表", "Playlist") + " (${order.size})", style = MaterialTheme.typography.titleSmall)
            Row(
                modifier = Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextButton(onClick = onImportQueue) { Text(tr("加入列表", "Add")) }
                TextButton(onClick = { importM3u.launch(arrayOf("audio/x-mpegurl", "application/x-mpegurl", "text/plain")) }) {
                    Text(tr("导入 M3U", "Import M3U"))
                }
                TextButton(onClick = { exportM3u.launch("tuneux-playlist.m3u") }, enabled = playlist.isNotEmpty()) {
                    Text(tr("导出", "Export"))
                }
                TextButton(onClick = {
                    val saved = PlaylistStore.saveExplicit(
                        context,
                        PlaylistState(playlist, currentPath, EngineHolder.savedPosition()),
                    )
                    toastOnMain(
                        context,
                        if (saved) tr(isZh, "快照已保存", "Snapshot saved") else tr(isZh, "快照保存失败", "Snapshot save failed"),
                    )
                }) { Text(tr("快照", "Snapshot")) }
                if (confirmClear) {
                    TextButton(onClick = {
                        EngineHolder.clearPlaylist()
                        selection = setOf()
                        confirmClear = false
                    }) { Text(tr("确认清空", "Confirm clear")) }
                    TextButton(onClick = { confirmClear = false }) { Text(tr("取消", "Cancel")) }
                } else {
                    TextButton(onClick = { confirmClear = true }, enabled = playlist.isNotEmpty()) {
                        Text(tr("清空列表", "Clear"))
                    }
                }
            }
            OutlinedTextField(
                value = filter,
                onValueChange = { filter = it },
                modifier = Modifier.width(200.dp).focusRequester(focusRequester),
                placeholder = { Text(tr("过滤播放列表", "Filter playlist"), style = MaterialTheme.typography.bodySmall) },
                leadingIcon = { Icon(Icons.Filled.Search, contentDescription = null) },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodySmall,
            )
        }
        if (selection.isNotEmpty()) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                TextButton(onClick = {
                    playlist.firstOrNull { it in selection }?.let { EngineHolder.playNext(it) }
                    selection = setOf()
                }) { Text(tr("下一首", "Play next")) }
                TextButton(onClick = {
                    EngineHolder.enqueue(playlist.filter { it in selection }, playNext = true)
                    selection = setOf()
                }) { Text(tr("入队", "Enqueue")) }
                TextButton(onClick = {
                    EngineHolder.moveItemsToTop(selection)
                    selection = setOf()
                }) { Text(tr("置顶", "To top")) }
                TextButton(onClick = {
                    selection.forEach { FavoritesStore.toggle(context, it) }
                    selection = setOf()
                }) { Text(tr("收藏", "Favorite")) }
                TextButton(onClick = {
                    EngineHolder.removeItems(selection)
                    selection = setOf()
                }) { Text(tr("移除选中", "Remove selected")) }
                TextButton(onClick = { selection = setOf() }) { Text(tr("取消", "Cancel")) }
            }
        }
        if (playlist.isEmpty()) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(tr("播放列表为空", "Playlist is empty"), color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            return
        }
        LazyColumn(
            state = listState,
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(bottom = 8.dp),
        ) {
            items(entries, key = { it.index }) { entry ->
                entry.header?.let { header ->
                    val folded = header.key in collapsed
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(36.dp)
                            .combinedClickable(onClick = {
                                collapsed = if (folded) collapsed - header.key else collapsed + header.key
                            })
                            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f))
                            .padding(horizontal = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(
                            if (folded) Icons.Filled.ExpandMore else Icons.Filled.ExpandLess,
                            contentDescription = null,
                            modifier = Modifier.width(20.dp),
                        )
                        val total = if (header.complete) formatLong(header.total) else "--:--"
                        Text(
                            "${header.album} - ${header.artist} (${tr("${header.count}首", "${header.count} tracks")}) ($total)",
                            style = MaterialTheme.typography.bodyMedium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                val hidden = entry.groupKey != null && entry.groupKey in collapsed
                if (!hidden) {
                    val selected = entry.path == currentPath
                    val inSelection = entry.path in selection
                    val track = metadata[entry.path]
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(44.dp)
                            .combinedClickable(
                                onClick = {
                                    if (selection.isNotEmpty()) {
                                        selection = if (inSelection) selection - entry.path else selection + entry.path
                                    } else {
                                        EngineHolder.playItem(entry.path)
                                    }
                                },
                                onLongClick = {
                                    selection = if (inSelection) selection - entry.path else selection + entry.path
                                },
                            )
                            .background(
                                when {
                                    inSelection -> MaterialTheme.colorScheme.secondaryContainer
                                    selected -> MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.6f)
                                    else -> Color.Transparent
                                },
                            )
                            .padding(horizontal = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            if (selected && playing) "▶" else "${entry.index + 1}",
                            modifier = Modifier.width(40.dp),
                            textAlign = TextAlign.End,
                            style = MaterialTheme.typography.bodyMedium,
                            color = if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(
                            displayTitle(entry.path, metadata, notPlaying),
                            modifier = Modifier.weight(1f),
                            style = MaterialTheme.typography.bodyMedium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            track?.artist.orEmpty(),
                            modifier = Modifier.weight(0.42f).padding(start = 8.dp),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            track?.durationS?.let { formatTime(it) } ?: "--:--",
                            modifier = Modifier.width(56.dp),
                            textAlign = TextAlign.End,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }
    }
}

/** 底部频谱面板：频谱 / 波形 / VU / 测量四态；双击频谱区切全屏（占满左面板与播放列表区域）。 */
@Composable
private fun TabletVisualPanel(
    modifier: Modifier,
    visual: TabletVisualState,
    viewMode: String,
    full: Boolean,
    onViewMode: (String) -> Unit,
    onToggleFull: () -> Unit,
    onToggleVisible: (() -> Unit)?,
) {
    val snap by EngineHolder.snapshot.collectAsState()
    val colorMode by SettingsStore.colorModeFlow.collectAsState()
    val barStyle by SettingsStore.barStyleFlow.collectAsState()
    val drawMode by SettingsStore.drawModeFlow.collectAsState()
    val vuFace by SettingsStore.vuFaceFlow.collectAsState()
    val meterReference by SettingsStore.meterReferenceDbFlow.collectAsState()
    val context = LocalContext.current
    val dark = when (colorMode) {
        "light" -> false
        "system" -> isSystemInDarkTheme()
        else -> true
    }
    val barColor = MaterialTheme.colorScheme.onSurfaceVariant
    val gridColor = MaterialTheme.colorScheme.outline
    val peakColor = if (dark) Color.White else MaterialTheme.colorScheme.tertiary
    val merged = mergedSpectrum(snap)
    Column(modifier) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            TextButton(onClick = {
                onViewMode(
                    when (viewMode) {
                        "spectrum" -> "waveform"
                        "waveform" -> "vu"
                        "vu" -> "meter"
                        else -> "spectrum"
                    },
                )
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
                TextButton(onClick = {
                    val styles = listOf("matrix", "blocks", "ascii", "hanzi")
                    SettingsStore.setBarStyle(context, styles[(styles.indexOf(barStyle) + 1) % styles.size])
                }) { Text("· ${barStyle.uppercase()} ·") }
                TextButton(onClick = {
                    SettingsStore.setDrawMode(context, if (drawMode == "char") "solid" else "char")
                }) { Text(if (drawMode == "char") tr("字符", "Chars") else tr("实心柱", "Solid")) }
            }
            if (viewMode == "vu") {
                TextButton(onClick = {
                    val faces = listOf("auto", "warm", "precision", "amber")
                    SettingsStore.setVuFace(context, faces[(faces.indexOf(vuFace) + 1) % faces.size])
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
            Spacer(Modifier.weight(1f))
            Text(
                if (full) {
                    tr("双击或按返回键退出全屏", "Double-tap or press Back to exit full screen")
                } else {
                    tr("双击频谱区切全屏", "Double-tap the spectrum for full screen")
                },
                style = MaterialTheme.typography.labelSmall,
                color = gridColor,
            )
            TextButton(onClick = onToggleFull) {
                Text(if (full) tr("退出全屏", "Exit full screen") else tr("全屏", "Full screen"))
            }
            if (onToggleVisible != null) {
                IconButton(onClick = onToggleVisible) {
                    Icon(Icons.Filled.KeyboardArrowDown, contentDescription = tr("收起频谱", "Hide spectrum"))
                }
            }
        }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f)
                .pointerInput(Unit) { detectTapGestures(onDoubleTap = { onToggleFull() }) },
        ) {
            when (viewMode) {
                "waveform" -> PcmWaveform(
                    left = snap?.waveformLeft ?: emptyList(),
                    right = snap?.waveformRight ?: emptyList(),
                    lineColor = barColor,
                    gridColor = gridColor,
                    modifier = Modifier.fillMaxSize().padding(horizontal = 12.dp, vertical = 8.dp),
                )
                "vu" -> VuMetersView(
                    left = visual.vuLeft,
                    right = visual.vuRight,
                    ghostLeft = visual.ghostLeft,
                    ghostRight = visual.ghostRight,
                    peakLeft = visual.peakLeft,
                    peakRight = visual.peakRight,
                    face = if (vuFace == "auto") {
                        if (dark) "lcd" else "analog"
                    } else {
                        vuFace
                    },
                    lineColor = barColor,
                    gridColor = gridColor,
                    modifier = Modifier.fillMaxSize().padding(horizontal = 12.dp, vertical = 8.dp),
                )
                "meter" -> MeasurementPage(
                    snapshot = snap,
                    referenceDb = meterReference,
                    onReferenceChange = {
                        SettingsStore.setMeterReferenceDb(context, if (meterReference == -18) -20 else -18)
                    },
                    modifier = Modifier.fillMaxSize(),
                )
                else -> CharSpectrumCanvas(
                    merged = merged,
                    peaks = visual.peaks,
                    tick = visual.tick,
                    style = barStyle,
                    solid = drawMode != "char",
                    barColor = barColor,
                    peakColor = peakColor,
                    gridColor = gridColor,
                    modifier = Modifier.fillMaxSize().padding(horizontal = 12.dp, vertical = 4.dp),
                )
            }
        }
    }
}

/** 功能键栏：上一曲 / 播放暂停 / 停止 / 下一曲、进度与时间、播放顺序、应用内音量。 */
@Composable
private fun TabletFunctionBar(
    position: Double,
    duration: Double,
    playing: Boolean,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    var shuffle by remember { mutableStateOf(SettingsStore.shuffle(context)) }
    var repeat by remember { mutableStateOf(SettingsStore.repeat(context)) }
    var volume by remember { mutableFloatStateOf(SettingsStore.volume(context)) }
    var seekPreview by remember { mutableStateOf<Float?>(null) }
    Row(
        modifier.fillMaxWidth().height(56.dp).padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconButton(onClick = { EngineHolder.prev() }) {
            Icon(Icons.Filled.SkipPrevious, contentDescription = tr("上一曲", "Previous"))
        }
        FilledIconButton(onClick = { EngineHolder.togglePlayPause() }) {
            Icon(
                if (playing) Icons.Filled.Pause else Icons.Filled.PlayArrow,
                contentDescription = if (playing) tr("暂停", "Pause") else tr("播放", "Play"),
            )
        }
        // 与通知栏停止同路径（ACTION_STOP）：标记用户停止并固化状态，
        // 避免进程骤死窗口内冷启动把这次停止误当意外中断而续播。
        IconButton(onClick = {
            context.startService(
                android.content.Intent(context, PlaybackService::class.java)
                    .setAction(PlaybackService.ACTION_STOP),
            )
        }) {
            Icon(Icons.Filled.Stop, contentDescription = tr("停止", "Stop"))
        }
        IconButton(onClick = { EngineHolder.next() }) {
            Icon(Icons.Filled.SkipNext, contentDescription = tr("下一曲", "Next"))
        }
        Text(
            if (playing) tr("[播]", "[>]") else tr("[停]", "[.]"),
            style = MaterialTheme.typography.bodySmall,
        )
        Slider(
            value = seekPreview ?: if (duration > 0.0) (position / duration).toFloat().coerceIn(0f, 1f) else 0f,
            onValueChange = { seekPreview = it },
            onValueChangeFinished = {
                val target = seekPreview
                seekPreview = null
                if (target != null && duration > 0.0) EngineHolder.seek(target * duration)
            },
            modifier = Modifier.weight(1f),
        )
        Text(
            "${formatTime(seekPreview?.let { it * duration } ?: position)} / ${formatTime(duration)}",
            style = MaterialTheme.typography.bodySmall,
            modifier = Modifier.width(104.dp),
            textAlign = TextAlign.Center,
        )
        TextButton(onClick = {
            val next = when (repeat) {
                "list" -> "single"
                "single" -> "order"
                else -> "list"
            }
            repeat = next
            SettingsStore.setRepeat(context, next)
        }) {
            val label = when (repeat) {
                "single" -> tr("单曲", "Single")
                "order" -> tr("顺序", "Order")
                else -> tr("列表", "List")
            }
            Text("$label ▾")
        }
        IconButton(onClick = {
            shuffle = !shuffle
            SettingsStore.setShuffle(context, shuffle)
        }) {
            Icon(
                Icons.Filled.Shuffle,
                contentDescription = if (shuffle) tr("随机：开", "Shuffle on") else tr("随机：关", "Shuffle off"),
                tint = if (shuffle) MaterialTheme.colorScheme.primary else LocalContentColor.current,
            )
        }
        Text(
            tr("音量 ", "Vol ") + "${(volume * 100).toInt()}%",
            style = MaterialTheme.typography.bodySmall,
        )
        Slider(
            value = volume,
            onValueChange = {
                volume = it
                EngineHolder.setVolume(it)
            },
            onValueChangeFinished = { SettingsStore.setVolume(context, volume) },
            modifier = Modifier.width(100.dp),
        )
    }
}

/**
 * 平板布局之上的全屏页面（抽屉与「更多」菜单入口）：左上角返回或系统返回键回到平板布局。
 * 正在播放页里的音效 / 频谱跳转沿用原页号约定（4 = 音效，5 = 可视化），在其上再叠一层。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TabletOverlay(
    page: String,
    onBack: () -> Unit,
    title: String,
    position: Double,
    duration: Double,
    playing: Boolean,
    assets: NowPlayingAssets,
    lang: String,
    onLangChange: (String) -> Unit,
    sampleDir: java.io.File,
    onOpenTree: () -> Unit,
) {
    var extra by remember { mutableStateOf<String?>(null) }
    androidx.activity.compose.BackHandler(enabled = extra != null) { extra = null }
    val caption = when (page) {
        "player" -> tr("正在播放", "Now playing")
        "browser" -> tr("浏览设备文件", "Browse device files")
        "settings" -> tr("设置", "Settings")
        else -> tr("音效", "Effects")
    }
    // Surface 提供 LocalContentColor：否则没有文字标签的图标按钮会落成黑色，深色底上看不见。
    Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        Column(modifier = Modifier.fillMaxSize()) {
            TopAppBar(
                title = { Text(caption) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(
                            Icons.AutoMirrored.Filled.ArrowBack,
                            contentDescription = tr("返回", "Back"),
                        )
                    }
                },
            )
            when (page) {
                "player" -> NowPlayingPage(
                    modifier = Modifier.weight(1f),
                    title = title,
                    position = position,
                    duration = duration,
                    playing = playing,
                    assets = assets,
                    onNavigate = { code ->
                        when (code) {
                            4 -> extra = "effects"
                            5 -> extra = "visual"
                        }
                    },
                )
                "browser" -> FileBrowserPage(modifier = Modifier.weight(1f), onClose = onBack)
                "settings" -> SettingsPage(
                    modifier = Modifier.weight(1f),
                    lang = lang,
                    onLangChange = onLangChange,
                    onOpenEffects = { extra = "effects" },
                    sampleDir = sampleDir,
                    onOpenTree = onOpenTree,
                )
                else -> EffectsPage(modifier = Modifier.weight(1f))
            }
        }
    }
    when (extra) {
        "effects" -> Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            Column(modifier = Modifier.fillMaxSize()) {
                OverlayCaption(tr("音效", "Effects")) { extra = null }
                EffectsPage(modifier = Modifier.weight(1f))
            }
        }
        "visual" -> Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            VisualizationPage(
                modifier = Modifier.fillMaxSize(),
                onBack = { extra = null },
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun OverlayCaption(label: String, onBack: () -> Unit) {
    TopAppBar(
        title = { Text(label) },
        navigationIcon = {
            IconButton(onClick = onBack) {
                Icon(
                    Icons.AutoMirrored.Filled.ArrowBack,
                    contentDescription = tr("返回", "Back"),
                )
            }
        },
    )
}
