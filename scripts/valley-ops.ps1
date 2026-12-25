<#
.SYNOPSIS
    山谷 Valley 运维与发版门禁脚本（PowerShell 5.1 兼容，严格串行，绝不并行重活）。
.USAGE
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\valley-ops.ps1 ship
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\valley-ops.ps1 audit-dict
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\valley-ops.ps1 brief [-Limit 30]
    powershell -NoProfile -ExecutionPolicy Bypass -File scripts\valley-ops.ps1 golden
#>
param(
    [Parameter(Position = 0)]
    [ValidateSet("ship", "audit-dict", "brief", "golden")]
    [string]$Action = "brief",
    [int]$Limit = 30
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$AppDir = Join-Path $RepoRoot "app"
$TauriDir = Join-Path $AppDir "src-tauri"
$CargoExe = "G:\build_cache\cargo-target\release\valley.exe"
$ReleaseDir = Join-Path $AppDir "release"
$ReleaseExe = Join-Path $ReleaseDir "valley.exe"
$DesktopLnk = Join-Path $env:USERPROFILE "Desktop\山谷 Valley.lnk"
$PythonExe = "G:\python\python.exe"

function Assert-NoHeavyJob {
    $busy = Get-Process -Name "cargo","rustc","transcribe-cli" -ErrorAction SilentlyContinue
    if ($busy) {
        $names = ($busy | ForEach-Object { "$($_.ProcessName)($($_.Id))" }) -join ", "
        throw "检测到重活进程仍在运行，禁止并行：$names"
    }
}

function Invoke-Step {
    param([string]$Title, [scriptblock]$Body)
    Write-Host "`n==> $Title" -ForegroundColor Cyan
    $global:LASTEXITCODE = 0
    & $Body
    if ($LASTEXITCODE -ne 0) {
        throw "步骤失败（退出码 $LASTEXITCODE）：$Title"
    }
}

function Stop-ValleyProcesses {
    $procs = Get-Process -Name "valley" -ErrorAction SilentlyContinue
    if (-not $procs) {
        Write-Host "未检测到运行中的 valley 进程。"
        return
    }
    Write-Host "正在停止 $($procs.Count) 个 valley 进程..."
    foreach ($p in $procs) {
        try { $null = $p.CloseMainWindow() } catch {}
    }
    Start-Sleep -Milliseconds 900
    $left = Get-Process -Name "valley" -ErrorAction SilentlyContinue
    if ($left) {
        $left | Stop-Process -Force -ErrorAction SilentlyContinue
    }
    for ($i = 0; $i -lt 20; $i++) {
        if (-not (Get-Process -Name "valley" -ErrorAction SilentlyContinue)) { break }
        Start-Sleep -Milliseconds 250
    }
    if (Get-Process -Name "valley" -ErrorAction SilentlyContinue) {
        throw "无法完全退出旧的 valley 进程，请手动关闭后重试。"
    }
    Start-Sleep -Milliseconds 400
}

function Get-Sha256Hex {
    param([string]$FilePath)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $fs = [System.IO.File]::OpenRead($FilePath)
    try {
        return ([System.BitConverter]::ToString($sha.ComputeHash($fs)) -replace "-", "")
    } finally {
        $fs.Dispose()
        $sha.Dispose()
    }
}

function Get-LnkTarget {
    param([string]$LnkPath)
    if (-not (Test-Path $LnkPath)) { return $null }
    $ws = New-Object -ComObject WScript.Shell
    return $ws.CreateShortcut($LnkPath).TargetPath
}

function Invoke-Ship {
    Assert-NoHeavyJob

    Invoke-Step "1/6 Alight 组件库就绪与旧库清理校验" {
        if (Test-Path (Join-Path $AppDir "src\components\liquid-glass")) {
            throw "检测到已废弃的 liquid-glass 目录残留，请先清理。"
        }
        $pkg = Get-Content (Join-Path $AppDir "package.json") -Raw
        if ($pkg -notmatch '"@alightjs/react"' -or $pkg -notmatch '"@alightjs/core"') {
            throw "package.json 缺少 @alightjs/core 或 @alightjs/react 依赖。"
        }
    }

    Invoke-Step "2/6 前端分拣与回归检查 (pnpm check)" {
        Push-Location $AppDir
        try { pnpm check } finally { Pop-Location }
    }

    Invoke-Step "3/6 前端类型检查与打包 (pnpm build)" {
        Push-Location $AppDir
        try { pnpm build } finally { Pop-Location }
    }

    Invoke-Step "4/6 Rust 核心、文字管线与共享存储单测 (cargo test)" {
        Push-Location $TauriDir
        try { cargo test --release --lib -p valley -p valley-text -p valley-store } finally { Pop-Location }
    }

    Invoke-Step "5/6 停止旧进程并构建正式版 (tauri build --no-bundle)" {
        Stop-ValleyProcesses
        Push-Location $AppDir
        try { pnpm exec tauri build --no-bundle } finally { Pop-Location }
    }

    Invoke-Step "6/6 拷贝产物、三处 SHA-256 核对并重启真机进程" {
        if (-not (Test-Path $CargoExe)) {
            throw "找不到编译产物：$CargoExe"
        }
        if (-not (Test-Path $ReleaseDir)) {
            New-Item -ItemType Directory -Force -Path $ReleaseDir | Out-Null
        }
        Stop-ValleyProcesses
        Copy-Item -Path $CargoExe -Destination $ReleaseExe -Force

        $hCargo = Get-Sha256Hex $CargoExe
        $hRel = Get-Sha256Hex $ReleaseExe
        $lnkTarget = Get-LnkTarget $DesktopLnk
        if (-not $lnkTarget -or -not (Test-Path $lnkTarget)) {
            throw "桌面快捷方式无效或目标不存在：$DesktopLnk -> $lnkTarget"
        }
        $hLnk = Get-Sha256Hex $lnkTarget

        Write-Host "  cargo-target : $hCargo"
        Write-Host "  app\release  : $hRel"
        Write-Host "  desktop .lnk : $hLnk ($lnkTarget)"

        if ($hCargo -ne $hRel -or $hRel -ne $hLnk) {
            throw "三处 SHA-256 不一致，中止发版！"
        }

        Start-Process explorer.exe -ArgumentList "`"$DesktopLnk`""
        Start-Sleep -Seconds 3
        $live = Get-Process -Name "valley" -ErrorAction SilentlyContinue
        if (-not $live) {
            throw "启动 $ReleaseExe 后未检测到存活进程！"
        }
        $relInfo = Get-Item $ReleaseExe
        foreach ($p in $live) {
            Write-Host "  LIVE PID=$($p.Id) Path=$($p.Path) FileMTime=$($relInfo.LastWriteTime)"
            if ($p.Path -and ($p.Path.ToLower() -ne $ReleaseExe.ToLower())) {
                throw "存活进程路径不匹配：$($p.Path) != $ReleaseExe"
            }
        }
        Write-Host "SHIP OK: 三处 SHA-256 一致且正式版进程已启动。" -ForegroundColor Green
    }
}

function Invoke-AuditDict {
    $pyCode = @'
import json, os, re, sys
from pathlib import Path

data_dir = Path(os.environ["APPDATA"]) / "local.valley.voice"
words_path = data_dir / "words.json"
learned_path = data_dir / "learned.json"
vocab_path = data_dir / "vocab.json"

common_en = {
    "about","after","again","allow","also","always","another","around","back","base","best","better",
    "build","button","cache","call","change","chat","check","clean","clear","click","client","close",
    "cloud","code","color","come","commit","common","config","content","continue","copy","core","could",
    "count","create","custom","data","debug","default","delete","design","detail","different","direct",
    "done","down","download","drive","each","early","easy","edit","empty","enough","error","even",
    "every","example","export","fake","fast","feature","feel","filter","final","find","fine","first",
    "folder","follow","format","forward","free","from","full","function","give","good","great","group",
    "hard","have","head","help","here","high","history","hook","image","import","important","improve",
    "include","index","info","input","install","instead","into","issue","just","keep","kill","kind",
    "know","large","last","late","later","lead","learn","leave","level","light","like","limit","line",
    "link","live","local","long","look","lose","love","main","make","manage","manual","many","match",
    "maybe","mean","memory","merge","message","method","might","minute","mode","model","month","more",
    "most","move","much","music","must","name","native","need","network","never","next","nice","none",
    "normal","note","nothing","notice","number","object","offer","often","okay","only","open","option",
    "order","other","output","over","package","page","paper","parse","part","path","people","photo",
    "ping","place","plan","please","plus","point","possible","pretty","print","private","problem",
    "process","progress","project","prompt","provide","public","pull","push","quality","query","question",
    "quick","quite","range","rather","reach","read","real","really","recent","record","refresh","release",
    "reload","remain","remember","remote","remove","report","request","reset","response","result","review",
    "right","risk","route","rule","said","same","save","score","screen","script","search","second",
    "section","send","serve","server","session","setting","short","should","show","side","simple",
    "since","single","site","size","slow","small","solve","some","sorry","source","speak","specific",
    "spend","stand","star","start","state","status","stay","step","still","stop","store","string",
    "study","style","ultra","video","voice","watch","water","where","which","while","white","window",
    "without","word","work","world","write","wrong","year","your","benchmark","intelligent","fid","pth","vox",
    "linux","typescript","python","rust","docker","windows","android","whisper","zephyr","tablets"
}

common_zh = {
    "精神", "深度认证", "深度认识", "自然这里", "忽然退回", "内存", "国区", "包括", "改写", "汇总", "云端", "独占", "误杀", "你的",
    "第一", "第二", "现在", "可以", "没有", "沿着", "无视"
}

issues = []
alias_map = {}

def check_entry(src_name, canonical, aliases):
    for a in aliases:
        al = a.strip()
        low = al.lower()
        if not al:
            continue
        if len(al) <= 1:
            issues.append(f"[{src_name}] 单字别名: {al!r} -> {canonical!r}")
        if re.fullmatch(r"[0-9.:/-]+", al):
            issues.append(f"[{src_name}] 纯数字/时间别名: {al!r} -> {canonical!r}")
        if low in common_en:
            issues.append(f"[{src_name}] 常见英文普通词误杀风险: {al!r} -> {canonical!r}")
        if al in common_zh:
            issues.append(f"[{src_name}] 常见中文合法词硬替换风险: {al!r} -> {canonical!r}")
        if re.match(r"^第[零一二三四五六七八九十百千万两0-9]+", al):
            issues.append(f"[{src_name}] 中文序数词硬替换风险: {al!r} -> {canonical!r}")
        if re.fullmatch(r"[\u4e00-\u9fff]+", al) and len(al) >= 5:
            issues.append(f"[{src_name}] 过长纯中文句段别名: {al!r} -> {canonical!r}")
        prev = alias_map.get(low)
        if prev and prev[1].lower() != canonical.lower():
            issues.append(f"[{src_name}] 别名冲突: {al!r} 同时指向 {prev[1]!r}({prev[0]}) 与 {canonical!r}")
        else:
            alias_map[low] = (src_name, canonical)

if words_path.exists():
    wf = json.loads(words_path.read_text(encoding="utf-8"))
    active_words = [w for w in wf.get("words", []) if not w.get("deleted") and w.get("state", "active") == "active"]
    sug_count = sum(1 for s in wf.get("suggestions", []) if not s.get("deleted"))
    ctx_count = sum(1 for c in wf.get("contexts", []) if not c.get("deleted"))
    for item in active_words:
        check_entry("words.json", item.get("canonical", ""), item.get("aliases", []))
    for s in wf.get("suggestions", []):
        if s.get("deleted"):
            continue
        w = (s.get("wrong") or "").strip()
        r = (s.get("right") or "").strip()
        if not w or not r:
            continue
        w_han = bool(re.fullmatch(r"[\u4e00-\u9fff]+", w))
        r_han = bool(re.fullmatch(r"[\u4e00-\u9fff]+", r))
        r_plain_en = bool(re.fullmatch(r"[a-z]+", r))
        if w_han and r_han and abs(len(w) - len(r)) >= 2:
            issues.append(f"SUGGESTION ISSUE: [{s.get('id')}] 纯中文长度差>=2 句段改写噪音: {w!r} -> {r!r}")
        elif w_han and len(w) >= 4 and r_plain_en:
            issues.append(f"SUGGESTION ISSUE: [{s.get('id')}] 长中文意译为普通英文词: {w!r} -> {r!r}")
    print(f"DICT AUDIT: words_active={len(active_words)}, contexts={ctx_count}, suggestions={sug_count}, issues={len(issues)}")
else:
    active_learned = 0
    sug_count = 0
    if learned_path.exists():
        d = json.loads(learned_path.read_text(encoding="utf-8"))
        sug_count = len(d.get("suggestions", []))
        for item in d.get("learned", []):
            if item.get("deleted"):
                continue
            active_learned += 1
            check_entry("learned.json", item.get("canonical", ""), item.get("aliases", []))

    vocab_entries = 0
    if vocab_path.exists():
        v = json.loads(vocab_path.read_text(encoding="utf-8"))
        for item in v.get("entries", []):
            vocab_entries += 1
            check_entry("vocab.json", item.get("canonical", ""), item.get("aliases", []))

    print(f"DICT AUDIT: learned_active={active_learned}, suggestions={sug_count}, vocab_entries={vocab_entries}, issues={len(issues)}")
for it in issues:
    print("  WARN:", it)
'@
    $tmp = [System.IO.Path]::GetTempFileName() + ".py"
    [System.IO.File]::WriteAllText($tmp, $pyCode, (New-Object System.Text.UTF8Encoding($false)))
    try { & $PythonExe -I $tmp } finally { Remove-Item $tmp -ErrorAction SilentlyContinue }
}

function Invoke-Brief {
    $pyCode = @"
import json, os, sqlite3, time
from pathlib import Path

data_dir = Path(os.environ["APPDATA"]) / "local.valley.voice"
local_dir = Path(os.environ["LOCALAPPDATA"]) / "local.valley.voice"
db_path = data_dir / "history.sqlite3"
lat_path = local_dir / "logs" / "latency.jsonl"
limit = $Limit

if db_path.exists():
    con = sqlite3.connect(db_path)
    t0 = time.perf_counter()
    total_pairs = con.execute("SELECT count(*) FROM pairs").fetchone()[0]
    dt_ms = (time.perf_counter() - t0) * 1000
    rows = con.execute('''
        SELECT a.id, a.body, b.body, a.meta_json
        FROM pairs p JOIN entries a ON a.id=p.v JOIN entries b ON b.id=p.t
        ORDER BY a.started DESC LIMIT ?
    ''', (limit,)).fetchall()
    con.close()
    exact = sum(1 for _, vb, tb, _ in rows if vb.strip() == tb.strip())
    guard_fb = 0
    api_fb = 0
    for _, _, _, m in rows:
        if not m:
            continue
        meta = json.loads(m)
        gr = meta.get("guard_reasons") or []
        chunks = meta.get("polish_chunks") or []
        any_chunk_fb = any(c.get("used_fallback") for c in chunks)
        if gr:
            guard_fb += 1
        elif any_chunk_fb:
            api_fb += 1
    print(f"SQLITE PAIRS: total={total_pairs} ({dt_ms:.1f}ms) | recent {len(rows)}: exact={exact}, diff={len(rows)-exact}, guard_fb={guard_fb}, api_fb={api_fb}")
else:
    print("SQLITE PAIRS: history.sqlite3 not found")

if lat_path.exists():
    lines = [json.loads(l) for l in lat_path.read_text(encoding="utf-8", errors="ignore").splitlines() if l.strip()]
    tail = lines[-100:]
    cards = sum(1 for r in tail if str(r.get("how", "")).startswith("card:"))
    sw = sum(1 for r in tail if r.get("how") in ("card:switched", "clipboard:switched"))
    cb_err = sum(1 for r in tail if r.get("how") == "card:clipboard-err")
    pct = (cards / len(tail) * 100) if tail else 0.0
    print(f"LATENCY (last {len(tail)}): card_total={cards} ({pct:.1f}%), switched={sw}, card:clipboard-err={cb_err}")
else:
    print("LATENCY: latency.jsonl not found")
"@
    $tmp = [System.IO.Path]::GetTempFileName() + ".py"
    [System.IO.File]::WriteAllText($tmp, $pyCode, (New-Object System.Text.UTF8Encoding($false)))
    try { & $PythonExe -I $tmp } finally { Remove-Item $tmp -ErrorAction SilentlyContinue }
}

function Invoke-Golden {
    Assert-NoHeavyJob
    Invoke-Step "黄金回放验收 (eval/golden.py check)" {
        & $PythonExe -I (Join-Path $RepoRoot "eval\golden.py") check
    }
}

switch ($Action) {
    "ship"       { Invoke-Ship }
    "audit-dict" { Invoke-AuditDict }
    "brief"      { Invoke-Brief }
    "golden"     { Invoke-Golden }
}
