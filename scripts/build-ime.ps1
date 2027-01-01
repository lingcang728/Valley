# 山谷键盘的九键引擎：libvalley_ime.so + 词库。由 build-android.ps1 调用，不用连手机。
#   词条来自白霜拼音（GPL-3.0）、万象拼音（CC BY 4.0）和雾凇拼音（GPL-3.0），构建时按固定版本拉取，不进仓库。
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$cache = 'G:\build_cache\rime'
$iceTag = '2026.06.30'
$ndk = $env:ANDROID_NDK_HOME
if (!$ndk) { $ndk = 'G:\build_cache\android-sdk\ndk\28.2.13676358' }
$llvm = "$ndk\toolchains\llvm\prebuilt\windows-x86_64\bin"
$target = 'G:\build_cache\cargo-target-mobile'
$libs = "$root\android\app\src\main\jniLibs\arm64-v8a"
$assets = "$root\android\app\src\main\assets\pinyin"

function Run([string]$exe, [string[]]$argv) {
    & $exe @argv
    if ($LASTEXITCODE -ne 0) { throw "$exe failed ($LASTEXITCODE)" }
}

New-Item -ItemType Directory -Force $cache, $libs, $assets | Out-Null
if (!(Test-Path "$cache\rime-ice\cn_dicts\base.dict.yaml")) {
    Run git @('clone', '--depth', '1', '--branch', $iceTag, 'https://github.com/iDvel/rime-ice', "$cache\rime-ice")
}
# 这两个仓库很大，只取词库那个目录。
foreach ($r in @(@('rime-frost', '1.0.6', 'gaboolic/rime-frost', 'cn_dicts'), @('rime-wanxiang', 'v18.4.3', 'amzxyz/rime-wanxiang', 'dicts'))) {
    $to = "$cache\$($r[0])"
    if (Test-Path "$to\$($r[3])") { continue }
    Run git @('clone', '--depth', '1', '--branch', $r[1], '--filter=blob:none', '--sparse', "https://github.com/$($r[2])", $to)
    Run git @('-C', $to, 'sparse-checkout', 'set', $r[3])
}
$env:CARGO_TARGET_DIR = $target
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = "$llvm\aarch64-linux-android33-clang.cmd"
Push-Location "$root\android\ime"
try {
    Run cargo @('build', '--release', '--bin', 'pack')
    Run cargo @('build', '--release', '--target', 'aarch64-linux-android', '--lib')
    Run "$target\release\pack.exe" @("$cache\rime-ice", "$cache\rime-frost", "$cache\rime-wanxiang", 'english.dict.yaml', "$assets\lexicon.bin", "$assets\english.tsv")
} finally { Pop-Location }
Run "$llvm\llvm-strip.exe" @('-o', "$libs\libvalley_ime.so", "$target\aarch64-linux-android\release\libvalley_ime.so")
Copy-Item -Force "$cache\rime-ice\LICENSE" "$assets\LICENSE-rime-ice"
Copy-Item -Force "$cache\rime-frost\LICENSE" "$assets\LICENSE-rime-frost"
Copy-Item -Force "$cache\rime-wanxiang\LICENSE" "$assets\LICENSE-rime-wanxiang"
# 词 → 表情的对照表，打字时联想用。
Copy-Item -Force "$cache\rime-ice\opencc\emoji.txt" "$assets\emoji.txt"
# 应用按这个版本号决定要不要重新解包词库。
[IO.File]::WriteAllText("$assets\version", (Get-FileHash "$assets\lexicon.bin").Hash.Substring(0, 16))
