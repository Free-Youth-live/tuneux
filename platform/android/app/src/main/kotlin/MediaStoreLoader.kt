// MediaStore 全量媒体库：系统索引读取（标题/艺人/专辑/流派直接取自游标，
// 无需逐文件探测），条目以 content URI 播放（fd 通路）。
package tuneux.android.stage0

import android.content.Context
import android.provider.MediaStore

object MediaStoreLoader {
    /// 入口：后台线程执行（大库全量查询不进主线程，避免冷启动 ANR）。
    fun loadAll(context: Context) {
        Thread { scan(context.applicationContext) }.start()
    }

    private fun scan(context: Context) {
        // GENRE 常量要求 R（API 30）；Android 10 不发送该列，直接走 Genres 反查。
        val projection = listOfNotNull(
            MediaStore.Audio.Media._ID,
            MediaStore.Audio.Media.TITLE,
            MediaStore.Audio.Media.ARTIST,
            MediaStore.Audio.Media.ALBUM,
            if (android.os.Build.VERSION.SDK_INT >= 30) MediaStore.Audio.Media.GENRE else null,
            MediaStore.Audio.Media.DURATION,
            MediaStore.Audio.Media.DISPLAY_NAME,
        ).toTypedArray()
        val items = mutableListOf<String>()
        val meta = mutableMapOf<String, uniffi.tuneux_ffilayerx.TrackMetadata>()
        val displayNames = mutableMapOf<String, String>()
        val genres = mutableMapOf<String, String>()
        val genreById = mutableMapOf<Long, String>()
        runCatching {
            context.contentResolver.query(
                MediaStore.Audio.Genres.EXTERNAL_CONTENT_URI,
                arrayOf(MediaStore.Audio.Genres._ID, MediaStore.Audio.Genres.NAME),
                null,
                null,
                null,
            )?.use { gc ->
                while (gc.moveToNext()) {
                    val gid = gc.getLong(0)
                    val gname = gc.getString(1) ?: continue
                    context.contentResolver.query(
                        MediaStore.Audio.Genres.Members.getContentUri("external", gid),
                        arrayOf(MediaStore.Audio.Genres.Members.AUDIO_ID),
                        null,
                        null,
                        null,
                    )?.use { mc ->
                        while (mc.moveToNext()) genreById[mc.getLong(0)] = gname
                    }
                }
            }
        }.onFailure {
            android.util.Log.i("tuneux-engine", "genre scan failed: $it")
        }
        val cursor = runCatching {
            context.contentResolver.query(
                MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
                projection,
                null,
                null,
                MediaStore.Audio.Media.TITLE + " ASC",
            )
        }.getOrElse {
            android.util.Log.i("tuneux-engine", "media scan failed: $it")
            return
        }
        cursor?.use { c ->
            val idCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media._ID)
            val titleCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.TITLE)
            val artistCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ARTIST)
            val albumCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ALBUM)
            val genreCol = if (android.os.Build.VERSION.SDK_INT >= 30) {
                cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.GENRE)
            } else {
                -1
            }
            val durationCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DURATION)
            val nameCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DISPLAY_NAME)
            val base = MediaStore.Audio.Media.EXTERNAL_CONTENT_URI.toString()
            while (c.moveToNext()) {
                val id = c.getLong(idCol)
                val uri = "$base/$id"
                items.add(uri)
                displayNames[uri] = c.getString(nameCol)
                val directGenre = if (genreCol >= 0) c.getString(genreCol) else null
                genres[uri] = directGenre?.takeIf { it.isNotBlank() }
                    ?: genreById[id]
                    ?: "未知流派"
                meta[uri] = uniffi.tuneux_ffilayerx.TrackMetadata(
                    title = tagOrNull(c.getString(titleCol))
                        ?: c.getString(nameCol)?.let(MediaNames::stripExtension)?.takeIf { it.isNotBlank() },
                    artist = tagOrNull(c.getString(artistCol)),
                    album = tagOrNull(c.getString(albumCol)),
                    trackNumber = null,
                    durationS = c.getLong(durationCol) / 1000.0,
                    sampleRate = null,
                    channels = null,
                    bitsPerSample = null,
                    codecName = null,
                )
            }
        }
        android.util.Log.i("tuneux-engine", "media scan: items=${items.size}")
        // 库与队列分离：扫描结果进全库收藏集（替换陈旧 media:// 条目），不进队列。
        LibraryStore.replaceMediaItems(context, items)
        LibraryStore.putAll(meta)
        LibraryStore.displayNames.value = LibraryStore.displayNames.value + displayNames
        LibraryStore.genres.value = LibraryStore.genres.value + genres
    }

    /// 系统媒体库对缺失标签会给出 `<unknown>`，这不是文件内部信息，按缺失处理。
    private fun tagOrNull(value: String?): String? = value
        ?.trim()
        ?.takeIf { it.isNotEmpty() && !it.equals("<unknown>", ignoreCase = true) }
}
