// 正在播放页的封面与歌词装载（后台线程，路径与 SAF 双通）。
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

    @Volatile
    private var current: String? = null

    /// 同名 .lrc 伴生文件：content:// 条目无法拼接 URI（历史缺陷：拼出的
    /// 兄弟 URI 不存在）。SAF 文档条目用 DocumentFile 兄弟查找；MediaStore
    /// 条目按「同 RELATIVE_PATH + 同名 .lrc」反查索引（未被系统索引的
    /// .lrc 查不到，属系统扫描范畴，静默回落内嵌歌词）。
    private fun readCompanionLrc(item: String): String? {
        val context = EngineHolder.appContext ?: return null
        // SAF 树内文档：兄弟文档查找（不依赖 URI 字符串拼接）。
        val doc = runCatching {
            androidx.documentfile.provider.DocumentFile.fromSingleUri(
                context,
                android.net.Uri.parse(item),
            )
        }.getOrNull()
        if (doc != null && item.startsWith("content://com.android.externalstorage")) {
            val name = doc.name ?: return null
            if (!name.contains('.')) return null
            // 兄弟查找统一走 CueLoader.sibling（DocumentsContract 按 tree+文档 ID
            // 构造；SingleDocumentFile.parentFile 恒为 null，历史写法必然失败）。
            val lrcUri = CueLoader.sibling(item, name.substringBeforeLast('.', name) + ".lrc")
            if (lrcUri != null) return CueLoader.readText(lrcUri)
        }
        // MediaStore 条目：按索引反查兄弟 .lrc。
        if (item.startsWith("content://media/")) {
            val id = item.substringAfterLast('/')
            val pair = runCatching {
                context.contentResolver.query(
                    android.provider.MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
                    arrayOf(
                        android.provider.MediaStore.Audio.Media.RELATIVE_PATH,
                        android.provider.MediaStore.Audio.Media.DISPLAY_NAME,
                    ),
                    android.provider.MediaStore.Audio.Media._ID + "=?",
                    arrayOf(id),
                    null,
                )?.use { c ->
                    if (c.moveToFirst()) c.getString(0) to c.getString(1) else null
                }
            }.getOrNull()
            if (pair != null && pair.second != null) {
                val lrcName = pair.second.substringBeforeLast('.', pair.second) + ".lrc"
                val lrcUri = runCatching {
                    context.contentResolver.query(
                        android.provider.MediaStore.Files.getContentUri("external"),
                        arrayOf(android.provider.MediaStore.Files.FileColumns._ID),
                        android.provider.MediaStore.Files.FileColumns.RELATIVE_PATH + "=? AND " +
                            android.provider.MediaStore.Files.FileColumns.DISPLAY_NAME + "=?",
                        arrayOf(pair.first, lrcName),
                        null,
                    )?.use { c ->
                        if (c.moveToFirst()) {
                            android.provider.MediaStore.Files.getContentUri("external").toString() +
                                "/" + c.getLong(0)
                        } else {
                            null
                        }
                    }
                }.getOrNull()
                if (lrcUri != null) return CueLoader.readText(lrcUri)
            }
        }
        return null
    }

    @Synchronized
    fun load(item: String) {
        if (current == item) return
        current = item
        assets.value = NowPlayingAssets(null, null)
        Thread {
            val cover = runCatching {
                val data = if (item.startsWith("content://")) {
                    val context = EngineHolder.appContext
                    val pfd = context?.contentResolver?.openFileDescriptor(
                        android.net.Uri.parse(item),
                        "r",
                    )
                    pfd?.detachFd()?.let { fd -> probeCoverFd(fd, LibraryStore.displayNames.value[item] ?: item.substringAfterLast('/')) }
                } else {
                    probeCover(item)
                }
                data?.let { BitmapFactory.decodeByteArray(it.bytes, 0, it.bytes.size) }
            }.getOrNull()
            val lyrics = runCatching {
                if (item.startsWith("content://")) {
                    // 与桌面一致：有效外挂 .lrc 优先，内嵌歌词兜底。
                    val external = readCompanionLrc(item)
                    if (external != null) {
                        external
                    } else {
                        val context = EngineHolder.appContext
                        val pfd = context?.contentResolver?.openFileDescriptor(
                            android.net.Uri.parse(item),
                            "r",
                        )
                        pfd?.detachFd()?.let { fd -> probeLyricsFd(fd, LibraryStore.displayNames.value[item] ?: item.substringAfterLast('/')) }
                    }
                } else {
                    probeLyrics(item)
                }
            }.getOrNull()
            // 过期结果丢弃：慢曲 A 的结果不得覆盖快曲 B（历史竞态：
            // 换曲后旧线程后完成会覆盖新曲封面/歌词）。
            if (current != item) return@Thread
            assets.value = NowPlayingAssets(cover, lyrics)
        }.start()
    }
}
