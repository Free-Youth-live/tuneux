// 移动端媒体类型判据：与跨产品约定「播放列表准入 = 音频 + 视频」对齐。
// 扩展名事实源最终应收敛到 corex::KNOWN_AUDIO_EXTS（经 ffilayerx 暴露）；
// 在 FFI 判据导出前，此处与桌面端 KNOWN_AUDIO_EXTS 的音频子集保持一致。
package tuneux.android.stage0

object MediaTypes {
    /// 当前可播放的音频扩展名（含 CUE；大小写不敏感）。
    val AUDIO_EXTS = setOf(
        "mp3", "flac", "wav", "ogg", "oga", "opus", "m4a", "aac", "wma",
        "ape", "wv", "aiff", "aif", "dsf", "dff", "cue",
    )

    /// 视频容器扩展名（与桌面 KNOWN_AUDIO_EXTS 的视频子集一致）。
    /// 当前版本无视频音轨解码能力（FFmpeg 进程内库待 0.8.0 接入），
    /// 浏览可见、加入媒体库时按能力门控提示原因（跨产品约定的移动端条款）。
    val VIDEO_EXTS = setOf(
        "mkv", "avi", "ts", "m2ts", "wmv", "mpg", "mpeg", "vob", "mp4", "mov", "rmvb", "flv",
    )

    fun extOf(name: String?): String = name?.substringAfterLast('.', "")?.lowercase() ?: ""

    fun isAudio(name: String?): Boolean = extOf(name) in AUDIO_EXTS

    fun isVideo(name: String?): Boolean = extOf(name) in VIDEO_EXTS
}