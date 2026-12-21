// 播放列表与断点的持久化（应用私有目录，JSON 文本）。
// 落点与桌面口径对应：移动端无「exe 同目录」语义，统一用 filesDir。
// 写盘走「唯一临时文件 + 原子替换」；首次损坏备份后，本会话停止自动保存。
// 用户显式保存可先保留损坏现场再覆盖；首次写入前强制执行 load，避免覆盖尚未备份的损坏件。
package tuneux.android.stage0

import android.content.Context
import android.util.Log
import java.io.File
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import org.json.JSONArray
import org.json.JSONObject

data class PlaylistState(
    val files: List<String>,
    val currentPath: String?,
    val positionS: Double,
)

object PlaylistStore {
    private const val FILE_NAME = "tuneux-playlist.json"
    private const val CORRUPT_BACKUP_NAME = "tuneux-playlist-corrupt.json"

    @Volatile
    private var saveLocked = false

    @Volatile
    private var loaded = false

    private fun target(context: Context) = File(context.filesDir, FILE_NAME)

    /** 周期自动保存：损坏锁存期间不覆盖现场。 */
    @Synchronized
    fun save(context: Context, state: PlaylistState): Boolean {
        if (!loaded) load(context)
        if (saveLocked) return false
        return persist(context, state)
    }

    /** 用户显式保存：先保留损坏现场，再允许覆盖；备份失败则拒绝覆盖。 */
    @Synchronized
    fun saveExplicit(context: Context, state: PlaylistState): Boolean {
        if (!loaded) load(context)
        if (saveLocked) {
            val target = target(context)
            val backup = File(target.parentFile, CORRUPT_BACKUP_NAME)
            val preserved = (backup.exists() || runCatching { target.copyTo(backup) }.isSuccess)
            if (!preserved) {
                Log.e("PlaylistStore", "corrupt playlist backup failed; explicit save refused")
                return false
            }
            saveLocked = false
        }
        return persist(context, state)
    }

    private fun persist(context: Context, state: PlaylistState): Boolean {
        val json = JSONObject()
        json.put("files", JSONArray(state.files))
        json.put("currentPath", state.currentPath ?: JSONObject.NULL)
        json.put("positionS", state.positionS)
        val target = target(context)
        val tmp = File.createTempFile("tuneux-playlist.tuneux-atomic-", ".tmp", target.parentFile)
        try {
            tmp.writeText(json.toString())
            try {
                Files.move(
                    tmp.toPath(),
                    target.toPath(),
                    StandardCopyOption.REPLACE_EXISTING,
                    StandardCopyOption.ATOMIC_MOVE,
                )
            } catch (_: AtomicMoveNotSupportedException) {
                Files.move(tmp.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING)
            }
            return true
        } finally {
            tmp.delete()
        }
    }

    @Synchronized
    fun load(context: Context): PlaylistState {
        loaded = true
        val target = target(context)
        if (!target.exists()) {
            saveLocked = false
            return PlaylistState(emptyList(), null, 0.0)
        }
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
        }.onSuccess {
            saveLocked = false
        }.getOrElse { error ->
            saveLocked = true
            val backup = File(target.parentFile, CORRUPT_BACKUP_NAME)
            if (!backup.exists()) {
                runCatching { target.copyTo(backup) }.onFailure { backupError ->
                    Log.e("PlaylistStore", "corrupt playlist backup failed", backupError)
                }
            }
            Log.w("PlaylistStore", "corrupt playlist preserved; automatic saving is locked", error)
            PlaylistState(emptyList(), null, 0.0)
        }
    }
}
