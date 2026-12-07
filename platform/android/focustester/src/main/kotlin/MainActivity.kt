// 抢焦点测试 App：启动即请求音频焦点（促使 tuneux 收到 AUDIOFOCUS_LOSS），
// 退出即释放（促使 GAIN 恢复）。仅用于验证，无界面逻辑。
package tuneux.focustester

import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Bundle

class MainActivity : android.app.Activity() {
    private var request: AudioFocusRequest? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val manager = getSystemService(AudioManager::class.java)
        request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build(),
            )
            .build()
        manager.requestAudioFocus(request!!)
    }

    override fun onDestroy() {
        request?.let { getSystemService(AudioManager::class.java).abandonAudioFocusRequest(it) }
        super.onDestroy()
    }
}
