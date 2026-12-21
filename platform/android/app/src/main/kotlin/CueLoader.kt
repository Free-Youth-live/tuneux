// 伴生文件：CUE 分轨展开与 .lrc 兄弟文件读取（路径与 SAF 双通）。
package tuneux.android.stage0

import android.net.Uri
import uniffi.tuneux_ffilayerx.parseCueText

object CueLoader {
    private const val LEGACY_TRACK_PREFIX = "cue://"
    private const val TRACK_PREFIX = "cue2://"

    data class CueEntry(
        val audio: String,
        val startSecs: Double,
        val endSecs: Double?,
        val title: String,
        val source: String?,
        val performer: String? = null,
        val albumTitle: String? = null,
        val albumPerformer: String? = null,
        val trackNumber: Int? = null,
    )

    fun isCue(item: String) = parseEntry(item) == null && item.endsWith(".cue", ignoreCase = true)

    /// 解析当前或旧版队列分轨；普通媒体条目返回 null。
    fun parseEntry(item: String?): CueEntry? {
        if (item == null) return null
        if (item.startsWith(TRACK_PREFIX)) {
            val parts = item.removePrefix(TRACK_PREFIX).split('|')
            if (parts.size != 5 && parts.size != 9) return null
            val start = parts[1].toDoubleOrNull() ?: return null
            val encodedEnd = parts[2].toDoubleOrNull() ?: return null
            fun optional(index: Int): String? =
                parts.getOrNull(index)?.let(Uri::decode)?.takeIf { it.isNotEmpty() }
            return CueEntry(
                audio = Uri.decode(parts[0]),
                startSecs = start,
                endSecs = if (encodedEnd < 0) null else encodedEnd,
                title = Uri.decode(parts[3]),
                source = Uri.decode(parts[4]).takeIf { it.isNotEmpty() },
                performer = optional(5),
                albumTitle = optional(6),
                albumPerformer = optional(7),
                trackNumber = parts.getOrNull(8)?.toIntOrNull(),
            )
        }
        if (!item.startsWith(LEGACY_TRACK_PREFIX)) return null
        val parts = item.removePrefix(LEGACY_TRACK_PREFIX).split('|')
        if (parts.size < 4) return null
        val start = parts[1].toDoubleOrNull() ?: return null
        val encodedEnd = parts[2].toDoubleOrNull() ?: return null
        return CueEntry(
            audio = parts[0],
            startSecs = start,
            endSecs = if (encodedEnd < 0) null else encodedEnd,
            title = parts.drop(3).joinToString("|"),
            source = null,
        )
    }

    /// CUE 分轨的区间起点（秒）；非 CUE 条目返回 0。
    /// 引擎的 position 是**源文件绝对时间轴**、duration 是区间长度——界面进度
    /// 与 seek 都必须按本值换算。
    fun cueStart(item: String?): Double = parseEntry(item)?.startSecs ?: 0.0

    /// UTF-8 优先；出现替换符时回退中文用户常见的 GBK。
    private fun decode(bytes: ByteArray): String {
        val utf8 = bytes.toString(Charsets.UTF_8)
        if (!utf8.contains('\uFFFD')) return utf8
        return runCatching { bytes.toString(charset("GBK")) }.getOrElse { utf8 }
    }

    fun readBytes(item: String): ByteArray? {
        return runCatching {
            if (item.startsWith("content://")) {
                val context = EngineHolder.appContext ?: return null
                context.contentResolver.openInputStream(Uri.parse(item))?.use { it.readBytes() }
            } else {
                java.io.File(item).readBytes()
            }
        }.getOrNull()
    }

    fun readText(item: String): String? = readBytes(item)?.let(::decode)

    /// 本地路径、SAF 文档树和 MediaStore 分别解析兄弟文件；无法确认时返回 null。
    fun sibling(item: String, name: String): String? {
        if (!item.startsWith("content://")) {
            val parent = java.io.File(item).parentFile
            return parent?.let { java.io.File(it, name).path } ?: name
        }
        val context = EngineHolder.appContext ?: return null
        if (item.startsWith("content://com.android.externalstorage")) {
            return safSibling(context, Uri.parse(item), name)
        }
        if (item.startsWith("content://media/")) {
            return mediaStoreSibling(context, item, name)
        }
        return null
    }

    /// SAF 文档 URI 的兄弟文件：用 tree / document ID 精确构造目标 URI。
    /// `DocumentFile.fromSingleUri(...)` 得到的 SingleDocumentFile 的 parentFile
    /// 恒为 null，依赖它做兄弟查找必然失败（SAF 的 CUE
    /// 无法展开、伴生 .lrc 读不到）。
    private fun safSibling(context: android.content.Context, uri: Uri, name: String): String? {
        val treeId = runCatching {
            android.provider.DocumentsContract.getTreeDocumentId(uri)
        }.getOrNull() ?: return null
        val docId = runCatching {
            android.provider.DocumentsContract.getDocumentId(uri)
        }.getOrNull() ?: return null
        val parent = docId.substringBeforeLast('/', "")
        if (parent.isEmpty()) return null
        val tree = runCatching {
            android.provider.DocumentsContract.buildTreeDocumentUri(uri.authority, treeId)
        }.getOrNull() ?: return null
        val target = runCatching {
            android.provider.DocumentsContract.buildDocumentUriUsingTree(tree, "$parent/$name")
        }.getOrNull() ?: return null
        val exists = runCatching {
            androidx.documentfile.provider.DocumentFile.fromSingleUri(context, target)?.exists() == true
        }.getOrDefault(false)
        return if (exists) target.toString() else null
    }

