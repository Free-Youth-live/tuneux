// 文件夹封面回退：本地路径、SAF 与 MediaStore 共用专辑名匹配规则。
package tuneux.android.stage0

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.MediaStore
import java.io.File
import java.util.Locale
import uniffi.tuneux_ffilayerx.probeTrack
import uniffi.tuneux_ffilayerx.probeTrackFd

object FolderCover {
    private const val TAG = "tuneux-engine"
    private val STEMS = listOf("cover", "folder", "front", "album")
    private val EXTS = listOf("jpg", "jpeg", "png", "bmp")

    private data class Candidate(val name: String, val item: String)

    /** MediaStore 行的定位信息：相对目录、绝对路径、显示名与系统记录的专辑名。 */
    private data class MediaInfo(
        val relativePath: String?,
        val absolutePath: String?,
        val displayName: String?,
        val album: String?,
    )

    fun read(item: String, decode: (ByteArray) -> android.graphics.Bitmap?): android.graphics.Bitmap? {
        val context = EngineHolder.appContext ?: return null
        val candidates = candidates(context, item)
        val albumName = album(context, item)
        val folder = folderName(context, item)
        val selected = select(candidates, albumName, folder)
        android.util.Log.i(
            TAG,
            "folder cover: candidates=${candidates.size} album=$albumName folder=$folder " +
                "selected=${selected.firstOrNull()?.name}",
        )
        for (candidate in selected) {
            val bytes = CueLoader.readBytes(candidate.item)
            if (bytes == null) {
                android.util.Log.i(TAG, "folder cover: unreadable=${candidate.name}")
                continue
            }
            val bitmap = decode(bytes)
            if (bitmap != null) return bitmap
            android.util.Log.i(TAG, "folder cover: undecodable=${candidate.name}")
        }
        return null
    }

    private fun select(
        candidates: List<Candidate>,
        album: String?,
        folder: String?,
    ): List<Candidate> {
        val names = candidates.sortedBy { it.name.lowercase(Locale.ROOT) }
        val selected = mutableListOf<Candidate>()
        for (stem in STEMS) {
            for (ext in EXTS) {
                names.firstOrNull {
                    it.name.equals("$stem.$ext", ignoreCase = true)
                }?.let(selected::add)
            }
        }
        val aliases = mutableListOf<String>()
        album?.let(::normalize)?.takeIf { it.isNotEmpty() }?.let(aliases::add)
        folder?.let(::normalize)?.takeIf { it.isNotEmpty() }?.let { normalized ->
            val leading = normalized.length > 4 && normalized.substring(0, 4).all { it in '0'..'9' }
            val trailing = normalized.length > 4 &&
                normalized.substring(normalized.length - 4).all { it in '0'..'9' }
            if (leading) aliases.add(normalized.substring(4))
            if (trailing) aliases.add(normalized.substring(0, normalized.length - 4))
            if (leading && trailing && normalized.length > 8) {
                aliases.add(normalized.substring(4, normalized.length - 4))
            }
            aliases.add(normalized)
        }
        for (alias in aliases) {
            for (ext in EXTS) {
                names.firstOrNull { candidate ->
                    extension(candidate.name) == ext && normalize(stem(candidate.name)) == alias
                }?.let(selected::add)
            }
        }
        return selected.distinctBy { it.name.lowercase(Locale.ROOT)}
    }

    private fun normalize(value: String): String = value
        .lowercase(Locale.ROOT)
        .filter { it.isLetterOrDigit() }

    private fun stem(name: String): String = name.substringBeforeLast('.', name)

    private fun extension(name: String): String = name.substringAfterLast('.', "").lowercase(Locale.ROOT)

    private fun album(context: Context, item: String): String? {
        LibraryStore.metadata.value[item]?.album?.let { return it }
        // 系统媒体库的专辑列：文件自身无专辑标签时系统按目录名补全，可作图片名别名。
        if (item.startsWith("content://media/")) {
            mediaInfo(context, item)?.album?.takeIf { it.isNotBlank() }?.let { return it }
        }
        return runCatching {
            if (item.startsWith("content://")) {
                val pfd = context.contentResolver.openFileDescriptor(Uri.parse(item), "r")
                pfd?.detachFd()?.let { fd -> probeTrackFd(fd, MediaNames.fromItem(context, item)) }
            } else {
                probeTrack(item)
            }?.album
        }.getOrNull()
    }

    private fun folderName(context: Context, item: String): String? {
        if (!item.startsWith("content://")) return File(item).parentFile?.name
        if (item.startsWith("content://media/")) {
            val info = mediaInfo(context, item)
            return info?.relativePath
                ?.trimEnd('/')
                ?.substringAfterLast('/')
                ?.takeIf { it.isNotEmpty() }
                ?: info?.absolutePath?.let { path -> File(path).parentFile?.name }
        }
        val uri = Uri.parse(item)
        val documentId = runCatching { DocumentsContract.getDocumentId(uri) }.getOrNull() ?: return null
        val path = Uri.decode(documentId.substringAfter(':', documentId))
        return path.substringBeforeLast('/', "").substringAfterLast('/').takeIf { it.isNotEmpty() }
    }

