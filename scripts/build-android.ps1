# 安卓端一键构建：transcribe.cpp（打补丁）→ Rust 核心 → APK，-Install 装到已连接的手机。
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-android.ps1 [-Config release|debug] [-Install] [-Serial 192.168.x.x:port]
param([ValidateSet('release', 'debug')][string]$Config = 'release', [switch]$Install, [string]$Serial = '')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$cache = 'G:\build_cache'
if (!(Get-Command cmake -ErrorAction SilentlyContinue)) {
    $vsCmake = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake"
    $env:PATH = "$vsCmake\CMake\bin;$vsCmake\Ninja;$env:PATH"
}
$src = "$cache\transcribe.cpp-0.6.0"
$out = "$cache\transcribe-android-sme2"
$ndk = $env:ANDROID_NDK_HOME
if (!$ndk) { $ndk = "$cache\android-sdk\ndk\28.2.13676358" }
$llvm = "$ndk\toolchains\llvm\prebuilt\windows-x86_64\bin"
$libs = "$root\android\app\src\main\jniLibs\arm64-v8a"

function Run([string]$exe, [string[]]$argv) {
    & $exe @argv
    if ($LASTEXITCODE -ne 0) { throw "$exe failed ($LASTEXITCODE)" }
}

& "$PSScriptRoot\test-android.ps1"
$names = 'ggml\src\libggml-base.so', 'ggml\src\libggml-cpu.so', 'ggml\src\libggml.so', 'src\libtranscribe.so'
if (-not (Test-Path $src)) {
    Run git @('clone', '--depth', '1', '--branch', 'v0.6.0', 'https://github.com/handy-computer/transcribe.cpp.git', $src)
}
# 每个补丁用源码里的特征符号判断是否已应用：补丁之间会改写相邻上下文，
# 单独 reverse --check 不可靠，按源码事实判断才能幂等升级已有构建缓存。
$patches = @(
    @{ File = 'transcribe-cpu-repack.patch'; Symbol = 'allocate_repacked_weights'; Source = 'src\transcribe-load-common.cpp' },
    @{ File = 'transcribe-prefetch.patch'; Symbol = 'valley_repacked_buffer'; Source = 'src\arch\cohere_v2\model.cpp' },
    @{ File = 'transcribe-threadpool.patch'; Symbol = 'valley_bind_cpu_threadpool'; Source = 'src\transcribe.cpp' },
    @{ File = 'transcribe-android-perf.patch'; Symbol = 'valley_prepare_cpu_threadpool'; Source = 'src\transcribe.cpp' }
)
foreach ($p in $patches) {
    $text = Get-Content -Raw "$src\$($p.Source)"
    if ($text -notlike "*$($p.Symbol)*") {
        Run git @('-C', $src, 'apply', '--ignore-whitespace', "$root\android\patches\$($p.File)")
    }
}
$vs = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake'
$env:PATH = "$vs\CMake\bin;$vs\Ninja;$env:PATH"
if (-not (Test-Path "$out\build.ninja")) {
    $kleidiArgs = @()
    $cachedKleidi = "$cache\transcribe-android-kleidi\_deps\kleidiai-src"
    if (Test-Path "$cachedKleidi\CMakeLists.txt") {
        $kleidiArgs += "-DFETCHCONTENT_SOURCE_DIR_KLEIDIAI=$($cachedKleidi -replace '\\','/')"
    }
    # 带小数点的参数必须整个加引号，否则 PowerShell 从点号处截断，加速指令会悄悄关掉。
    # 开启 Arm KleidiAI + Armv9.2 SME2，直接加速 Cohere 2.0 全部 Q4_K / Q8_0 矩阵乘（天玑 9500 硬件支持，旧机自动运行时回落 NEON/i8mm）。
    Run cmake (@('-S', $src, '-B', $out, '-G', 'Ninja', '-DCMAKE_BUILD_TYPE=Release',
        "-DCMAKE_TOOLCHAIN_FILE=$ndk/build/cmake/android.toolchain.cmake", '-DANDROID_ABI=arm64-v8a', '-DANDROID_PLATFORM=android-33',
        '-DANDROID_STL=c++_static', '-DTRANSCRIBE_BUILD_SHARED=ON', '-DTRANSCRIBE_BUILD_TESTS=OFF', '-DGGML_NATIVE=OFF',
        '-DGGML_CPU_KLEIDIAI=ON',
        '-DGGML_CPU_ARM_ARCH=armv9.2-a+dotprod+i8mm+bf16+fp16+sve+sve2+sme+sme2') + $kleidiArgs)
}
Run cmake @('--build', $out, '--target', 'transcribe-cli')
New-Item -ItemType Directory -Force $libs | Out-Null
foreach ($n in $names) { Run "$llvm\llvm-strip.exe" @('-o', "$libs\$(Split-Path $n -Leaf)", "$out\$n") }

$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = "$llvm\aarch64-linux-android33-clang.cmd"
$env:CC_aarch64_linux_android = "$llvm\aarch64-linux-android33-clang.cmd"
$env:AR_aarch64_linux_android = "$llvm\llvm-ar.exe"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = "-L native=$libs"
$env:CARGO_TARGET_DIR = "$cache\cargo-target-mobile"
Push-Location "$root\android\core"
try { Run cargo @('build', '--release', '--target', 'aarch64-linux-android', '--lib') } finally { Pop-Location }
Run "$llvm\llvm-strip.exe" @('-o', "$libs\libvalley_android.so", "$cache\cargo-target-mobile\aarch64-linux-android\release\libvalley_android.so")

& "$PSScriptRoot\build-ime.ps1"

# 录音纪要那一页和电脑端共用，打成网页放进包里。
Push-Location "$root\app"
try { Run pnpm @('exec', 'vite', 'build', '--mode', 'phone', '--logLevel', 'warn') } finally { Pop-Location }

$env:VALLEY_ANDROID_BUILD = "$cache\valley-android"
Push-Location "$root\android"
# 不留常驻进程：它会攥着输出管道，让调用方一直等不到结束。
try { Run "$root\android\gradlew.bat" @("assemble$Config", '--no-daemon', '--console=plain', '-q') } finally { Pop-Location }
$apk = "$cache\valley-android\app\outputs\apk\$Config\app-$Config.apk"
Write-Host ('APK {0}  {1:N1} MB' -f $apk, ((Get-Item $apk).Length / 1MB))
if ($Install) {
    $target = if ($Serial) { @('-s', $Serial) } else { @() }
    # 无线调试下 adb install 边传边装容易断，先传完再装。
    Run adb ($target + @('push', $apk, '/data/local/tmp/valley.apk'))
    Run adb ($target + @('shell', 'pm install -r /data/local/tmp/valley.apk && rm /data/local/tmp/valley.apk'))
    # 重装会丢掉预编译的代码，键盘要边解释边跑，刚装完那阵会偶尔掉帧。
    Run adb ($target + @('shell', 'pm compile -m speed -f local.valley.voice'))
}
