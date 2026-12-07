// 引擎持有与状态中枢：前台 Service 创建并持有 FfiEngine（Activity 可重建、
// 播放不中断）；UI / Service / 通知经 StateFlow 共享同一份状态。
package tuneux.android.stage0

import android.content.Context
import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import uniffi.tuneux_ffilayerx.EngineCommand
import uniffi.tuneux_ffilayerx.EngineEvent
import uniffi.tuneux_ffilayerx.EngineListener
import uniffi.tuneux_ffilayerx.FfiEngine
import uniffi.tuneux_ffilayerx.PlaybackSnapshot

object EngineHolder {
    private const val TAG = "tuneux-engine"

    var appContext: Context? = null
        private set

    /// Service 注入播放环境能力；引擎与这些钩子都就绪后才能恢复播放。
    var requestFocus: (() -> Unit)? = null
    var releaseFocus: (() -> Unit)? = null
    var onUserPlay: (() -> Unit)? = null

    var engine: FfiEngine? = null
        private set

    private val _snapshot = MutableStateFlow<PlaybackSnapshot?>(null)
    val snapshot = _snapshot.asStateFlow()

    private val _currentPath = MutableStateFlow<String?>(null)
    val currentPath = _currentPath.asStateFlow()

    private val _lastEvent = MutableStateFlow("（无事件）")
    val lastEvent = _lastEvent.asStateFlow()

    private val _playlist = MutableStateFlow<List<String>>(emptyList())
    val playlist = _playlist.asStateFlow()

    private var starting = false
    private var environmentReady = false
    private var pendingInit: (() -> Unit)? = null
    private var pendingUserAction: (() -> Unit)? = null
    @Volatile
    private var generation = 0L

    @Synchronized
    fun start(context: Context) {
        if (engine != null || starting) return
        starting = true
        appContext = context.applicationContext
        generation += 1
        val ticket = generation
        Thread {
            val code = runCatching { NativeInit.init(context.applicationContext) }.getOrElse {
                android.util.Log.e(TAG, "native init failed: $it")
                finishStartFailure(ticket)
                return@Thread
            }
            Log.i(TAG, "native init: $code")
            val created = runCatching { FfiEngine(0.5f) }.getOrElse {
                android.util.Log.e(TAG, "engine start failed: $it")
                finishStartFailure(ticket)
                return@Thread
            }
            created.setListener(
                object : EngineListener {
                    override fun onEvent(event: EngineEvent) {
                        if (!isCurrentGeneration(ticket)) return
                        Log.i(TAG, "event: $event")
                        _lastEvent.value = event.toString()
                        when (event) {
                            is EngineEvent.TrackFinished -> advanceNext()
                            is EngineEvent.TrackFailed -> {
                                android.util.Log.i(TAG, "trackFailed: ${engine?.takeLastError()}")
                                consecutiveFailures++
                                if (consecutiveFailures < 10) {
                                    advanceNext()
                                } else {
                                    _currentPath.value = null
                                    releaseFocus?.invoke()
                                }
                            }
                            else -> {}
                        }
                    }
                },
            )
            if (!installEngine(ticket, created)) {
                created.destroy()
                return@Thread
            }
            Log.i(TAG, "engine started")
            completePendingInit()
        }.start()
    }

    private fun isCurrentGeneration(ticket: Long) = ticket == generation

    @Synchronized
    private fun finishStartFailure(ticket: Long) {
        if (isCurrentGeneration(ticket)) starting = false
    }

    @Synchronized
    private fun installEngine(ticket: Long, created: FfiEngine): Boolean {
        if (!isCurrentGeneration(ticket)) return false
        engine = created
        starting = false
        return true
    }

    fun markPlaybackEnvironmentReady(restore: () -> Unit) {
        synchronized(this) {
            environmentReady = true
            pendingInit = restore
        }
        completePendingInit()
    }

