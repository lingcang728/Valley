plugins {
    id("com.android.application")
}

android {
    namespace = "local.valley.voice"
    compileSdk = 36

    defaultConfig {
        applicationId = "local.valley.voice"
        // 往别的应用里写字用的 AccessibilityService.InputMethod 从 Android 13 才有。
        minSdk = 33
        targetSdk = 36
        versionCode = 7
        versionName = "0.4.3"
        ndk { abiFilters += "arm64-v8a" }
    }

    buildFeatures { buildConfig = true }

    buildTypes {
        release {
            isMinifyEnabled = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // 自用包，和调试包同一把钥匙，互相覆盖安装时数据不丢。
            signingConfig = signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("com.google.zxing:core:3.5.3")
    implementation("androidx.recyclerview:recyclerview:1.3.2")
    implementation("androidx.dynamicanimation:dynamicanimation:1.0.0")
    implementation("androidx.viewpager2:viewpager2:1.1.0")
    testImplementation("junit:junit:4.13.2")
}
