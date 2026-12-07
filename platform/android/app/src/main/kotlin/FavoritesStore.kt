// 收藏曲目：按内容 URI/路径持久化，独立于队列和断点。
package tuneux.android.stage0

import android.content.Context

object FavoritesStore {
    private const val PREFS = "tuneux-favorites"
    private const val KEY_ITEMS = "items"

    private fun prefs(context: Context) =
        context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun all(context: Context): Set<String> =
        prefs(context).getStringSet(KEY_ITEMS, emptySet())?.toSet() ?: emptySet()

    fun isFavorite(context: Context, path: String?) = path != null && all(context).contains(path)

    fun toggle(context: Context, path: String?): Boolean {
        if (path == null) return false
        val updated = all(context).toMutableSet()
        val favorite = !updated.contains(path)
        if (favorite) updated.add(path) else updated.remove(path)
        prefs(context).edit().putStringSet(KEY_ITEMS, updated).apply()
        return favorite
    }
}
