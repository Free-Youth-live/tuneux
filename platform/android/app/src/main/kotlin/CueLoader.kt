// 伴生文件：CUE 分轨展开与 .lrc 兄弟文件读取（路径与 SAF 双通）。
package tuneux.android.stage0

import android.net.Uri
import uniffi.tuneux_ffilayerx.parseCueText

object CueLoader {
    fun isCue(item: String) = item.endsWith(".cue", ignoreCase = true)

    /// cue:// 条目的区间起点（秒）；非 CUE 条目返回 0。
    /// 引擎的 position 是**源文件绝对时间轴**、duration 是区间长度——界面进度
    /// 与 seek 都必须按本值换算。
    fun cueStart(item: String?): Double {
        if (item == null || !item.startsWith("cue://")) return 0.0
        return item.removePrefix("cue://").split('|').getOrNull(1)?.toDoubleOrNull() ?: 0.0
    }

    /// UTF-8 优先；出现替换符时回退中文用户常见的 GBK。
    private fun decode(bytes: ByteArray): String {
        val utf8 = bytes.toString(Charsets.UTF_8)
        if (!utf8.contains('\uFFFD')) return utf8
        return runCatching { bytes.toString(charset("GBK")) }.getOrElse { utf8 }
    }

    fun readText(item: String): String? {
        return runCatching {
            if (item.startsWith("content://")) {
                val context = EngineHolder.appContext ?: return null
                context.contentResolver.openInputStream(Uri.parse(item))?.use {
                    decode(it.readBytes())
                }
            } else {
                decode(java.io.File(item).readBytes())
            }
        }.getOrNull()
    }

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

    /// MediaStore 的末段是数字 ID，不是可替换的文件名；必须按目录和名称反查。
    private fun mediaStoreSibling(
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
        val relativePath = source.first ?: return null
        return runCatching {
            context.contentResolver.query(
                filesUri,
                arrayOf(android.provider.MediaStore.Files.FileColumns._ID),
                android.provider.MediaStore.Files.FileColumns.RELATIVE_PATH + "=? AND " +
                    android.provider.MediaStore.Files.FileColumns.DISPLAY_NAME + "=?",
                arrayOf(relativePath, name),
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) "$filesUri/${cursor.getLong(0)}" else null
            }
        }.getOrNull()
    }

    /// 若 item 是 .cue，展开为分轨条目（cue://audio|start|end|title）；否则 null。
    fun expandIfCue(item: String): List<String>? {
        if (!isCue(item)) return null
        val text = readText(item) ?: return null
        val sheet = parseCueText(text) ?: return null
        val audio = sheet.audioFile ?: return null
        val audioItem = sibling(item, audio) ?: run {
            android.util.Log.e("tuneux-engine", "cue sibling not found: $audio")
            return null
        }
        return sheet.tracks.map { track ->
            "cue://$audioItem|${track.startSecs}|${track.endSecs ?: -1.0}|${track.title}"
        }
    }
}
