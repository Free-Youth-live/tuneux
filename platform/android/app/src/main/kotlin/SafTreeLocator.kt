// 把共享存储的绝对路径映射到用户已授权的 SAF 目录树。
//
// Android 13+ 只有音频读取权限的应用按 MediaStore 查同目录的图片、歌词、CUE 时，
// 系统只返回音频行。应用通常已持有这些目录的 SAF 授权（文件浏览器导入时取得），
// 经文档树访问同目录文件既不需要图片权限，也不扩大可访问范围。
package tuneux.android.stage0

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract

object SafTreeLocator {
    /** 系统外部存储文档提供方；其文档 ID 为「卷 ID:卷内相对路径」。 */
    private const val EXTERNAL_STORAGE_AUTHORITY = "com.android.externalstorage.documents"

    /** 已授权的一棵目录树：树 URI、根文档 ID、根对应的共享存储绝对路径。 */
    private data class TreeRoot(val tree: Uri, val rootDocumentId: String, val absolutePath: String)

    /** 目录的直接子项：文档 ID、显示名、是否为文件夹、可直接打开的文档 URI。 */
    data class ChildDocument(
        val documentId: String,
        val name: String,
        val isDirectory: Boolean,
        val uri: String,
    )

    /** 目录位于某棵已授权树内时返回 (树 URI, 根文档 ID, 根以下的目录名层级)。 */
    fun match(context: Context, directory: String): Triple<Uri, String, List<String>>? {
        val target = normalize(directory) ?: return null
        if (SafRoots.roots.value.isEmpty()) SafRoots.restore(context)
        for (root in roots()) {
            val base = normalize(root.absolutePath) ?: continue
            if (target.equals(base, ignoreCase = true)) {
                return Triple(root.tree, root.rootDocumentId, emptyList())
            }
            if (!target.startsWith("$base/", ignoreCase = true)) continue
            val components = target.substring(base.length + 1).split('/').filter { it.isNotEmpty() }
            return Triple(root.tree, root.rootDocumentId, components)
        }
        return null
    }

    /** 自根向下按显示名逐级定位目录，返回其文档 ID；任一级不存在返回 null。 */
    fun directoryDocumentId(
        context: Context,
        tree: Uri,
        rootDocumentId: String,
        components: List<String>,
    ): String? {
        var current = rootDocumentId
        for (name in components) {
            val child = children(context, tree, current)
                .firstOrNull { it.isDirectory && it.name == name }
                ?: return null
            current = child.documentId
        }
        return current
    }

    /** 列出目录下的直接子项；列举失败或无权限时返回空列表。 */
    fun children(context: Context, tree: Uri, parentDocumentId: String): List<ChildDocument> {
        val uri = childrenUri(tree, parentDocumentId) ?: return emptyList()
        return runCatching {
            context.contentResolver.query(
                uri,
                arrayOf(
                    DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                    DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                    DocumentsContract.Document.COLUMN_MIME_TYPE,
                ),
                null,
                null,
                null,
            )?.use { cursor ->
                buildList {
                    while (cursor.moveToNext()) {
                        val id = cursor.getString(0) ?: continue
                        val name = cursor.getString(1) ?: continue
                        val documentUri = DocumentsContract.buildDocumentUriUsingTree(tree, id)
                        add(
                            ChildDocument(
                                documentId = id,
                                name = name,
                                isDirectory = cursor.getString(2) == DocumentsContract.Document.MIME_TYPE_DIR,
                                uri = documentUri.toString(),
                            ),
                        )
                    }
                }
            }.orEmpty()
        }.getOrDefault(emptyList())
    }

    private fun roots(): List<TreeRoot> = SafRoots.roots.value.mapNotNull { raw ->
        val uri = runCatching { Uri.parse(raw) }.getOrNull() ?: return@mapNotNull null
        if (uri.authority != EXTERNAL_STORAGE_AUTHORITY) return@mapNotNull null
        val treeId = runCatching { DocumentsContract.getTreeDocumentId(uri) }.getOrNull()
            ?: return@mapNotNull null
        val volume = treeId.substringBefore(':', "")
        if (volume.isEmpty()) return@mapNotNull null
        val relative = treeId.substringAfter(':', "").trimStart('/')
        val tree = runCatching { DocumentsContract.buildTreeDocumentUri(uri.authority, treeId) }
            .getOrNull() ?: return@mapNotNull null
        val base = if (volume == "primary") "/storage/emulated/0" else "/storage/$volume"
        TreeRoot(tree, treeId, if (relative.isEmpty()) base else "$base/$relative")
    }

    /** 与 SAF 条目的兄弟查找同一构造：先由树得到父文档 URI，再取其子项列表。 */
    private fun childrenUri(tree: Uri, parentDocumentId: String): Uri? {
        val parent = runCatching { DocumentsContract.buildDocumentUriUsingTree(tree, parentDocumentId) }
            .getOrNull() ?: return null
        return runCatching { DocumentsContract.buildChildDocumentsUriUsingTree(parent, parentDocumentId) }
            .getOrNull()
    }

    private fun normalize(path: String): String? {
        val trimmed = path.trim()
        if (trimmed.isEmpty()) return null
        return trimmed.replace("/{2,}".toRegex(), "/").trimEnd('/')
    }
}
