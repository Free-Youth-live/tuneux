package tuneux.android.stage0.ui

import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext
import tuneux.android.stage0.SettingsStore

/**
 * 框架期轻量 i18n：按设置语言在中文 / 英文间二选一。
 * 后续可下沉到资源文件（strings.xml），当前以单点助手保证两语齐全。
 */
/** 普通函数版（非 Composable 上下文用）。 */
fun tr(isZh: Boolean, zh: String, en: String): String = if (isZh) zh else en

/** Composable 版：自动读设置语言。 */
@Composable
fun tr(zh: String, en: String): String =
    tr(SettingsStore.lang(LocalContext.current) == "zh", zh, en)