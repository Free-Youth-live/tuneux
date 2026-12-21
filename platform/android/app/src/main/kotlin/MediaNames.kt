package tuneux.android.stage0

import android.content.Context
import android.net.Uri
import androidx.documentfile.provider.DocumentFile

object MediaNames {
    /// 条目的原始文件名（供格式判定等需要扩展名的场合）；CUE 分轨返回分轨标题。
    fun fromItem(context: Context?, item: String): String {
        CueLoader.parseEntry(item)?.title?.let { return it }
        return rawName(context, item)
    }

    /// 显示用标题回退：内部标签为空时使用的文件名，去扩展名，与桌面各端的 file_stem 口径一致。
    fun baseName(context: Context?, item: String): String {
        CueLoader.parseEntry(item)?.title?.let { return it }
        return stripExtension(rawName(context, item))
    }

    /// 去掉末尾的文件扩展名（扩展名不超过 4 个字符才视为扩展名，避免误切「01. Song」这类名称）。
    fun stripExtension(name: String): String {
        val dot = name.lastIndexOf('.')
        return if (dot > 0 && dot >= name.length - 5) name.substring(0, dot) else name
    }

    private fun rawName(context: Context?, item: String): String {
        LibraryStore.displayNames.value[item]?.takeIf { it.isNotBlank() }?.let { return it }
        if (item.startsWith("content://") && context != null) {
            runCatching { DocumentFile.fromSingleUri(context, Uri.parse(item))?.name }
                .getOrNull()
                ?.takeIf { it.isNotBlank() }
                ?.let { return it }
        }
        return Uri.decode(item.substringAfterLast('/'))
            .removePrefix("primary:")
            .substringAfterLast('/')
    }
}
