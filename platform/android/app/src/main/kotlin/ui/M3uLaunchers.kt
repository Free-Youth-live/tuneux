// M3U 导入 / 导出的系统文件选择器：播放队列页与平板布局共用同一套流程
//（选文件 → 后台读写 → 主线程回调），避免两处各写一份启动器。
package tuneux.android.stage0.ui

import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.platform.LocalContext
import tuneux.android.stage0.EngineHolder
import tuneux.android.stage0.M3uStore

private const val TAG = "tuneux-engine"

/** 选中的 M3U 清单导入后会替换当前播放列表；回调在主线程。 */
@Composable
internal fun rememberM3uImportLauncher(
    onImported: (count: Int) -> Unit,
    onFailed: () -> Unit,
): ActivityResultLauncher<Array<String>> {
    val context = LocalContext.current
    val main = remember { Handler(Looper.getMainLooper()) }
    return rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        android.util.Log.i(TAG, "m3u ui import callback: uri=$uri")
        if (uri != null) {
            runCatching {
                context.contentResolver.takePersistableUriPermission(
                    uri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION,
                )
            }
            Thread {
                val result = runCatching { M3uStore.read(context, uri.toString()) }
                android.util.Log.i(TAG, "m3u ui import: uri=$uri ok=${result.isSuccess} error=${result.exceptionOrNull()}")
                result.onSuccess {
                    EngineHolder.replacePlaylist(it.items, context)
                    main.post { onImported(it.items.size) }
                }.onFailure {
                    main.post { onFailed() }
                }
            }.start()
        }
    }
}

/** 导出当前播放列表；回调在主线程，失败时带错误信息。 */
@Composable
internal fun rememberM3uExportLauncher(
    playlist: List<String>,
    onDone: (ok: Boolean, error: String?) -> Unit,
): ActivityResultLauncher<String> {
    val context = LocalContext.current
    val main = remember { Handler(Looper.getMainLooper()) }
    val latest by rememberUpdatedState(playlist)
    return rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("audio/x-mpegurl")) { uri: Uri? ->
        android.util.Log.i(TAG, "m3u ui export callback: uri=$uri")
        if (uri != null) {
            Thread {
                val result = runCatching { M3uStore.write(context, uri.toString(), latest) }
                android.util.Log.i(TAG, "m3u ui export: uri=$uri ok=${result.isSuccess} error=${result.exceptionOrNull()}")
                main.post { onDone(result.isSuccess, result.exceptionOrNull()?.message) }
            }.start()
        }
    }
}
