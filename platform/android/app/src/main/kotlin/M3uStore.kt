// M3U 播放列表：文本解析、SAF 相对路径解析与可回读写出的本地实现。
package tuneux.android.stage0

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import androidx.documentfile.provider.DocumentFile
import java.io.File

object M3uStore {
    data class ImportResult(val items: List<String>, val skipped: Int)

    private const val MAX_BYTES = 1024 * 1024

    fun read(context: Context, item: String): ImportResult {
        val text = readText(context, item)
        val entries = text.removePrefix("\uFEFF").lines().mapNotNull { line ->
            line.trim().takeIf { it.isNotEmpty() && !it.startsWith('#') }
        }
        val items = entries.mapNotNull { entry -> resolve(context, item, entry) }.distinct()
        if (items.isEmpty()) throw IllegalArgumentException("M3U 中没有有效路径")
        return ImportResult(items, entries.size - items.size)
    }

    fun write(context: Context, item: String, paths: List<String>) {
        val exported = paths.map { path -> exportItem(context, path) }.distinct()
        val text = buildString {
            append("#EXTM3U\n")
            exported.forEach { path ->
                append(path)
                append('\n')
            }
        }
        if (item.startsWith("content://")) {
            context.contentResolver.openOutputStream(Uri.parse(item), "wt")?.use {
                it.write(text.toByteArray(Charsets.UTF_8))
            } ?: throw IllegalArgumentException("无法写入 M3U 文件")
        } else {
            File(item).writeText(text)
        }
    }

    private fun exportItem(context: Context, path: String): String {
        val entry = CueLoader.parseEntry(path) ?: return path
        entry.source?.let { source ->
            if (!isReadable(context, source)) {
                throw IllegalArgumentException("CUE 来源失效或无权限，请重新导入对应 CUE")
            }
            return source
        }
        val audioName = MediaNames.fromItem(context, entry.audio)
        val cueName = audioName.substringBeforeLast('.', audioName) + ".cue"
        val legacySource = CueLoader.sibling(entry.audio, cueName)
        if (legacySource != null && isReadable(context, legacySource)) return legacySource
        throw IllegalArgumentException("旧版 CUE 分轨缺少来源，请重新导入对应 CUE 后再导出")
    }

    private fun readText(context: Context, item: String): String {
        val bytes = if (item.startsWith("content://")) {
            context.contentResolver.openInputStream(Uri.parse(item))?.use { readBounded(it) }
        } else {
            File(item).inputStream().use { readBounded(it) }
        } ?: throw IllegalArgumentException("无法读取 M3U 文件")
        val utf8 = bytes.toString(Charsets.UTF_8)
        return if (utf8.contains('\uFFFD')) {
            runCatching { bytes.toString(charset("GBK")) }.getOrElse { utf8 }
        } else {
            utf8
        }
    }

    private fun readBounded(input: java.io.InputStream): ByteArray {
        val buffer = java.io.ByteArrayOutputStream()
        val chunk = ByteArray(8192)
        var total = 0
        while (true) {
            val count = input.read(chunk)
            if (count < 0) break
            total += count
            if (total > MAX_BYTES) throw IllegalArgumentException("M3U 文件过大")
            buffer.write(chunk, 0, count)
        }
        return buffer.toByteArray()
    }

    private fun resolve(context: Context, playlist: String, entry: String): String? {
        val candidate = when {
            entry.startsWith("content://") -> entry
            entry.startsWith("file://") -> Uri.parse(entry).path
            entry.startsWith("/") -> entry
            playlist.startsWith("content://com.android.externalstorage") -> {
                resolveSafRelative(context, Uri.parse(playlist), entry)
            }
            else -> CueLoader.sibling(playlist, entry)
        } ?: return null
        if (!MediaTypes.isPlayable(mediaName(context, candidate))) return null
        return candidate.takeIf { isReadable(context, it) }
    }

    private fun mediaName(context: Context, item: String): String = MediaNames.fromItem(context, item)

    private fun isReadable(context: Context, item: String): Boolean {
        return runCatching {
            if (item.startsWith("content://")) {
                context.contentResolver.openFileDescriptor(Uri.parse(item), "r")?.use { true } == true
            } else {
                File(item).isFile
            }
        }.getOrDefault(false)
    }

    private fun resolveSafRelative(context: Context, playlist: Uri, entry: String): String? {
        val treeId = runCatching { DocumentsContract.getTreeDocumentId(playlist) }.getOrNull()
            ?: return null
        val documentId = runCatching { DocumentsContract.getDocumentId(playlist) }.getOrNull()
            ?: return null
        val rootSegments = treeId.substringAfter(':', "").split('/').filter { it.isNotEmpty() }
        val parentId = documentId.substringBeforeLast('/', treeId)
        val segments = parentId.substringAfter(':', "").split('/')
            .filter { it.isNotEmpty() }.toMutableList()
        entry.replace('\\', '/').split('/').forEach { part ->
            when (part) {
                "", "." -> {}
                ".." -> {
                    if (segments.size <= rootSegments.size) return null
                    segments.removeAt(segments.lastIndex)
                }
                else -> {
                    val decoded = Uri.decode(part)
                    if (decoded.contains('/')) return null
                    segments.add(decoded)
                }
            }
        }
        val tree = runCatching {
            DocumentsContract.buildTreeDocumentUri(playlist.authority, treeId)
        }.getOrNull() ?: return null
        val targetDocumentId = "${treeId.substringBefore(':', treeId)}:${segments.joinToString("/")}"
        val document = runCatching {
            DocumentsContract.buildDocumentUriUsingTree(tree, targetDocumentId)
        }.getOrNull() ?: return null
        val exists = runCatching {
            DocumentFile.fromSingleUri(context, document)?.isFile == true
        }.getOrDefault(false)
        return if (exists) document.toString() else null
    }
}
