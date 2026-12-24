plugins {
    id("com.android.application") version "9.4.1" apply false
}

// 项目路径里有中文，构建产物放到纯英文路径，避开 aapt 和 dex 工具的编码问题。
providers.environmentVariable("VALLEY_ANDROID_BUILD").orNull?.let { root ->
    allprojects { layout.buildDirectory = file("$root/${project.name}") }
}