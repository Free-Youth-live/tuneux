// 媒体库元数据缓存：后台线程逐条探测（路径走 probeTrack，SAF 走 probeTrackFd），
// StateFlow 通知 UI 刷新。只缓存成功结果，失败项留空按文件名兜底。
package tuneux.android.stage0

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import uniffi.tuneux_ffilayerx.TrackMetadata
import uniffi.tuneux_ffilayerx.probeCover
import uniffi.tuneux_ffilayerx.probeCoverFd
import uniffi.tuneux_ffilayerx.probeTrack
import uniffi.tuneux_ffilayerx.probeTrackFd

object LibraryStore {
    /// 全库条目表（库与队列分离的核心）：MediaStore 扫描 ∪ SAF/样本导入的
    /// 持久收藏集，独立于播放队列；按 URI 去重。落盘到私有目录——SAF 树
    /// 授权虽已持久化，但条目表落盘避免每次冷启动重枚举整棵树。
    private val _items = MutableStateFlow<List<String>>(emptyList())
    val items = _items.asStateFlow()

    /// 最近播放（新在前，去重，上限 50）：媒体库「最近播放」分类的数据源，
    /// 与全库条目同文件持久化。
    private val _recent = MutableStateFlow<List<String>>(emptyList())
    val recent = _recent.asStateFlow()

    private const val ITEMS_FILE = "tuneux-library.json"
    private const val SAVE_DELAY_MS = 5_000L
    private val saveExecutor = java.util.concurrent.Executors.newSingleThreadScheduledExecutor()
    private val saveLock = Any()
    private var saveFuture: java.util.concurrent.ScheduledFuture<*>? = null
    private var saveDirty = false

    /// 启动恢复：读上次落盘的全库条目与最近播放（MediaStore 部分随后会被冷启动扫描刷新）。
    fun restore(context: android.content.Context) {
        val target = java.io.File(context.filesDir, ITEMS_FILE)
        if (!target.exists()) return
        runCatching {
            val json = org.json.JSONObject(target.readText())
            val items = json.optJSONArray("items") ?: org.json.JSONArray()
            val recent = json.optJSONArray("recent") ?: org.json.JSONArray()
            _items.value = (0 until items.length()).map { items.getString(it) }
            _recent.value = (0 until recent.length()).map { recent.getString(it) }
        }.onFailure {
            android.util.Log.e("tuneux-engine", "library restore failed: $it")
        }
    }

    /// 只由用户主动点播调用；内存立即更新，磁盘写入按 5 秒去抖。
    fun recordRecent(context: android.content.Context, item: String) {
        _recent.update { (listOf(item) + it).distinct().take(50) }
        scheduleSave(context)
    }

    /// 追加导入（SAF 目录 / 样本目录）：按 URI 去重 + 跨来源按文件名去重。
    fun addItems(context: android.content.Context, paths: List<String>) {
        if (paths.isEmpty()) return
        val existingNames = _items.value
            .filter { it.startsWith("content://media/") }
            .mapNotNull { displayNames.value[it] ?: it.substringAfterLast('/') }
            .toSet()
        val filtered = paths.filterNot { p ->
            val name = runCatching { android.net.Uri.decode(p.substringAfterLast('/')) }
                .getOrDefault(p.substringAfterLast('/'))
            existingNames.contains(name)
        }
        _items.value = (_items.value + filtered).distinct()
        scheduleSave(context)
    }

    /// MediaStore 来源整体替换；其它来源（SAF/样本）保留不动。
    fun replaceMediaItems(context: android.content.Context, paths: List<String>) {
        val others = _items.value.filterNot { it.startsWith("content://media/") }
        _items.value = (others + paths).distinct()
        scheduleSave(context)
    }

    /// 从全库移除条目，同时清理对应的最近播放记录。
    fun removeItems(context: android.content.Context, paths: Set<String>) {
        _items.value = _items.value.filterNot { it in paths }
        _recent.update { recent -> recent.filterNot { it in paths } }
        scheduleSave(context)
    }

    private fun scheduleSave(context: android.content.Context) {
        synchronized(saveLock) {
            if (saveFuture?.isDone == false) {
                // 写入进行中的后续变更必须再补一轮，不能只靠 isDone 去抖。
                saveDirty = true
                return
            }
            saveDirty = false
            saveFuture = saveExecutor.schedule(
                { writeSnapshot(context.applicationContext) },
                SAVE_DELAY_MS,
                java.util.concurrent.TimeUnit.MILLISECONDS,
            )
        }
    }

