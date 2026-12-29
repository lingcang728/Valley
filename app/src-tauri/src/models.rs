//! Local recognition engine and model. No URL, executable, directory or filename is accepted from a webview.
//! Existing runtime files are never overwritten. See scripts/models.json.
mod download;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Model {
    Asr,
}

#[derive(Deserialize)]
struct Catalog {
    asr: Artifact,
}

#[derive(Deserialize)]
struct Artifact {
    dir: String,
    bytes: u64,
    sha: String,
    url: String,
    modelscope: Option<String>,
}

impl Artifact {
    fn filename(&self) -> &str {
        self.url.rsplit('/').next().expect("fixed GGUF URL")
    }

    fn matches(&self, hasher: Sha256) -> bool {
        use std::fmt::Write;
        let mut hex = String::with_capacity(64);
        for byte in hasher.finalize() {
            write!(hex, "{byte:02x}").unwrap();
        }
        hex == self.sha
    }
}

static CATALOG: LazyLock<Catalog> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../../scripts/models.json")).expect("model manifest"));
static LOCAL: OnceLock<PathBuf> = OnceLock::new();

/// Tauri supplies the trusted application-specific local data directory, not runtime/ or TEMP.
pub(crate) fn init(local: PathBuf) {
    if local.is_absolute() {
        let _ = LOCAL.set(local);
    }
}

#[derive(Default)]
struct Slot {
    transfer: download::Transfer,
    checked: Mutex<Option<Checked>>,
}

struct Checked {
    path: PathBuf,
    modified: SystemTime,
    valid: bool,
}

fn plain(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes directory junctions (not all of them are reported as symlinks).
        metadata.file_attributes() & 0x400 == 0
    }
    #[cfg(not(windows))]
    {
        !metadata.is_symlink()
    }
}

/// Accept real directories including valid directory junctions, while rejecting files and dangling links.
fn usable_dir(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            if fs::metadata(path).is_ok_and(|m| m.is_dir()) {
                Ok(true)
            } else {
                Err("本地模型目录不可用，请检查权限或目录链接".into())
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("本地模型目录不可用，请检查权限或目录链接".into()),
    }
}

/// Only the two app-owned components may be created. Reject files and dangling links.
fn cache_path(local: &Path, artifact: &Artifact, create: bool) -> Result<PathBuf, String> {
    let dir = local.join("models");
    for path in [local, dir.as_path()] {
        if !usable_dir(path)? && create {
            fs::create_dir(path)
                .or_else(|e| if e.kind() == io::ErrorKind::AlreadyExists { Ok(()) } else { Err(e) })
                .map_err(|e| format!("无法创建模型目录：{e}"))?;
            if !usable_dir(path)? {
                return Err("本地模型目录不可用，请检查权限或目录链接".into());
            }
        }
    }
    Ok(dir.join(artifact.filename()))
}

fn looks_like_gguf(path: &Path, len: u64, expected: u64) -> bool {
    let min_bytes = if expected >= 1024 * 1024 { 1024 * 1024 } else { 4 };
    if len < min_bytes {
        return false;
    }
    let mut magic = [0u8; 4];
    File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"GGUF"
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Weight {
    Missing,
    Invalid,
    Different,
    Installed,
}

impl Slot {
    // The first check runs on a worker. Do not repeatedly read several GiB on each view,
    // progress tick or engine restart. A manual recheck bypasses the in-memory memo.
    fn inspect(&self, path: &Path, artifact: &Artifact, force: bool, allow_variant: bool) -> Result<Weight, String> {
        let metadata = match if allow_variant { fs::metadata(path) } else { fs::symlink_metadata(path) } {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Weight::Missing),
            Err(e) => return Err(format!("无法查看模型：{e}")),
        };
        if !metadata.is_file() || (!allow_variant && !plain(&metadata)) {
            return Ok(Weight::Invalid);
        }
        if metadata.len() != artifact.bytes {
            return Ok(if allow_variant && looks_like_gguf(path, metadata.len(), artifact.bytes) {
                Weight::Different
            } else {
                Weight::Invalid
            });
        }
        let modified = metadata.modified().map_err(|e| e.to_string())?;
        let mut memo = self.checked.lock().unwrap();
        let valid = if let Some(hit) = memo.as_ref().filter(|v| !force && v.path == path && v.modified == modified) {
            hit.valid
        } else {
            let file = File::open(path).map_err(|e| format!("无法打开模型：{e}"))?;
            let mut hasher = Sha256::new();
            let mut reader = file.take(artifact.bytes + 1);
            let mut buffer = vec![0; 256 * 1024];
            loop {
                let n = reader.read(&mut buffer).map_err(|e| format!("读取模型失败：{e}"))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buffer[..n]);
            }
            let valid = reader.limit() == 1 && artifact.matches(hasher);
            *memo = Some(Checked { path: path.to_owned(), modified, valid });
            valid
        };
        Ok(if valid { Weight::Installed } else { Weight::Different })
    }
}