    @Synchronized
    private fun completePendingInit() {
        if (engine == null || !environmentReady) return
        val restore = pendingInit
        pendingInit = null
        val context = appContext ?: return
        SettingsStore.applyToEngine(context)
        restore?.invoke()
        val action = pendingUserAction
        pendingUserAction = null
        action?.invoke()
    }

    @Synchronized
    fun stop() {
        generation += 1
        starting = false
        environmentReady = false
        pendingInit = null
        pendingUserAction = null
        EffectsStore.resetForEngineRecreation()
        engine?.destroy()
        engine = null
        onUserPlay = null
    }

    private var consecutiveFailures = 0

    /// 随机与循环是两个独立维度：随机决定选曲方式，repeatMode 决定末尾行为。
    var shuffleEnabled: Boolean = false
    var repeatMode: String = "list"

    /// 自动连播不记录最近播放；播放链真正停止时立即释放焦点。
    private fun advanceNext() {
        val list = _playlist.value
        if (list.isEmpty()) {
            _currentPath.value = null
            releaseFocus?.invoke()
            return
        }
        val current = _currentPath.value
        when {
            repeatMode == "single" -> if (current != null) playInternal(current)
            shuffleEnabled -> {
                val candidates = if (list.size > 1) list.filter { it != current } else list
                playInternal(candidates.random())
            }
            else -> {
                val index = list.indexOf(current)
                val next = if (index >= 0) (index + 1) % list.size else 0
                if (repeatMode == "order" && index == list.size - 1) {
                    _currentPath.value = null
                    releaseFocus?.invoke()
                } else {
                    playInternal(list[next])
                }
            }
        }
    }

    /// 播放整组（媒体库入口语义）：队列替换为该组，从第一首开始播放。
    fun playGroup(tracks: List<String>) {
        if (tracks.isEmpty()) return
        _playlist.value = tracks
        playItem(tracks.first())
    }

    /// 从媒体库点播单曲：先确保条目在队列（去重追加），再播放。
    fun playFromLibrary(item: String) {
        if (!_playlist.value.contains(item)) _playlist.value = _playlist.value + item
        playItem(item)
    }

    /// 只有用户主动点播才清零失败计数并记录最近播放。
    fun playItem(item: String) {
        consecutiveFailures = 0
        if (playInternal(item, recordRecent = true)) onUserPlay?.invoke()
    }

    private fun playInternal(item: String, recordRecent: Boolean = false): Boolean {
        val engineNow = engine ?: run {
            val context = appContext ?: return false
            // Service 正在重建时先登记动作，等引擎与播放环境都就绪后再执行，
            // 不再把用户点击直接丢掉。
            pendingUserAction = { playInternal(item, recordRecent) }
            context.startForegroundService(
                android.content.Intent(context, PlaybackService::class.java),
            )
            return true
        }
        if (item.startsWith("cue://")) return playCueTrack(item, engineNow, recordRecent)
        if (item.startsWith("content://")) {
            val context = appContext ?: return false
            val pfd = runCatching {
                context.contentResolver.openFileDescriptor(android.net.Uri.parse(item), "r")
            }.getOrNull() ?: return false
            val fd = pfd.detachFd()
            val hint = LibraryStore.displayNames.value[item] ?: item.substringAfterLast('/')
            android.util.Log.i(TAG, "playFd: hint=$hint fd=$fd")
            requestFocus?.invoke()
            engineNow.send(EngineCommand.PlayFd(fd, hint))
            _currentPath.value = item
            if (recordRecent) LibraryStore.recordRecent(context, item)
            return true
        }
        return play(item, engineNow, recordRecent)
    }

    private fun play(path: String, engineNow: FfiEngine, recordRecent: Boolean): Boolean {
        requestFocus?.invoke()
        engineNow.send(EngineCommand.Play(path))
        _currentPath.value = path
        if (recordRecent) appContext?.let { LibraryStore.recordRecent(it, path) }
        return true
    }