    private fun writeSnapshot(context: android.content.Context) {
        runCatching {
            val json = org.json.JSONObject()
            json.put("items", org.json.JSONArray(_items.value))
            json.put("recent", org.json.JSONArray(_recent.value))
            val target = java.io.File(context.filesDir, ITEMS_FILE)
            val tmp = java.io.File(target.parent, "$ITEMS_FILE.tmp")
            tmp.writeText(json.toString())
            if (!tmp.renameTo(target)) {
                target.writeText(json.toString())
                tmp.delete()
            }
        }.onFailure {
            android.util.Log.e("tuneux-engine", "library save failed: $it")
        }
        synchronized(saveLock) {
            if (saveDirty) {
                saveDirty = false
                saveFuture = saveExecutor.schedule(
                    { writeSnapshot(context.applicationContext) },
                    SAVE_DELAY_MS,
                    java.util.concurrent.TimeUnit.MILLISECONDS,
                )
            }
        }
    }

    /// 停止播放或销毁服务时写清；单线程执行器保证旧快照不会覆盖新快照。
    fun flush(context: android.content.Context) {
        synchronized(saveLock) {
            saveFuture?.cancel(false)
            saveFuture = null
        }
        runCatching {
            saveExecutor.submit { writeSnapshot(context.applicationContext) }.get()
        }.onFailure {
            android.util.Log.e("tuneux-engine", "library flush failed: $it")
        }
    }

    private val _metadata = MutableStateFlow<Map<String, TrackMetadata>>(emptyMap())
    val metadata = _metadata.asStateFlow()

    private val _covers = MutableStateFlow<Map<String, Bitmap?>>(emptyMap())
    val covers = _covers.asStateFlow()

    /// 封面位图缓存上限：超限按插入顺序淘汰最旧项（大库滚动不无限增长）。
    /// 此前每张滑过的封面永久驻留 Map → 内存持续上涨至 OOM。
    private val COVER_CACHE_MAX = 256

    private val probing = mutableSetOf<String>()
    private val coverProbing = mutableSetOf<String>()

    /// 固定小线程池：避免千曲级列表每首各起一个线程（线程爆炸/调度抖动）。
    private val executor = java.util.concurrent.Executors.newFixedThreadPool(3)

    /// content URI → 真实文件名（供格式判定的 hint）。
    val displayNames = MutableStateFlow<Map<String, String>>(emptyMap())

    /// content URI → MediaStore 流派；非系统索引来源回退为未知流派。
    val genres = MutableStateFlow<Map<String, String>>(emptyMap())

    /// 直接写入一批元数据（MediaStore 游标来源，免探测）。
    fun putAll(meta: Map<String, TrackMetadata>) {
        _metadata.update { it + meta }
    }

    @Synchronized
    fun ensure(item: String) {
        if (_metadata.value.containsKey(item) || probing.contains(item)) return
        probing.add(item)
        executor.execute {
            val result = runCatching {
                if (item.startsWith("content://")) {
                    val context = EngineHolder.appContext
                    val pfd = context?.contentResolver?.openFileDescriptor(
                        android.net.Uri.parse(item),
                        "r",
                    )
                    val hint = displayNames.value[item] ?: item.substringAfterLast('/')
                    pfd?.detachFd()?.let { fd -> probeTrackFd(fd, hint) }
                } else {
                    probeTrack(item)
                }
            }.getOrNull()
            if (result != null) {
                _metadata.update { it + (item to result) }
            }
            synchronized(this) { probing.remove(item) }
        }
    }

    /// 按显示尺寸采样解码封面：列表封面只需约 256px，整尺寸解码会为每张
    /// 封面分配数 MB（大库滑过即 OOM）。
    private fun decodeCover(bytes: ByteArray): Bitmap? {
        val bounds = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
        android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        val target = 256
        var sample = 1
        while (bounds.outWidth / (sample * 2) >= target && bounds.outHeight / (sample * 2) >= target) {
            sample *= 2
        }
        val options = android.graphics.BitmapFactory.Options().apply { inSampleSize = sample }
        return android.graphics.BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
    }

    @Synchronized
    fun ensureCover(item: String) {
        if (_covers.value.containsKey(item) || coverProbing.contains(item)) return
        coverProbing.add(item)
        executor.execute {
            val result = runCatching {
                val data = if (item.startsWith("content://")) {
                    val context = EngineHolder.appContext
                    val pfd = context?.contentResolver?.openFileDescriptor(
                        android.net.Uri.parse(item),
                        "r",
                    )
                    val hint = displayNames.value[item] ?: item.substringAfterLast('/')
                    pfd?.detachFd()?.let { fd -> probeCoverFd(fd, hint) }
                } else {
                    probeCover(item)
                }
                data?.let { decodeCover(it.bytes) }
            }.getOrNull()
            // null 也入缓存：无封面或解码失败时不重复探测。
            _covers.update { current ->
                val next = current + (item to result)
                if (next.size <= COVER_CACHE_MAX) {
                    next
                } else {
                    // LinkedHashMap 保持插入序：丢弃最旧的若干项（封面可重探测）。
                    next.entries
                        .drop(next.size - COVER_CACHE_MAX)
                        .associate { it.key to it.value }
                }
            }
            synchronized(this) { coverProbing.remove(item) }
        }
    }
}