impl Model {
    fn artifact(self) -> &'static Artifact {
        match self {
            Self::Asr => &CATALOG.asr,
        }
    }

    fn slot(self) -> &'static Slot {
        static ASR: LazyLock<Slot> = LazyLock::new(Slot::default);

        match self {
            Self::Asr => &ASR,
        }
    }

    fn portable(self) -> PathBuf {
        let asset = self.artifact();
        crate::config::assets_root().join(&asset.dir).join(asset.filename())
    }

    fn managed(self, create: bool) -> Result<PathBuf, String> {
        let local = LOCAL.get().ok_or("无法定位山谷的本地数据目录")?;
        cache_path(local, self.artifact(), create)
    }

    /// An explicit, verified download wins on next model load. Never reject a user's
    /// original runtime/ variant solely because its quantizer/hash differs from our pin.
    pub(crate) fn path(self) -> PathBuf {
        if let Ok(path) = self.managed(false) {
            if matches!(self.slot().inspect(&path, self.artifact(), false, false), Ok(Weight::Installed)) {
                return path;
            }
        }
        self.portable()
    }

    fn missing_engine(self, assets: &Path) -> Vec<&'static str> {
        const CUDA: [&str; 3] = ["cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll"];
        let (dir, files) = match self {
            Self::Asr => (
                "transcribe.cpp/transcribe-native-windows-x86_64-cuda",
                ["transcribe.dll", "ggml.dll", "ggml-cuda.dll", "ggml-base.dll", "ggml-cpu.dll", "ggml-vulkan.dll", "msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"],
            ),
        };
        let dir = assets.join(dir);
        files.into_iter().chain(CUDA).filter(|f| !dir.join(f).is_file()).collect()
    }

    fn status(self, force: bool) -> Result<Status, String> {
        let missing_engine = self.missing_engine(&crate::config::assets_root());
        let portable = self.portable();
        match self.managed(false) {
            Ok(target) => self.slot().status_at(self.artifact(), target, portable, missing_engine, force),
            Err(err) => {
                let job = self.slot().transfer.snapshot();
                match self.slot().inspect(&portable, self.artifact(), force, true) {
                    Ok(weight @ (Weight::Installed | Weight::Different)) => Ok(Status {
                        backend: crate::engine::backend(),
                        weight,
                        path: portable,
                        target: PathBuf::new(),
                        managed: false,
                        blocked: false,
                        missing_engine,
                        job,
                    }),
                    _ => Err(err),
                }
            }
        }
    }
}