    private fun playCueTrack(item: String, engineNow: FfiEngine, recordRecent: Boolean): Boolean {
        val body = item.removePrefix("cue://")
        val parts = body.split('|')
        if (parts.size < 4) return false
        val audio = parts[0]
        val start = parts[1].toDoubleOrNull() ?: 0.0
        val end = parts[2].toDoubleOrNull() ?: -1.0
        val title = parts[3]
        if (audio.startsWith("content://")) {
            val context = appContext ?: return false
            val pfd = runCatching {
                context.contentResolver.openFileDescriptor(android.net.Uri.parse(audio), "r")
            }.getOrNull() ?: return false
            val fd = pfd.detachFd()
            val hint = LibraryStore.displayNames.value[audio] ?: audio.substringAfterLast('/')
            requestFocus?.invoke()
            engineNow.send(EngineCommand.PlayRangeFd(fd, hint, start, if (end < 0) null else end))
        } else {
            requestFocus?.invoke()
            engineNow.send(EngineCommand.PlayRange(audio, start, if (end < 0) null else end))
        }
        _currentPath.value = "cue://$audio|$start|$end|$title"
        if (recordRecent) appContext?.let { LibraryStore.recordRecent(it, item) }
        return true
    }

    /// 冷启动自动断点恢复：不是用户主动点播，不改最近播放，也不清除停止标记。
    fun playResumeItem(item: String, secs: Double): Boolean {
        val engineNow = engine ?: run {
            android.util.Log.e(TAG, "resume skipped: engine not ready")
            return false
        }
        if (item.startsWith("content://")) {
            val context = appContext ?: return false
            val pfd = runCatching {
                context.contentResolver.openFileDescriptor(android.net.Uri.parse(item), "r")
            }.getOrNull() ?: return false
            val fd = pfd.detachFd()
            val hint = LibraryStore.displayNames.value[item] ?: item.substringAfterLast('/')
            requestFocus?.invoke()
            engineNow.send(EngineCommand.PlayResumeFd(fd, hint, secs))
        } else {
            requestFocus?.invoke()
            engineNow.send(EngineCommand.PlayResume(item, secs))
        }
        _currentPath.value = item
        return true
    }

    /// 导入文件到播放列表（按路径去重，保持追加顺序；.cue 自动展开分轨）。
    fun importFiles(paths: List<String>) {
        val merged = _playlist.value.toMutableList()
        paths.forEach { item ->
            val expanded = CueLoader.expandIfCue(item) ?: listOf(item)
            expanded.forEach { if (!merged.contains(it)) merged.add(it) }
        }
        _playlist.value = merged
    }

    fun setPlaylist(files: List<String>) {
        _playlist.value = files
    }

    /// 播放下一首：去重后插入当前曲之后，再立即播放目标项。
    fun playNext(item: String) {
        val current = _playlist.value.toMutableList()
        current.remove(item)
        val currentIndex = current.indexOf(_currentPath.value)
        current.add((currentIndex + 1).coerceIn(0, current.size), item)
        _playlist.value = current
        playItem(item)
    }

    /// 加入队列：playNext=true 时插到当前曲之后，否则追加到队尾。
    fun enqueue(paths: List<String>, playNext: Boolean = false) {
        val current = _playlist.value.toMutableList()
        val incoming = paths.flatMap { item -> CueLoader.expandIfCue(item) ?: listOf(item) }
            .filterNot { current.contains(it) }
        if (incoming.isEmpty()) return
        val currentIndex = current.indexOf(_currentPath.value)
        val insertAt = if (playNext && currentIndex >= 0) currentIndex + 1 else current.size
        current.addAll(insertAt, incoming)
        _playlist.value = current
    }

    /// 拖拽重排：只改变队列顺序，不重启当前曲。
    fun moveItem(from: Int, to: Int) {
        val current = _playlist.value.toMutableList()
        if (from !in current.indices) return
        val item = current.removeAt(from)
        current.add(to.coerceIn(0, current.size), item)
        _playlist.value = current
    }

    /// 清空队列并停止当前播放。
    fun clearPlaylist() {
        stopPlayback()
        _playlist.value = emptyList()
        _currentPath.value = null
    }

