//! Download one catalog entry on a blocking worker, check the exact size and SHA-256,
//! then atomically make a complete GGUF visible. No buffer proportional to file size.
use super::Artifact;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;
use tauri::Url;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    HuggingFace,
    ModelScope,
}

impl Source {
    pub(super) fn url(self, artifact: &Artifact) -> Result<&str, String> {
        match self {
            Self::HuggingFace => Ok(&artifact.url),
            Self::ModelScope => artifact.modelscope.as_deref().ok_or_else(|| "魔搭没有已核实的同版文件".into()),
        }
    }

    // Only allow a selected service and its own storage redirects. Do not print a
    // signed CDN URL in a UI error or forward any model-provider API credentials.
    pub(super) fn accepts(self, url: &Url) -> bool {
        if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        let host = url.host_str().unwrap_or_default();
        match self {
            Self::HuggingFace => {
                host == "huggingface.co"
                    || host.ends_with(".cdn.hf.co")
                    || host == "cdn-lfs.hf.co"
                    || host == "cas-bridge.xethub.hf.co"
            }
            Self::ModelScope => host == "modelscope.cn" || host.ends_with(".modelscope.cn"),
        }
    }
}

#[derive(Clone, Default, Serialize)]
pub(super) struct Job {
    pub(super) active: bool,
    pub(super) cancelling: bool,
    pub(super) received: u64,
    pub(super) source: Option<Source>,
    pub(super) error: Option<String>,
    #[serde(skip)]
    committed: bool,
}

#[derive(Default)]
pub(super) struct Transfer(Mutex<Job>);

impl Transfer {
    pub(super) fn snapshot(&self) -> Job {
        self.0.lock().unwrap().clone()
    }

    pub(super) fn begin(&self, source: Source) -> Result<(), String> {
        let mut job = self.0.lock().unwrap();
        if job.active {
            return Err("模型正在下载".into());
        }
        *job = Job { active: true, source: Some(source), ..Job::default() };
        Ok(())
    }

    pub(super) fn cancel(&self) {
        let mut job = self.0.lock().unwrap();
        if job.active && !job.committed {
            job.cancelling = true;
        }
    }

    pub(super) fn finish(&self, result: Result<(), String>) {
        let mut job = self.0.lock().unwrap();
        job.error = if job.cancelling { Some("已取消下载".into()) } else { result.err() };
        job.active = false;
        job.cancelling = false;
    }

    fn progress(&self, received: u64) -> Result<(), String> {
        let mut job = self.0.lock().unwrap();
        if job.cancelling {
            return Err("已取消下载".into());
        }
        job.received = received;
        Ok(())
    }

    pub(super) fn connect(&self, source: Source, address: &str, size: u64) -> Result<ureq::Body, String> {
        let timeout = Some(Duration::from_secs(12));
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .timeout_resolve(timeout)
            .timeout_connect(timeout)
            .timeout_recv_response(timeout)
            .timeout_per_read(timeout)
            .timeout_global(Some(Duration::from_secs(4 * 3600)))
            .build()
            .into();
        let mut url = Url::parse(address).map_err(|_| "模型地址无效")?;
        for _ in 0..=5 {
            self.progress(0)?;
            if !source.accepts(&url) {
                return Err("下载源跳转到了未核实的地址".into());
            }
            let res =
                agent.get(url.as_str()).header("Accept-Encoding", "identity").call().map_err(|err| match err {
                    ureq::Error::StatusCode(code) => format!("下载源返回 HTTP {code}，请稍后重试"),
                    _ => "连接下载源失败，请检查网络或手动放置文件".into(),
                })?;
            if res.status().is_redirection() {
                let next =
                    res.headers().get("location").and_then(|h| h.to_str().ok()).ok_or("下载源没有返回跳转地址")?;
                url = url.join(next).map_err(|_| "下载源跳转地址无效")?;
                continue;
            }
            if res.status() != 200 || res.body().content_length().is_some_and(|n| n != size) {
                return Err("下载源返回的文件大小或状态不符".into());
            }
            return Ok(res.into_body());
        }
        Err("下载源跳转次数过多".into())
    }

    pub(super) fn install(&self, mut input: impl Read, target: &Path, asset: &Artifact) -> Result<(), String> {
        self.progress(0)?;
        if target.try_exists().map_err(|e| e.to_string())? {
            return Err("同名文件已存在，未覆盖".into());
        }
        let mut temp = tempfile::Builder::new()
            .prefix(".valley-")
            .suffix(".part")
            .tempfile_in(target.parent().ok_or("模型目录无效")?)
            .map_err(|e| format!("无法创建下载临时文件：{e}"))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        let mut received = 0;
        loop {
            self.progress(received)?;
            let n = input.read(&mut buffer).map_err(|_| "下载中断，请检查网络后重试")?;
            if n == 0 {
                break;
            }
            received += n as u64;
            if received > asset.bytes {
                return Err("文件超过预期大小，已停止下载".into());
            }
            temp.write_all(&buffer[..n]).map_err(|e| format!("模型写入失败，请检查磁盘空间：{e}"))?;
            hasher.update(&buffer[..n]);
        }
        if received != asset.bytes || !asset.matches(hasher) {
            return Err("模型大小或 SHA-256 校验失败，未安装".into());
        }
        temp.as_file().sync_all().map_err(|e| format!("保存模型失败：{e}"))?;
        // Serialize cancellation with the final, same-directory no-replace move.
        let mut job = self.0.lock().unwrap();
        if job.cancelling {
            return Err("已取消下载".into());
        }
        temp.persist_noclobber(target).map_err(|e| format!("无法安装模型，未覆盖已有文件：{}", e.error))?;
        job.committed = true;
        Ok(())
    }
}
