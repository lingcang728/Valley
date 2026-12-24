//! 桌面端云同步后台线程：
//! - 独立单线程运行，断网、超时绝不拖慢录音与出字。
//! - 触发时机：说完一段后 2 秒、词典/删除改动后 2 秒、打开或切回窗口立即同步、历史页停留时每 15 秒一次、手动「立即同步」。
//! - 拉到新词立刻热重建内存词典（免重启）并通知前端刷新；拉到新历史通知前端刷新。

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use valley_store::sync::{self, SyncConfig, SyncState};

#[derive(Clone, Debug, Default, Serialize)]
pub struct UiSyncState {
    pub syncing: bool,
    pub last_sync_at: i64,
    pub last_error: String,
    pub pending: i64,
    pub retry_at: i64,
    pub cursor: i64,
}

enum Cmd {
    TriggerAfter(Duration),
    RunNow(Option<Sender<Result<UiSyncState, String>>>),
}

static TX: OnceLock<Sender<Cmd>> = OnceLock::new();
static SYNCING: Mutex<bool> = Mutex::new(false);

fn current_ui_state(syncing: bool) -> UiSyncState {
    let (owner, device) = crate::config::identity();
    let s: SyncState = sync::read_state(&crate::config::dir(), &owner, &device).unwrap_or_default();
    UiSyncState {
        syncing,
        last_sync_at: s.last_sync_at,
        last_error: s.last_error,
        pending: s.pending,
        retry_at: s.retry_at,
        cursor: s.cursor,
    }
}

pub fn start(app: AppHandle) {
    let (tx, rx) = mpsc::channel::<Cmd>();
    if TX.set(tx).is_err() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("valley-sync".into())
        .spawn(move || worker(app, rx));
}

pub fn trigger_after(delay: Duration) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(Cmd::TriggerAfter(delay));
    }
}

pub fn trigger_now() {
    if let Some(tx) = TX.get() {
        let _ = tx.send(Cmd::RunNow(None));
    }
}

fn worker(app: AppHandle, rx: Receiver<Cmd>) {
    let mut deadline: Option<Instant> = None;
    let mut waiters: Vec<Sender<Result<UiSyncState, String>>> = Vec::new();
    loop {
        let cmd = match deadline {
            Some(at) => {
                let wait = at.saturating_duration_since(Instant::now());
                if wait.is_zero() {
                    deadline = None;
                    run_once(&app, &mut waiters);
                    continue;
                }
                match rx.recv_timeout(wait) {
                    Ok(c) => Some(c),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        deadline = None;
                        run_once(&app, &mut waiters);
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            },
        };

        let Some(c) = cmd else { continue };
        match c {
            Cmd::TriggerAfter(d) => {
                let target = Instant::now() + d;
                deadline = Some(deadline.map_or(target, |old| old.min(target)));
            }
            Cmd::RunNow(reply) => {
                if let Some(r) = reply {
                    waiters.push(r);
                }
                deadline = None;
                // 合并队列里已有的同批请求
                while let Ok(more) = rx.try_recv() {
                    if let Cmd::RunNow(Some(r)) = more {
                        waiters.push(r);
                    }
                }
                run_once(&app, &mut waiters);
            }
        }
    }
}

fn run_once(app: &AppHandle, waiters: &mut Vec<Sender<Result<UiSyncState, String>>>) {
    let cfg = crate::config::get();
    if !cfg.sync_enabled {
        let st = current_ui_state(false);
        for w in waiters.drain(..) {
            let _ = w.send(Err("云同步未开启".into()));
        }
        let _ = app.emit("sync-state", st);
        return;
    }
    let (owner_id, device_id) = crate::config::identity();
    if device_id.is_empty() {
        for w in waiters.drain(..) {
            let _ = w.send(Err("设备编号未就绪".into()));
        }
        return;
    }
    *SYNCING.lock().unwrap() = true;
    let _ = app.emit("sync-state", current_ui_state(true));

    let sc = SyncConfig {
        endpoint: if cfg.sync_url.trim().is_empty() {
            sync::DEFAULT_ENDPOINT.to_string()
        } else {
            cfg.sync_url.clone()
        },
        token: cfg.sync_token.clone(),
        owner_id,
        device_id,
    };
    let result = sync::sync_http(&crate::config::dir(), &sc);
    *SYNCING.lock().unwrap() = false;

    let ui_state = current_ui_state(false);
    let _ = app.emit("sync-state", ui_state.clone());

    match result {
        Ok(report) => {
            if report.words_changed {
                if let Ok(words) = crate::dict::reload_from_disk() {
                    let _ = app.emit("words-updated", words);
                }
            }
            if report.history_changed {
                let _ = app.emit("history-changed", ());
            }
            for w in waiters.drain(..) {
                let _ = w.send(Ok(ui_state.clone()));
            }
        }
        Err(e) => {
            for w in waiters.drain(..) {
                let _ = w.send(Err(e.clone()));
            }
        }
    }
}

#[tauri::command]
pub fn sync_status() -> UiSyncState {
    let syncing = *SYNCING.lock().unwrap();
    current_ui_state(syncing)
}

#[tauri::command]
pub fn sync_trigger() {
    trigger_now();
}

#[tauri::command]
pub async fn sync_now() -> Result<UiSyncState, String> {
    let Some(tx) = TX.get().cloned() else {
        return Err("同步服务未启动".into());
    };
    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send(Cmd::RunNow(Some(reply_tx)))
        .map_err(|_| "同步线程已退出".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        reply_rx.recv().map_err(|_| "同步已取消".to_string())?
    })
    .await
    .map_err(|e| e.to_string())?
}