    /// 移除选中项（播放列表多选操作）。
    fun removeItems(items: Set<String>) {
        if (_currentPath.value in items) stopPlayback()
        _playlist.value = _playlist.value.filterNot { it in items }
        if (_currentPath.value in items) _currentPath.value = null
    }

    /// 选中项置顶：两组内部均保持原相对顺序，不改变当前播放。
    fun moveItemsToTop(items: Set<String>) {
        if (items.isEmpty()) return
        val current = _playlist.value
        val selected = current.filter { it in items }
        if (selected.isEmpty()) return
        _playlist.value = selected + current.filterNot { it in items }
    }

    private fun pauseInternal(release: Boolean) {
        android.util.Log.i(TAG, "cmd pause releaseFocus=$release")
        if (release) releaseFocus?.invoke()
        engine?.send(EngineCommand.Pause)
    }

    /// 用户主动暂停：释放焦点。
    fun pause() = pauseInternal(release = true)

    /// 永久丢失才释放；临时丢失保留请求，等待 GAIN 自动恢复。
    fun pauseForFocusLoss(permanent: Boolean) = pauseInternal(release = permanent)

    /// 系统自动恢复：重新申请焦点，但不清除用户停止标记。
    fun resume(): Boolean {
        val current = _currentPath.value
        val snapshot = _snapshot.value
        if (current != null &&
            (engine == null || snapshot?.atEof == true || (snapshot?.durationS ?: 0.0) <= 0.0)
        ) {
            // 曲终、停止或 Service 重建后，旧引擎已无已加载源；Resume 不会恢复
            // 当前曲目，必须按当前路径重新起播（播放路径内部会处理引擎未就绪）。
            return playInternal(current)
        }
        val engineNow = engine ?: return false
        android.util.Log.i(TAG, "cmd resume")
        requestFocus?.invoke()
        engineNow.send(EngineCommand.Resume)
        return true
    }

    /// 用户主动恢复：与自动恢复分开处理停止标记。
    fun resumeFromUser() {
        if (resume()) onUserPlay?.invoke()
    }

    fun stopPlayback() {
        releaseFocus?.invoke()
        engine?.send(EngineCommand.Stop)
    }

    fun togglePlayPause() {
        val playing = _snapshot.value?.playing == true
        if (playing) pause() else resumeFromUser()
    }

    /// 定位（相对当前曲目：CUE 分轨按区间内秒数，普通曲目即文件秒数）。
    ///
    /// 引擎 position 是源文件绝对时间轴，CUE 分轨必须加上区间起点；
    /// 界面与系统媒体控制都传相对值。
    fun seek(secs: Double) {
        val absolute = CueLoader.cueStart(_currentPath.value) + secs
        android.util.Log.i("tuneux-engine", "cmd seek=$secs (abs=$absolute)")
        engine?.send(EngineCommand.Seek(absolute))
    }

    fun setVolume(volume: Float) = engine?.send(EngineCommand.SetVolume(volume)) ?: Unit

    /// 上一首 / 下一首（按播放列表顺序，循环）。
    fun prev() {
        val list = _playlist.value
        if (list.isEmpty()) return
        val index = list.indexOf(_currentPath.value)
        val target = if (index > 0) index - 1 else list.size - 1
        playItem(list[target])
    }

    fun next() {
        val list = _playlist.value
        if (list.isEmpty()) return
        val index = list.indexOf(_currentPath.value)
        val target = if (index >= 0) (index + 1) % list.size else 0
        android.util.Log.i("tuneux-engine", "next: index=$index target=$target size=${list.size} current=${_currentPath.value}")
        playItem(list[target])
    }

    fun setReplayGainEnabled(enabled: Boolean) =
        engine?.send(EngineCommand.SetReplayGainEnabled(enabled)) ?: Unit

    fun setMedium(name: String) = engine?.send(EngineCommand.SetMedium(name)) ?: Unit

    fun tick() {
        _snapshot.value = engine?.snapshot()
    }
}
