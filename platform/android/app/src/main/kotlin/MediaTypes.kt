// 可播音源事实源是 corex::KNOWN_AUDIO_EXTS；CUE 是播放列表容器，单独准入。
package tuneux.android.stage0

object MediaTypes {
    private val coreExts = run {
        NativeInit.ensureLoaded()
        uniffi.tuneux_ffilayerx.knownAudioExts().toSet()
    }

    /// 仅用于文件图标区分；视频容器只读取音轨，不显示画面。
    val VIDEO_EXTS = setOf(
        "mkv", "avi", "ts", "m2ts", "wmv", "mpg", "mpeg", "vob", "mp4", "mov", "rmvb",
    )

    val AUDIO_EXTS = coreExts - VIDEO_EXTS + setOf("cue")
    val PLAYABLE_EXTS = coreExts + setOf("cue")

    fun extOf(name: String?): String = name?.substringAfterLast('.', "")?.lowercase() ?: ""

    fun isAudio(name: String?): Boolean = extOf(name) in AUDIO_EXTS

    fun isVideo(name: String?): Boolean = extOf(name) in VIDEO_EXTS

    fun isPlaylist(name: String?): Boolean = extOf(name) in setOf("m3u", "m3u8")

    fun isPlayable(name: String?): Boolean = extOf(name) in PLAYABLE_EXTS
}