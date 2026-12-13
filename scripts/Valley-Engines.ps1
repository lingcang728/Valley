#requires -version 5.1
# Valley Windows x64. Standalone; no Node, Python, admin rights or policy change.
# Default / -List: show the pinned sources. No requests unless -Download is used.
# -Check: presence check only, not a signature or integrity check of existing DLLs.
# -ArchiveDir 'E:\Packages': local installation from the original named archives.
# Add -Polish for llama.cpp; -InstallDir should point to the folder with valley.exe.
[CmdletBinding(DefaultParameterSetName='List')]
param(
    [Parameter(ParameterSetName='List')][switch]$List,
    [Parameter(Mandatory, ParameterSetName='Download')][switch]$Download,
    [Parameter(Mandatory, ParameterSetName='Check')][switch]$Check,
    [Parameter(Mandatory, ParameterSetName='Local')][string]$ArchiveDir,
    [string]$InstallDir = (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Valley'),
    [switch]$Polish
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# Keep in sync with scripts/runtime.mjs. No model files or third-party binaries here.
$asr = 'transcribe.cpp\transcribe-native-windows-x86_64-cuda'
$llama = 'llama.cpp\bin'
$packages = @(
    @{
        Engine = $asr
        Url = 'https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-windows-x86_64-cuda.tar.gz'
        Sha = '6478edc9fba3c0be3b7c8b53a657624175b61a10acbc3680ec4507f70f855246'
        Required = @('transcribe.dll', 'ggml.dll', 'ggml-base.dll', 'ggml-cpu.dll', 'ggml-cuda.dll', 'ggml-vulkan.dll')
    },
    @{
        Engine = $asr
        Url = 'https://files.pythonhosted.org/packages/30/a5/a515b7600ad361ea14bfa13fb4d6687abf500adc270f19e89849c0590492/nvidia_cuda_runtime_cu12-12.8.90-py3-none-win_amd64.whl'
        Sha = 'c0c6027f01505bfed6c3b21ec546f69c687689aad5f1a377554bc6ca4aa993a8'
        Required = @('cudart64_12.dll')
    },
    @{
        Engine = $asr
        Url = 'https://files.pythonhosted.org/packages/70/61/7d7b3c70186fb651d0fbd35b01dbfc8e755f69fd58f817f3d0f642df20c3/nvidia_cublas_cu12-12.8.4.1-py3-none-win_amd64.whl'
        Sha = '47e9b82132fa8d2b4944e708049229601448aaad7e6f296f630f2d1a32de35af'
        Required = @('cublas64_12.dll', 'cublasLt64_12.dll')
    }
)
if ($Polish) {
    $packages += @(
        @{
            Engine = $llama
            Url = 'https://github.com/ggml-org/llama.cpp/releases/download/b13171/llama-b13171-bin-win-cuda-12.4-x64.zip'
            Sha = 'eeb76673d161f9711eccc069628d922ed2e21447f9204908a8b51c48bf07207b'
            Required = @(
                'llama-server.exe', 'llama-server-impl.dll', 'llama.dll', 'llama-common.dll',
                'ggml.dll', 'ggml-cuda.dll', 'ggml-base.dll', 'ggml-cpu-x64.dll', 'libomp.dll', 'mtmd.dll'
            )
        },
        @{
            Engine = $llama
            Url = 'https://github.com/ggml-org/llama.cpp/releases/download/b13171/cudart-llama-bin-win-cuda-12.4-x64.zip'
            Sha = '8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6'
            Required = @('cudart64_12.dll', 'cublas64_12.dll', 'cublasLt64_12.dll')
        }
    )
}
if ($PSCmdlet.ParameterSetName -eq 'List') {
    foreach ($p in $packages) { Write-Output ($p.Sha + ' ' + $p.Url) }
    return
}
if (![Environment]::Is64BitProcess) { throw 'Run in 64-bit Windows PowerShell.' }

# Restrict writes to the selected local install, reject links and junctions.
function Assert-PlainPath([string]$Path) {
    $cursor = $Path
    while ($cursor) {
        $attr = $null
        try { $attr = [IO.File]::GetAttributes($cursor) }
        catch [IO.FileNotFoundException] { }
        catch [IO.DirectoryNotFoundException] { }
        if ($null -ne $attr -and ($attr -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Refusing a link or junction: $cursor"
        }
        $cursor = [IO.Path]::GetDirectoryName($cursor)
    }
}

function Get-LocalFolder([string]$Path) {
    if ($Path -notmatch '^[A-Za-z]:[\\/][^:]+$') { throw "Specify an absolute local folder: $Path" }
    $full = [IO.Path]::GetFullPath($Path).TrimEnd('\')
    if ($full.Length -le 2 -or ![IO.Directory]::Exists($full)) { throw "Missing or invalid folder: $Path" }
    if ([IO.DriveInfo]::new($full.Substring(0, 1)).DriveType -eq 'Network') { throw "Not a local drive: $Path" }
    Assert-PlainPath $full
    return $full
}

function Get-PlainFiles([string]$Dir) {
    foreach ($item in (Get-ChildItem -LiteralPath $Dir -Force)) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected link: $item" }
        if ($item.PSIsContainer) { Get-PlainFiles $item.FullName }
        else { $item }
    }
}

function Add-Package($Package, [string]$Temp, [string]$OutputDir, [int]$Index) {
    $name = [IO.Path]::GetFileName($Package.Url)
    $archive = Join-Path $Temp $name
    if ($Download) {
        Write-Host "Downloading $name"
        & "$([Environment]::SystemDirectory)\curl.exe" -q --fail --location --proto '=https' --proto-redir '=https' --retry 3 --connect-timeout 30 --max-time 3600 --output $archive $Package.Url
        if ($LASTEXITCODE -ne 0) { throw "Download failed: $name" }
    } else {
        $source = Join-Path $ArchiveDir $name
        Assert-PlainPath $source
        [IO.File]::Copy($source, $archive, $false)
    }
    if ((Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash -ne $Package.Sha) {
        throw "SHA-256 mismatch: $name"
    }
    Write-Host "Verified $name"
    $unpack = Join-Path $Temp "in$Index"
    [void][IO.Directory]::CreateDirectory($unpack)
    & "$([Environment]::SystemDirectory)\tar.exe" -xf $archive -C $unpack
    if ($LASTEXITCODE -ne 0) { throw "Cannot unpack: $name" }
    $files = @(Get-PlainFiles $unpack)
    foreach ($expected in $Package.Required) {
        if (!$files -or $expected -notin $files.Name) { throw "Missing $expected in $name" }
    }
    foreach ($file in $files) {
        # Preserve backend DLLs but not unrelated command-line tools.
        if ($file.Extension -eq '.dll' -or $file.Name -eq 'llama-server.exe') {
            $dest = Join-Path $OutputDir $file.Name
        } elseif ($file.Name -match '^(license|copying|notice)') {
            $relative = $file.FullName.Substring($unpack.Length + 1)
            $dest = Join-Path $OutputDir "licenses\$Index\$relative"
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
        } else { continue }
        # Two verified archives may include the same runtime DLL. Only exact
        # duplicates are safe to share; never let archive order pick a version.
        if ([IO.File]::Exists($dest)) {
            $oldHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $dest).Hash
            $newHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file.FullName).Hash
            if ($oldHash -ne $newHash) { throw "Different binaries named $($file.Name) in the same engine" }
            continue
        }
        [IO.File]::Copy($file.FullName, $dest, $false)
    }
}

$InstallDir = Get-LocalFolder $InstallDir
$exe = Join-Path $InstallDir 'valley.exe'
Assert-PlainPath $exe
if (![IO.File]::Exists($exe)) { throw "Install Valley first or set -InstallDir. Missing $exe" }
if ($ArchiveDir) { $ArchiveDir = Get-LocalFolder $ArchiveDir }
if ($env:VALLEY_ASSETS) { Write-Warning 'VALLEY_ASSETS overrides the installed runtime. Check this setting before opening Valley.' }
$root = Join-Path $InstallDir 'runtime'
foreach ($group in ($packages | Group-Object -Property { $_.Engine })) {
    $dest = Join-Path $root $group.Name
    Assert-PlainPath $dest
    if ($Check -or [IO.Directory]::Exists($dest)) {
        foreach ($p in $group.Group) {
            foreach ($name in $p.Required) {
                $file = Join-Path $dest $name
                Assert-PlainPath $file
                if (![IO.File]::Exists($file)) { throw "Missing $file. Existing engine folders are not overwritten." }
            }
        }
        Write-Host "Required files present (not re-hashed): $dest"
        continue
    }
    if (!$Download -and !$ArchiveDir) { throw 'Specify -Download or -ArchiveDir.' }
    # Stage a complete engine, then publish by renaming on the same volume.
    $temp = Join-Path $InstallDir ('.valley-' + [guid]::NewGuid().ToString('N'))
    $stage = Join-Path $temp 'out'
    [void](New-Item -ItemType Directory -Path $temp -ErrorAction Stop)
    try {
        [void][IO.Directory]::CreateDirectory($stage)
        $i = 0
        foreach ($p in $group.Group) {
            $i++
            Add-Package $p $temp $stage $i
        }
        Assert-PlainPath $dest
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
        [IO.Directory]::Move($stage, $dest)
        Write-Host "Installed $dest"
    } finally {
        Assert-PlainPath $temp
        if ((Resolve-Path -LiteralPath $temp).ProviderPath -eq $temp -and [IO.Path]::GetDirectoryName($temp) -eq $InstallDir) {
            Remove-Item -LiteralPath $temp -Recurse -Force
        }
    }
}
