// 正在播放页的封面与歌词装载（有界后台线程池，路径、SAF 与 MediaStore 多通）。
package tuneux.android.stage0

import android.graphics.BitmapFactory
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import uniffi.tuneux_ffilayerx.probeCover
import uniffi.tuneux_ffilayerx.probeCoverFd
import uniffi.tuneux_ffilayerx.probeLyrics
import uniffi.tuneux_ffilayerx.probeLyricsFd

data class NowPlayingAssets(
    val cover: android.graphics.Bitmap?,
    val lyrics: String?,
)

object NowPlayingStore {
    val assets = MutableStateFlow(NowPlayingAssets(null, null))

    private val executor = java.util.concurrent.Executors.newFixedThreadPool(2)

    @Volatile
    private var current: String? = null

    @Volatile
    private var generation = 0L

    private fun decodeCover(bytes: ByteArray): android.graphics.Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
        var sample = 1
        while (bounds.outWidth / (sample * 2) >= 2048 && bounds.outHeight / (sample * 2) >= 2048) {
            sample *= 2
        }
        val options = BitmapFactory.Options().apply { inSampleSize = sample }
        return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
    }

    /// 同名 .lrc 伴生文件。CUE 分轨用其真实音频文件定位伴生歌词，而不是分轨伪 URI；
    /// SAF 文档条目用 DocumentFile 兄弟查找；MediaStore 条目先按「同 RELATIVE_PATH +
    /// 同名 .lrc」反查索引，索引里看不到时改走用户已授权的 SAF 目录树；都找不到则回落内嵌歌词。
    private fun readCompanionLrc(item: String): String? {
        val context = EngineHolder.appContext ?: return null
        // CUE 分轨：用分轨对应的真实音频条目（本地路径 / SAF / MediaStore）找伴生文件。
        val audioItem = CueLoader.parseEntry(item)?.audio ?: item
        val name = MediaNames.fromItem(context, audioItem)
        val dot = name.lastIndexOf('.')
        if (dot <= 0) return null
        val lrcName = name.substring(0, dot) + ".lrc"
        // SAF 树内文档：兄弟文档查找（DocumentsContract 按 tree + 文档 ID 构造，
        // 不依赖 URI 字符串拼接；SingleDocumentFile.parentFile 恒为 null）。
        if (audioItem.startsWith("content://com.android.externalstorage")) {
            val lrcUri = CueLoader.sibling(audioItem, lrcName)
            if (lrcUri != null) return CueLoader.readText(lrcUri)
        }
        // 本地路径：同目录同名 .lrc 直接按 File API 读取。
        if (!audioItem.startsWith("content://")) {
            val lrcPath = CueLoader.sibling(audioItem, lrcName) ?: return null
            return CueLoader.readText(lrcPath)
        }
        // MediaStore 条目：直查看不到非音频行时改走用户已授权的 SAF 目录树。
        if (audioItem.startsWith("content://media/")) {
            CueLoader.mediaStoreSibling(context, audioItem, lrcName)
                ?.let { return CueLoader.readText(it) }
        }
        return null
    }

    @Synchronized
    fun load(item: String) {
        if (current == item) return
        current = item
        generation += 1
        val ticket = generation
        assets.value = NowPlayingAssets(null, null)
        executor.execute {
            if (ticket != generation) return@execute
            val coverItem = CueLoader.parseEntry(item)?.audio ?: item
            val cover = runCatching {
                val data = if (coverItem.startsWith("content://")) {
                    val context = EngineHolder.appContext
                    val pfd = context?.contentResolver?.openFileDescriptor(
                        android.net.Uri.parse(coverItem),
                        "r",
                    )
                    pfd?.detachFd()?.let { fd ->
                        probeCoverFd(fd, MediaNames.fromItem(EngineHolder.appContext, coverItem))
                    }
                } else {
                    probeCover(coverItem)
                }
                data?.let { decodeCover(it.bytes) }
            }.getOrNull() ?: FolderCover.read(coverItem, ::decodeCover)
            if (ticket != generation) return@execute
            val lyrics = runCatching {
                // 与桌面一致：有效外挂 .lrc 优先，真实音频的内嵌歌词兜底。
                readCompanionLrc(item)?.takeIf { it.isNotBlank() } ?: run {
                    val audioItem = CueLoader.parseEntry(item)?.audio ?: item
                    if (audioItem.startsWith("content://")) {
                        val context = EngineHolder.appContext
                        val pfd = context?.contentResolver?.openFileDescriptor(
                            android.net.Uri.parse(audioItem),
                            "r",
                        )
                        pfd?.detachFd()?.let { fd ->
                            probeLyricsFd(fd, MediaNames.fromItem(EngineHolder.appContext, audioItem))
                        }
                    } else {
                        probeLyrics(audioItem)
                    }
                }
            }.getOrNull()
            // 世代号同时防止 A→B 与 A→B→A 的过期任务覆盖最新资源。
            if (ticket != generation) return@execute
            assets.value = NowPlayingAssets(cover, lyrics)
        }
    }
}
