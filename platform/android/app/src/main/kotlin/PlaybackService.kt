// 前台播放服务：持有引擎、轮询快照、维护 MediaSession 与 MediaStyle 通知。
// 生命周期与 Activity 解耦：锁屏/切后台继续播放，通知栏可暂停/恢复/停止。
package tuneux.android.stage0

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.IBinder
import android.os.SystemClock
import androidx.core.app.NotificationCompat
import androidx.media.app.NotificationCompat.MediaStyle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking

class PlaybackService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var mediaSession: MediaSession? = null

    private var resumeOnGain = false
    private var ducked = false
    private val focusListener = android.media.AudioManager.OnAudioFocusChangeListener { change ->
        when (change) {
            android.media.AudioManager.AUDIOFOCUS_LOSS -> {
                resumeOnGain = false
                EngineHolder.pauseForFocusLoss(permanent = true)
            }
            android.media.AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                resumeOnGain = EngineHolder.snapshot.value?.playing == true
                EngineHolder.pauseForFocusLoss(permanent = false)
            }
            android.media.AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
                if (!ducked) {
                    ducked = true
                    // 按当前音量比例衰减，避免低音量用户被反向放大到 15%。
                    EngineHolder.setVolume(SettingsStore.volume(applicationContext) * 0.15f)
                }
            }
            android.media.AudioManager.AUDIOFOCUS_GAIN -> {
                if (ducked) {
                    ducked = false
                    EngineHolder.setVolume(SettingsStore.volume(applicationContext))
                }
                if (resumeOnGain) {
                    resumeOnGain = false
                    EngineHolder.resume()
                }
            }
        }
    }
    private var focusRequest: android.media.AudioFocusRequest? = null
    private var noisyReceiver: android.content.BroadcastReceiver? = null
    private var sleepDeadline: Long? = null

    private data class MetadataKey(
        val title: String,
        val artist: String,
        val album: String,
        val durationMs: Long,
    )

    private fun metadataKey(): MetadataKey {
        val path = EngineHolder.currentPath.value
        val meta = path?.let { LibraryStore.metadata.value[it] }
        val duration = meta?.durationS ?: EngineHolder.snapshot.value?.durationS ?: 0.0
        return MetadataKey(
            title = currentTitle(),
            artist = meta?.artist ?: "",
            album = meta?.album ?: "",
            durationMs = (duration * 1000).toLong(),
        )
    }

    private fun updateSessionMetadata() {
        val key = metadataKey()
        mediaSession?.setMetadata(
            android.media.MediaMetadata.Builder()
                .putString(android.media.MediaMetadata.METADATA_KEY_TITLE, key.title)
                .putString(android.media.MediaMetadata.METADATA_KEY_ARTIST, key.artist)
                .putString(android.media.MediaMetadata.METADATA_KEY_ALBUM, key.album)
                .putLong(android.media.MediaMetadata.METADATA_KEY_DURATION, key.durationMs)
                .build(),
        )
    }

    private fun updatePlaybackState() {
        val snapshot = EngineHolder.snapshot.value
        val state = when {
            EngineHolder.currentPath.value == null -> PlaybackState.STATE_STOPPED
            snapshot?.playing == true -> PlaybackState.STATE_PLAYING
            else -> PlaybackState.STATE_PAUSED
        }
        // 系统媒体控制的位置与 seek 都是「当前曲目相对时间」：CUE 分轨的
        // 引擎 position 是源文件绝对时间轴，须减去区间起点。
        val cueStart = CueLoader.cueStart(EngineHolder.currentPath.value)
        val position = (((snapshot?.positionS ?: 0.0) - cueStart).coerceAtLeast(0.0) * 1000)
            .toLong()
        mediaSession?.setPlaybackState(
            PlaybackState.Builder()
                .setActions(
                    PlaybackState.ACTION_PLAY or
                        PlaybackState.ACTION_PAUSE or
                        PlaybackState.ACTION_STOP or
                        PlaybackState.ACTION_SKIP_TO_NEXT or
                        PlaybackState.ACTION_SKIP_TO_PREVIOUS or
                        PlaybackState.ACTION_SEEK_TO,
                )
                .setState(state, position, if (state == PlaybackState.STATE_PLAYING) 1.0f else 0.0f)
                .build(),
        )
    }

    private fun notifyNow() {
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, buildNotification())
    }

    private fun startSleepTimer(minutes: Int) {
        sleepDeadline = SystemClock.elapsedRealtime() + minutes * 60_000L
        notifyNow()
    }

    private fun cancelSleepTimer() {
        sleepDeadline = null
        notifyNow()
    }

    private fun sleepRemaining(): String {
        val deadline = sleepDeadline ?: return "tuneux"
        val minutes = ((deadline - SystemClock.elapsedRealtime() + 59_999) / 60_000).coerceAtLeast(0)
        return if (SettingsStore.lang(applicationContext) == "zh") {
            "睡眠定时：剩 $minutes 分钟"
        } else {
            "Sleep timer: $minutes min left"
        }
    }

    override fun onCreate() {
        super.onCreate()
        EngineHolder.start(applicationContext)
        registerNoisyReceiver()
        EngineHolder.requestFocus = { acquireAudioFocus() }
        EngineHolder.releaseFocus = { abandonAudioFocus() }
        EngineHolder.onUserPlay = { clearUserStopped() }
        createChannel()
        mediaSession = MediaSession(this, "tuneux").apply {
            setCallback(
                object : MediaSession.Callback() {
                    override fun onPlay() = EngineHolder.resumeFromUser()
                    override fun onPause() = EngineHolder.pause()
                    override fun onStop() = stopByUser()
                    override fun onSkipToNext() = EngineHolder.next()
                    override fun onSkipToPrevious() = EngineHolder.prev()
                    override fun onSeekTo(pos: Long) = EngineHolder.seek(pos / 1000.0)
                },
            )
            isActive = true
        }
        startForeground(NOTIFICATION_ID, buildNotification())
        LibraryStore.restore(applicationContext)
        // 文件浏览器可见根目录（SAF 授权目录）同样按持久值恢复。
        SafRoots.restore(applicationContext)
        EngineHolder.markPlaybackEnvironmentReady { restorePlaylist() }

        scope.launch {
            var lastTitle: String? = null
            var lastMetadata: MetadataKey? = null
            var lastPlaying: Boolean? = null
            var lastStateUpdate = 0L
            var lastSleepText: String? = null
            var ticks = 0
            while (isActive) {
                EngineHolder.tick()
                ticks++
                if (ticks % 50 == 0) savePlaylist()
                if (ticks % 20 == 0) {
                    val s = EngineHolder.snapshot.value
                    android.util.Log.i(
                        "tuneux-engine",
                        "snap pos=${s?.positionS} dur=${s?.durationS} playing=${s?.playing} title=${currentTitle()}",
                    )
                }

                val title = currentTitle()
                if (title != lastTitle) {
                    lastTitle = title
                    notifyNow()
                }
                val metadata = metadataKey()
                if (metadata != lastMetadata) {
                    lastMetadata = metadata
                    updateSessionMetadata()
                }
                val playing = EngineHolder.snapshot.value?.playing == true
                val now = android.os.SystemClock.elapsedRealtime()
                if (playing != lastPlaying || now - lastStateUpdate >= 1000) {
                    lastPlaying = playing
                    lastStateUpdate = now
                    updatePlaybackState()
                }
                val sleepText = sleepRemaining()
                if (sleepText != lastSleepText) {
                    lastSleepText = sleepText
                    notifyNow()
                }
                sleepDeadline?.let { deadline ->
                    if (SystemClock.elapsedRealtime() >= deadline) {
                        android.util.Log.i("tuneux-engine", "sleep timer fired")
                        EngineHolder.stopPlayback()
                        cancelSleepTimer()
                    }
                }
                delay(100)
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_PLAY_PAUSE -> EngineHolder.togglePlayPause()
            ACTION_PREV -> EngineHolder.prev()
            ACTION_NEXT -> EngineHolder.next()
            ACTION_STOP -> stopByUser()
            ACTION_SLEEP -> {
                val minutes = intent.getIntExtra("minutes", -1)
                if (minutes <= 0) cancelSleepTimer() else startSleepTimer(minutes)
            }
        }
        return START_STICKY
    }

    private fun stopByUser() {
        markUserStopped()
        EngineHolder.stopPlayback()
        LibraryStore.flush(applicationContext)
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        super.onTaskRemoved(rootIntent)
        stopByUser()
    }

    private fun markUserStopped() {
        getSharedPreferences("tuneux-service", MODE_PRIVATE)
            .edit().putBoolean("userStopped", true).apply()
    }

    private fun clearUserStopped() {
        getSharedPreferences("tuneux-service", MODE_PRIVATE)
            .edit().putBoolean("userStopped", false).apply()
    }

    private fun userStopped(): Boolean =
        getSharedPreferences("tuneux-service", MODE_PRIVATE).getBoolean("userStopped", false)

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        savePlaylist()
        LibraryStore.flush(applicationContext)
        abandonAudioFocus()
        EngineHolder.requestFocus = null
        EngineHolder.releaseFocus = null
        EngineHolder.onUserPlay = null
        noisyReceiver?.let { unregisterReceiver(it) }
        noisyReceiver = null
        runBlocking {
            // 等后台 tick 退出后再销毁引擎，避免并发调用已经进入释放流程的 FFI。
            scope.coroutineContext[Job]?.cancelAndJoin()
        }
        mediaSession?.release()
        mediaSession = null
        EngineHolder.stop()
        super.onDestroy()
    }

    private fun createChannel() {
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL_ID, "播放控制", NotificationManager.IMPORTANCE_LOW),
        )
    }

    private fun actionIntent(action: String): PendingIntent =
        PendingIntent.getService(
            this,
            action.hashCode(),
            Intent(this, PlaybackService::class.java).setAction(action),
            PendingIntent.FLAG_IMMUTABLE,
        )

    private fun buildNotification(): android.app.Notification {
        val zh = SettingsStore.lang(applicationContext) == "zh"
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(currentTitle())
            .setContentText(sleepRemaining())
            .setOngoing(true)
            .addAction(android.R.drawable.ic_media_previous, if (zh) "上一曲" else "Previous", actionIntent(ACTION_PREV))
            .addAction(android.R.drawable.ic_media_play, if (zh) "播放/暂停" else "Play/Pause", actionIntent(ACTION_PLAY_PAUSE))
            .addAction(android.R.drawable.ic_media_next, if (zh) "下一曲" else "Next", actionIntent(ACTION_NEXT))
            .addAction(android.R.drawable.ic_delete, if (zh) "停止" else "Stop", actionIntent(ACTION_STOP))
            .setStyle(
                MediaStyle()
                    .setMediaSession(mediaSession?.sessionToken?.let {
                        android.support.v4.media.session.MediaSessionCompat.Token.fromToken(it)
                    })
                    .setShowActionsInCompactView(0, 1, 2),
            )
            .build()
    }

    private fun acquireAudioFocus() {
        if (focusRequest != null) return
        val manager = getSystemService(android.media.AudioManager::class.java)
        val request = android.media.AudioFocusRequest
            .Builder(android.media.AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(
                android.media.AudioAttributes.Builder()
                    .setUsage(android.media.AudioAttributes.USAGE_MEDIA)
                    .setContentType(android.media.AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build(),
            )
            .setOnAudioFocusChangeListener(focusListener)
            .build()
        focusRequest = request
        val result = manager.requestAudioFocus(request)
        if (result == android.media.AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            android.util.Log.i("tuneux-engine", "audio focus granted")
        } else {
            android.util.Log.e("tuneux-engine", "audio focus request failed: $result")
            focusRequest = null
        }
    }

    private fun abandonAudioFocus() {
        val manager = getSystemService(android.media.AudioManager::class.java)
        focusRequest?.let {
            manager.abandonAudioFocusRequest(it)
            android.util.Log.i("tuneux-engine", "audio focus abandoned")
        }
        focusRequest = null
        resumeOnGain = false
        if (ducked) {
            ducked = false
            EngineHolder.setVolume(SettingsStore.volume(applicationContext))
        }
    }

    private fun registerNoisyReceiver() {
        val filter = android.content.IntentFilter(android.media.AudioManager.ACTION_AUDIO_BECOMING_NOISY)
        val receiver = object : android.content.BroadcastReceiver() {
            override fun onReceive(context: android.content.Context?, intent: android.content.Intent?) {
                EngineHolder.pause()
            }
        }
        registerReceiver(receiver, filter)
        noisyReceiver = receiver
    }

    private fun currentTitle(): String {
        val path = EngineHolder.currentPath.value ?: return if (SettingsStore.lang(applicationContext) == "zh") {
            "未在播放"
        } else {
            "Not playing"
        }
        if (path.startsWith("cue://")) {
            val cueTitle = path.removePrefix("cue://").split('|').getOrNull(3)
            if (!cueTitle.isNullOrBlank()) return cueTitle
        }
        return LibraryStore.metadata.value[path]?.title?.takeIf { it.isNotBlank() }
            ?: LibraryStore.displayNames.value[path]
            ?: path.substringAfterLast('/')
    }

    private fun savePlaylist() {
        android.util.Log.i("tuneux-engine", "save: current=${EngineHolder.currentPath.value} pos=${EngineHolder.snapshot.value?.positionS}")
        runCatching {
            PlaylistStore.save(
                applicationContext,
                PlaylistState(
                    files = EngineHolder.playlist.value,
                    currentPath = EngineHolder.currentPath.value,
                    positionS = EngineHolder.snapshot.value?.positionS ?: 0.0,
                ),
            )
        }.onFailure {
            android.util.Log.e("tuneux-engine", "playlist save failed: $it")
        }
    }

    private fun restorePlaylist() {
        val state = PlaylistStore.load(applicationContext)
        android.util.Log.i("tuneux-engine", "restore: files=${state.files.size} current=${state.currentPath} pos=${state.positionS}")
        if (state.files.isNotEmpty() || state.currentPath != null) {
            EngineHolder.setPlaylist(state.files)
        }
        val path = state.currentPath
        if (path != null && state.positionS > 5.0 && !userStopped()) {
            if (path.startsWith("content://") || java.io.File(path).exists()) {
                EngineHolder.playResumeItem(path, state.positionS)
            }
        }
    }

    companion object {
        private const val CHANNEL_ID = "playback"
        private const val NOTIFICATION_ID = 1
        const val ACTION_PLAY_PAUSE = "tuneux.android.stage0.PLAY_PAUSE"
        const val ACTION_PREV = "tuneux.android.stage0.PREV"
        const val ACTION_NEXT = "tuneux.android.stage0.NEXT"
        const val ACTION_STOP = "tuneux.android.stage0.STOP"
        const val ACTION_SLEEP = "tuneux.android.stage0.SLEEP"
    }
}
