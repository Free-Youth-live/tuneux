// tuneux-x 安卓 · 阶段0 最小播放验证工程
// 正式应用名与包名另行确定；本工程仅用于「真实引擎 + FFI + 安卓音频后端」出声验证。
pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}
dependencyResolutionManagement {
    repositories {
        google()
        mavenCentral()
    }
}
rootProject.name = "tuneux-android-stage0"
include(":app")
include(":focustester")
