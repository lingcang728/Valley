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
        versionCode = 15
        versionName = "0.5.3"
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

androidComponents {
    beforeVariants(selector().withBuildType("release")) { variant ->
        variant.hostTests[com.android.build.api.variant.HostTestBuilder.UNIT_TEST_TYPE]?.enable = true
    }
}

dependencies {
    implementation("com.google.zxing:core:3.5.3")
    implementation("androidx.recyclerview:recyclerview:1.3.2")
    implementation("androidx.dynamicanimation:dynamicanimation:1.0.0")
    implementation("androidx.viewpager2:viewpager2:1.1.0")
    testImplementation("junit:junit:4.13.2")
}

// aapt 可以打包参数残缺的曲线，直到 Android 加载图标时才会崩溃。
val verifyVectorPaths by tasks.registering {
    val drawables = fileTree("src/main/res") { include("drawable*/*.xml") }
    inputs.files(drawables)
    doLast {
        val paths = Regex("""android:pathData\s*=\s*"([^"]+)"""")
        val commands = Regex("""([MLHVCSQTAZ])([^MLHVCSQTAZ]*)""", RegexOption.IGNORE_CASE)
        val numbers = Regex("""[-+]?(?:\d+\.?\d*|\.\d+)(?:[Ee][-+]?\d+)?""")
        val sizes = mapOf('M' to 2, 'L' to 2, 'H' to 1, 'V' to 1, 'C' to 6,
            'S' to 4, 'Q' to 4, 'T' to 2, 'A' to 7, 'Z' to 0)
        for (file in drawables) {
            for (path in paths.findAll(file.readText())) {
                for ((command, args) in commands.findAll(path.groupValues[1]).map { it.destructured }) {
                    val size = sizes.getValue(command.single().uppercaseChar())
                    val count = numbers.findAll(args).count()
                    check(if (size == 0) count == 0 else count > 0 && count % size == 0) {
                        "$file: $command expects groups of $size parameters, found $count"
                    }
                }
            }
        }
    }
}
tasks.named("preBuild") { dependsOn(verifyVectorPaths) }
