// 播放列表与断点的持久化（应用私有目录，JSON 文本）。
// 落点与桌面口径对应：移动端无「exe 同目录」语义，统一用 filesDir。
// 写盘走「临时文件 + rename」原子替换，避免强杀留下半截文件。
package tuneux.android.stage0

import android.content.Context
import java.io.File
import org.json.JSONArray
import org.json.JSONObject

data class PlaylistState(
    val files: List<String>,
    val currentPath: String?,
    val positionS: Double,
)

object PlaylistStore {
    private const val FILE_NAME = "tuneux-playlist.json"

    private fun target(context: Context) = File(context.filesDir, FILE_NAME)

    @Synchronized
    fun save(context: Context, state: PlaylistState) {
        val json = JSONObject()
        json.put("files", JSONArray(state.files))
        json.put("currentPath", state.currentPath ?: JSONObject.NULL)
        json.put("positionS", state.positionS)
        val target = target(context)
        val tmp = File(target.parent, "$FILE_NAME.tmp")
        tmp.writeText(json.toString())
        if (!tmp.renameTo(target)) {
            // rename 失败不退化为静默丢数据：直接覆盖写一次兜底。
            target.writeText(json.toString())
            tmp.delete()
        }
    }

    fun load(context: Context): PlaylistState {
        val target = target(context)
        if (!target.exists()) return PlaylistState(emptyList(), null, 0.0)
        return runCatching {
            val json = JSONObject(target.readText())
            val files = mutableListOf<String>()
            val array = json.optJSONArray("files") ?: JSONArray()
            for (i in 0 until array.length()) {
                files.add(array.getString(i))
            }
            PlaylistState(
                files = files,
                currentPath = if (json.isNull("currentPath")) null else json.getString("currentPath"),
                positionS = json.optDouble("positionS", 0.0),
            )
        }.getOrElse {
            // 损坏不覆写原文件（保留现场供排查），按空列表启动。
            PlaylistState(emptyList(), null, 0.0)
        }
    }
}