    private fun candidates(context: Context, item: String): List<Candidate> {
        if (!item.startsWith("content://")) {
            return File(item).parentFile?.listFiles().orEmpty()
                .filter { it.isFile }
                .map { Candidate(it.name, it.path) }
                .filter { extension(it.name) in EXTS }
        }
        if (item.startsWith("content://media/")) return mediaCandidates(context, item)
        return safCandidates(context, item)
    }

    private fun safCandidates(context: Context, item: String): List<Candidate> {
        val uri = Uri.parse(item)
        val treeId = runCatching { DocumentsContract.getTreeDocumentId(uri) }.getOrNull() ?: return emptyList()
        val documentId = runCatching { DocumentsContract.getDocumentId(uri) }.getOrNull() ?: return emptyList()
        if ('/' !in documentId) return emptyList()
        val parentId = documentId.substringBeforeLast('/')
        val tree = runCatching {
            DocumentsContract.buildTreeDocumentUri(uri.authority, treeId)
        }.getOrNull() ?: return emptyList()
        return SafTreeLocator.children(context, tree, parentId)
            .filter { !it.isDirectory && extension(it.name) in EXTS }
            .map { Candidate(it.name, it.uri) }
    }

    /// MediaStore 条目的同目录图片。只有音频读取权限时，MediaStore 直查看不到图片行；
    /// 优先把曲目路径映射到用户已授权的 SAF 目录树列举，MediaStore 直查作为补充。
    private fun mediaCandidates(context: Context, item: String): List<Candidate> {
        val info = mediaInfo(context, item) ?: return emptyList()
        val viaTree = info.absolutePath
            ?.let { path -> File(path).parent?.let { parent -> treeCandidates(context, parent) } }
            .orEmpty()
        val viaMedia = info.relativePath
            ?.let { relativePath -> mediaStoreCandidates(context, relativePath) }
            .orEmpty()
        return (viaTree + viaMedia).distinctBy { it.name.lowercase(Locale.ROOT) }
    }

    private fun treeCandidates(context: Context, directory: String): List<Candidate> {
        val (tree, rootId, components) = SafTreeLocator.match(context, directory) ?: return emptyList()
        val parent = SafTreeLocator.directoryDocumentId(context, tree, rootId, components)
            ?: return emptyList()
        return SafTreeLocator.children(context, tree, parent)
            .filter { !it.isDirectory && extension(it.name) in EXTS }
            .map { Candidate(it.name, it.uri) }
    }

    private fun mediaInfo(context: Context, item: String): MediaInfo? {
        val id = item.substringAfterLast('/').toLongOrNull() ?: return null
        val filesUri = MediaStore.Files.getContentUri("external")
        val base = arrayOf(
            MediaStore.Files.FileColumns.RELATIVE_PATH,
            MediaStore.Files.FileColumns.DATA,
            MediaStore.Files.FileColumns.DISPLAY_NAME,
        )
        fun query(columns: Array<String>): MediaInfo? {
            return context.contentResolver.query(
                filesUri,
                columns,
                MediaStore.Files.FileColumns._ID + "=?",
                arrayOf(id.toString()),
                null,
            )?.use { cursor ->
                if (!cursor.moveToFirst()) return@use null
                val albumIndex = columns.indexOf(MediaStore.Files.FileColumns.ALBUM)
                MediaInfo(
                    relativePath = cursor.getString(0),
                    absolutePath = cursor.getString(1),
                    displayName = cursor.getString(2),
                    album = if (albumIndex >= 0) cursor.getString(albumIndex) else null,
                )
            }
        }
        // 个别系统的 MediaStore 可能不接受专辑列，失败时退回不含专辑列的查询。
        return runCatching { query(base + MediaStore.Files.FileColumns.ALBUM) }
            .getOrElse { runCatching { query(base) }.getOrNull() }
    }

    private fun mediaStoreCandidates(context: Context, relativePath: String): List<Candidate> {
        val filesUri = MediaStore.Files.getContentUri("external")
        return runCatching {
            context.contentResolver.query(
                filesUri,
                arrayOf(
                    MediaStore.Files.FileColumns._ID,
                    MediaStore.Files.FileColumns.DISPLAY_NAME,
                ),
                MediaStore.Files.FileColumns.RELATIVE_PATH + "=?",
                arrayOf(relativePath),
                null,
            )?.use { cursor ->
                buildList {
                    while (cursor.moveToNext()) {
                        val name = cursor.getString(1) ?: continue
                        if (extension(name) in EXTS) {
                            add(Candidate(name, "$filesUri/${cursor.getLong(0)}"))
                        }
                    }
                }
            }.orEmpty()
        }.getOrDefault(emptyList())
    }
}
