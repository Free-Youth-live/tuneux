// SAF 授权目录根：文件浏览器的入口列表（系统授权过的文件夹）。
package tuneux.android.stage0

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow

/** 文件浏览器可见的根目录 = 用户通过系统选择器授权过的 SAF 目录（系统让看的才可见）。 */
object SafRoots {
    private const val PREFS = "tuneux-saf-roots"
    private const val KEY = "roots"

    val roots = MutableStateFlow<List<String>>(emptyList())

    fun restore(context: Context) {
        val raw = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY, null)
            ?: return
        roots.value = runCatching {
            val arr = org.json.JSONArray(raw)
            (0 until arr.length()).map { arr.getString(it) }
        }.getOrElse { emptyList() }
    }

    fun add(context: Context, uri: String) {
        if (uri in roots.value) return
        val next = roots.value + uri
        roots.value = next
        save(context)
    }

    fun remove(context: Context, uri: String) {
        val next = roots.value.filterNot { it == uri }
        roots.value = next
        save(context)
    }

    private fun save(context: Context) {
        val arr = org.json.JSONArray(roots.value)
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit().putString(KEY, arr.toString()).apply()
    }
}