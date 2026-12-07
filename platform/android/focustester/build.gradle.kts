// 抢焦点测试模块：不含版本号（仅验证用）。
plugins {
    id("com.android.application") version "9.5.2"
}

android {
    namespace = "tuneux.focustester"
    compileSdk = 36
    defaultConfig {
        minSdk = 29
        targetSdk = 36
    }
}
