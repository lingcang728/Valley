$ErrorActionPreference = "Stop"
if (!$env:GRADLE_USER_HOME -and (Test-Path G:\build_cache\gradle)) { $env:GRADLE_USER_HOME = 'G:\build_cache\gradle' }
if (!$env:ANDROID_HOME -and (Test-Path G:\build_cache\android-sdk)) { $env:ANDROID_HOME = 'G:\build_cache\android-sdk' }
if (!$env:JAVA_HOME -and (Test-Path G:\build_cache\jdk-21)) { $env:JAVA_HOME = 'G:\build_cache\jdk-21' }
if (!$env:VALLEY_ANDROID_BUILD) { $env:VALLEY_ANDROID_BUILD = 'G:\build_cache\valley-android' }
Push-Location "$PSScriptRoot\..\android"
try {
    foreach ($c in "core", "ime") {
        cargo test --manifest-path $c/Cargo.toml --lib
        if ($LASTEXITCODE) { throw "Android Rust tests failed" }
    }
    & .\gradlew.bat testReleaseUnitTest --no-daemon --max-workers=2
    if ($LASTEXITCODE) { throw "Android JVM tests failed" }
} finally { Pop-Location }