impl Slot {
    fn status_at(
        &self,
        artifact: &Artifact,
        target: PathBuf,
        portable: PathBuf,
        missing_engine: Vec<&'static str>,
        force: bool,
    ) -> Result<Status, String> {
        // Capture progress first: an install racing this check will get one final refresh.
        let job = self.transfer.snapshot();
        let cached = self.inspect(&target, artifact, force, false)?;
        let managed = cached == Weight::Installed;
        let path = if managed { target.clone() } else { portable };
        let weight = if managed { cached } else { self.inspect(&path, artifact, force, true)? };
        Ok(Status {
            backend: crate::engine::backend(),
            weight,
            path,
            managed,
            target,
            blocked: matches!(cached, Weight::Different | Weight::Invalid),
            missing_engine,
            job,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    backend: String,
    weight: Weight,
    path: PathBuf,
    target: PathBuf,
    managed: bool,
    blocked: bool,
    missing_engine: Vec<&'static str>,
    job: download::Job,
}

#[tauri::command]
pub(crate) async fn model_status(id: Model, force: bool) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || id.status(force))
        .await
        .map_err(|_| "读取本地模型状态失败".to_owned())?
}

#[tauri::command]
pub(crate) fn download_model(
    window: tauri::WebviewWindow,
    id: Model,
    source: download::Source,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在设置窗口下载模型".into());
    }
    let url = source.url(id.artifact())?;
    let transfer = &id.slot().transfer;
    transfer.begin(source)?;
    tauri::async_runtime::spawn_blocking(move || {
        let result = (|| {
            let status = id.status(false)?;
            if status.weight == Weight::Installed {
                return Ok(());
            }
            if status.blocked {
                return Err("请先移走本地模型目录中未通过校验的同名文件".into());
            }
            let target = id.managed(true)?;
            let body = transfer.connect(source, url, id.artifact().bytes)?;
            transfer.install(body.into_reader(), &target, id.artifact())
        })();
        transfer.finish(result);
    });
    Ok(())
}

#[tauri::command]
pub(crate) fn cancel_model_download(window: tauri::WebviewWindow, id: Model) -> Result<(), String> {
    if window.label() != "main" {
        return Err("请在设置窗口取消下载".into());
    }
    id.slot().transfer.cancel();
    Ok(())
}

#[cfg(test)]
mod tests;

// The script is part of this build. No script path, URL or command comes from the WebView.
#[tauri::command]
pub(crate) async fn install_engine(window: tauri::WebviewWindow) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    if window.label() != "main" { return Err("请在山谷主窗口安装".into()); }
    tauri::async_runtime::spawn_blocking(|| {
        static LOCK: Mutex<()> = Mutex::new(());
        let _locked = LOCK.try_lock().map_err(|_| "正在安装识别引擎")?;
        let root = crate::config::assets_root();
        if Model::Asr.missing_engine(&root).is_empty() { return Ok(()); }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().ok_or("无法定位程序目录")?;
        if dir.join("runtime") != root {
            return Err("已自定义运行库目录，请按安装说明手动放置引擎".to_owned());
        }
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let crt = temp.path().join("vc143");
        fs::create_dir(&crt).map_err(|e| e.to_string())?;
        macro_rules! bundle_crt {
            ($dll:literal) => {
                fs::write(crt.join($dll), include_bytes!(concat!("../../../scripts/vc143/", $dll)))
                    .map_err(|e| e.to_string())?;
            };
        }
        bundle_crt!("msvcp140.dll");
        bundle_crt!("vcruntime140.dll");
        bundle_crt!("vcruntime140_1.dll");
        let script = temp.path().join("Valley-Engines.ps1");
        fs::write(&script, include_bytes!("../../../scripts/Valley-Engines.ps1")).map_err(|e| e.to_string())?;
        let powershell = PathBuf::from(std::env::var_os("SystemRoot").ok_or("无法定位 Windows")?)
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let status = std::process::Command::new(powershell)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script).arg("-Download").arg("-InstallDir").arg(dir)
            .creation_flags(0x08000000)
            .status().map_err(|_| "无法启动 Windows PowerShell")?;
        if !status.success() || !Model::Asr.missing_engine(&root).is_empty() {
            return Err("引擎安装失败，请检查网络、磁盘与目录权限，或按 README 手动安装".into());
        }
        Ok(())
    }).await.map_err(|_| "引擎安装任务异常")?
}