    /// MediaStore 的末段是数字 ID，不是可替换的文件名；先按目录和名称反查索引，
    /// 索引里看不到（非音频行需额外权限）时改走用户已授权的 SAF 目录树。
    fun mediaStoreSibling(
        context: android.content.Context,
        item: String,
        name: String,
    ): String? {
        val id = item.substringAfterLast('/').toLongOrNull() ?: return null
        val filesUri = android.provider.MediaStore.Files.getContentUri("external")
        val columns = arrayOf(
            android.provider.MediaStore.Files.FileColumns.RELATIVE_PATH,
            android.provider.MediaStore.Files.FileColumns.DISPLAY_NAME,
        )
        val source = runCatching {
            context.contentResolver.query(
                filesUri,
                columns,
                android.provider.MediaStore.Files.FileColumns._ID + "=?",
                arrayOf(id.toString()),
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) cursor.getString(0) to cursor.getString(1) else null
            }
        }.getOrNull() ?: return null
        val relativePath = source.first
        val viaMedia = relativePath?.let { dir ->
            runCatching {
                context.contentResolver.query(
                    filesUri,
                    arrayOf(android.provider.MediaStore.Files.FileColumns._ID),
                    android.provider.MediaStore.Files.FileColumns.RELATIVE_PATH + "=? AND " +
                        android.provider.MediaStore.Files.FileColumns.DISPLAY_NAME + "=?",
                    arrayOf(dir, name),
                    null,
                )?.use { cursor ->
                    if (cursor.moveToFirst()) "$filesUri/${cursor.getLong(0)}" else null
                }
            }.getOrNull()
        }
        return viaMedia ?: mediaStoreSiblingViaTree(context, filesUri, id, name)
    }

    /// 经用户已授权的 SAF 目录树查找兄弟文件：只有音频读取权限时，歌词、CUE 等
    /// 非音频行对 MediaStore 直查不可见，而目录授权本来就覆盖这些文件。
    private fun mediaStoreSiblingViaTree(
        context: android.content.Context,
        filesUri: android.net.Uri,
        id: Long,
        name: String,
    ): String? {
        val path = runCatching {
            context.contentResolver.query(
                filesUri,
                arrayOf(android.provider.MediaStore.Files.FileColumns.DATA),
                android.provider.MediaStore.Files.FileColumns._ID + "=?",
                arrayOf(id.toString()),
                null,
            )?.use { cursor -> if (cursor.moveToFirst()) cursor.getString(0) else null }
        }.getOrNull() ?: return null
        val parent = java.io.File(path).parent ?: return null
        val (tree, rootId, components) = SafTreeLocator.match(context, parent) ?: return null
        val parentDocId = SafTreeLocator.directoryDocumentId(context, tree, rootId, components)
            ?: return null
        val target = runCatching {
            android.provider.DocumentsContract.buildDocumentUriUsingTree(tree, "$parentDocId/$name")
        }.getOrNull() ?: return null
        val exists = runCatching {
            androidx.documentfile.provider.DocumentFile.fromSingleUri(context, target)?.exists() == true
        }.getOrDefault(false)
        if (exists) android.util.Log.i("tuneux-engine", "sibling via tree: name=$name")
        return if (exists) target.toString() else null
    }

    /// 若 item 是 .cue，展开为带来源的可转义分轨条目；否则 null。
    fun expandIfCue(item: String): List<String>? {
        if (!isCue(item)) return null
        val text = readText(item) ?: run {
            android.util.Log.e("tuneux-engine", "cue read failed: $item")
            return null
        }
        val sheet = parseCueText(text) ?: run {
            android.util.Log.e("tuneux-engine", "cue parse failed: $item")
            return null
        }
        val audio = sheet.audioFile ?: run {
            android.util.Log.e("tuneux-engine", "cue audio file missing: $item")
            return null
        }
        val audioItem = sibling(item, audio) ?: run {
            android.util.Log.e("tuneux-engine", "cue sibling not found: $audio")
            return null
        }
        if (!audioItem.startsWith("content://") && !java.io.File(audioItem).isFile) {
            android.util.Log.e("tuneux-engine", "cue sibling not found: $audioItem")
            return null
        }
        return sheet.tracks.mapIndexed { index, track ->
            listOf(
                Uri.encode(audioItem),
                track.startSecs.toString(),
                (track.endSecs ?: -1.0).toString(),
                Uri.encode(track.title),
                Uri.encode(item),
                Uri.encode(track.performer ?: ""),
                Uri.encode(sheet.albumTitle ?: ""),
                Uri.encode(sheet.albumPerformer ?: ""),
                (index + 1).toString(),
            ).joinToString("|", prefix = TRACK_PREFIX)
        }
    }
}
