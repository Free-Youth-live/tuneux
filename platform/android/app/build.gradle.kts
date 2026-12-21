// 阶段0 验证工程：不写 versionName / versionCode（版本号遵循发布规则）。
plugins {
    id("com.android.application") version "9.5.2"
    // AGP 9 起 Kotlin 支持内置，不再使用 org.jetbrains.kotlin.android 插件。
    kotlin("plugin.compose") version "2.4.21"
}

android {
    // 临时包名，仅阶段0 验证用；正式包名另行确定。
    namespace = "tuneux.android.stage0"
    compileSdk = 36
    defaultConfig {
        minSdk = 29
        targetSdk = 36
        ndk {
            abiFilters += "arm64-v8a"
        }
    }
    buildFeatures {
        compose = true
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets {
        getByName("main") {
            // UniFFI 生成的 Kotlin 绑定（uniffi-bindgen 0.32.2，与运行时同版）。
            kotlin.srcDir("generated")
            assets.srcDir("$buildDir/ffmpeg-assets")
        }
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.11.01"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material3:material3")
    // 图标集（导航/传输控制/音效面板用；BOM 管理版本）。
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.activity:activity-compose:1.12.3")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.10.0")
    // 通知（NotificationCompat + MediaStyle）与核心扩展。
    implementation("androidx.core:core-ktx:1.17.0")
    implementation("androidx.media:media:1.7.1")
    // SAF 目录/文档枚举。
    implementation("androidx.documentfile:documentfile:1.0.1")
    // 折叠屏 FoldingFeature（半开 tabletop / 铰链检测）。
    implementation("androidx.window:window:1.3.0")
    // UniFFI Kotlin 绑定在 Android 上经 JNA 加载 .so（AAR 形态携带 Android 原生库）。
    implementation("net.java.dev.jna:jna:5.19.1@aar")
}
