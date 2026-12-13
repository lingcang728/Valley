//! One requested local dictation, scoped to the requesting settings webview.
//! Separate from diag.on: never enables audio dumps, logging or network traffic.
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{ipc::Channel, State, WebviewWindow};

const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Comparison {
    raw: Vec<String>,
    after_dictionary: String,
    final_text: String,
    mode: String,
    elapsed_ms: u128,
}

struct Request {
    channel: Channel<Option<Comparison>>,
    deadline: Instant,
    claimed: bool,
    raw: Vec<String>,
}

#[derive(Clone, Default)]
pub(super) struct Monitor(Arc<Mutex<Option<Request>>>);

// The recording owns only a revocable ticket. Clearing the monitor discards
// intermediate text immediately, even while a long recording is still active.
#[derive(Default)]
pub(super) struct Capture(Option<(Monitor, u32)>);

impl Monitor {
    fn arm(&self, channel: Channel<Option<Comparison>>) {
        *self.0.lock().unwrap() = Some(Request {
            channel,
            deadline: Instant::now() + TIMEOUT,
            claimed: false,
            raw: Vec::new(),
        });
    }

    pub(super) fn start(&self, mode: &str) -> Capture {
        let mut slot = self.0.lock().unwrap();
        let Some(request) = slot.as_mut() else {
            return Capture::default();
        };
        if request.claimed {
            return Capture::default();
        }
        if !matches!(mode, "faithful" | "tidy") || Instant::now() >= request.deadline {
            let request = slot.take().unwrap();
            drop(slot);
            let _ = request.channel.send(None);
            return Capture::default();
        }
        request.claimed = true;
        Capture(Some((self.clone(), request.channel.id())))
    }

    fn take(&self, id: u32) -> Option<Request> {
        let mut slot = self.0.lock().unwrap();
        slot.take_if(|r| r.channel.id() == id)
    }

    pub(super) fn close(&self) {
        self.0.lock().unwrap().take();
    }
}

impl Capture {
    // None discards an early trial invalidated by resumed speech.
    pub(super) fn segment(&self, raw: Option<&str>) {
        let Some((monitor, id)) = &self.0 else { return };
        let mut slot = monitor.0.lock().unwrap();
        let Some(r) = slot.as_mut().filter(|r| r.channel.id() == *id) else {
            return;
        };
        if Instant::now() >= r.deadline {
            slot.take();
        } else if let Some(raw) = raw {
            r.raw.push(raw.to_owned());
        } else {
            r.raw.clear();
        }
    }

    pub(super) fn finish(
        mut self,
        mode: &str,
        dictionary: &str,
        delivered: &str,
        elapsed_ms: u128,
    ) {
        let Some((monitor, id)) = self.0.take() else {
            return;
        };
        let Some(request) = monitor.take(id) else {
            return;
        };
        let result =
            (Instant::now() < request.deadline && !request.raw.is_empty()).then(|| Comparison {
                raw: request.raw,
                after_dictionary: dictionary.to_owned(),
                final_text: delivered.to_owned(),
                mode: mode.to_owned(),
                elapsed_ms,
            });
        let _ = request.channel.send(result);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Esc, silence, failed decoding and all other early exits disarm the request.
        if let Some((monitor, id)) = self.0.take() {
            if let Some(request) = monitor.take(id) {
                let _ = request.channel.send(None);
            }
        }
    }
}

#[tauri::command]
pub(super) fn observe_dictation(
    window: WebviewWindow,
    monitor: State<'_, Monitor>,
    channel: Channel<Option<Comparison>>,
) -> Result<(), &'static str> {
    if window.label() != "main" {
        return Err("仅限主窗口");
    }
    monitor.arm(channel);
    Ok(())
}

#[tauri::command]
pub(super) fn stop_observing(window: WebviewWindow, monitor: State<'_, Monitor>, ticket: u32) {
    if window.label() == "main" {
        monitor.take(ticket);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use tauri::ipc::InvokeResponseBody;

    fn listen(monitor: &Monitor) -> mpsc::Receiver<serde_json::Value> {
        let (tx, rx) = mpsc::channel();
        monitor.arm(Channel::new(move |body| {
            let InvokeResponseBody::Json(body) = body else {
                panic!()
            };
            tx.send(serde_json::from_str(&body).unwrap()).unwrap();
            Ok(())
        }));
        rx
    }

    #[test]
    fn no_capture_by_default_and_no_selection_or_remote_polish() {
        let monitor = Monitor::default();
        assert!(monitor.start("faithful").0.is_none());
        for mode in ["rewrite", "deep", "unknown"] {
            let rx = listen(&monitor);
            assert!(monitor.start(mode).0.is_none());
            assert!(rx.try_recv().unwrap().is_null());
            assert!(monitor.start("tidy").0.is_none());
        }
    }

    #[test]
    fn once_only_preserves_asr_boundaries_and_discards_trials() {
        let monitor = Monitor::default();
        let rx = listen(&monitor);
        let capture = monitor.start("tidy");
        assert!(monitor.start("tidy").0.is_none());
        capture.segment(Some("试算"));
        capture.segment(None);
        capture.segment(Some("嗯，打 开"));
        capture.segment(Some("git hub"));
        capture.finish("tidy", "打开 GitHub", "打开 GitHub。", 123);
        let report = rx.try_recv().unwrap();
        assert_eq!(report["raw"], serde_json::json!(["嗯，打 开", "git hub"]));
        assert_eq!(report["afterDictionary"], "打开 GitHub");
        assert_eq!(report["finalText"], "打开 GitHub。");
        assert_eq!(report["elapsedMs"], 123);
        assert!(monitor.start("tidy").0.is_none());
    }

    #[test]
    fn cancel_expiry_and_late_completions_disclose_nothing() {
        let monitor = Monitor::default();
        let rx = listen(&monitor);
        drop(monitor.start("faithful"));
        assert!(rx.try_recv().unwrap().is_null());

        let old = listen(&monitor);
        let capture = monitor.start("tidy");
        capture.segment(Some("不再需要"));
        monitor.close();
        let next = listen(&monitor);
        capture.finish("tidy", "旧", "旧", 10);
        assert!(old.try_recv().is_err());
        let capture = monitor.start("faithful");
        capture.segment(Some("到期"));
        monitor.0.lock().unwrap().as_mut().unwrap().deadline = Instant::now();
        capture.finish("faithful", "新", "新", 20);
        assert!(next.try_recv().unwrap().is_null());
    }
}
