use std::collections::VecDeque;
use std::sync::Mutex;

use once_cell::sync::OnceCell;
use serde::Serialize;

use crate::host::HostRef;

const MAX_BUFFERED_LOGS: usize = 500;

static HOST: OnceCell<HostRef> = OnceCell::new();
static LOG_BUFFER: Mutex<VecDeque<LogLine>> = Mutex::new(VecDeque::new());

pub fn init(host: HostRef) {
    let _ = HOST.set(host);
}

#[derive(Clone, Serialize)]
pub struct LogLine {
    pub level: String,
    pub msg: String,
    pub ts: String,
}

pub fn recent_logs() -> Vec<LogLine> {
    LOG_BUFFER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect()
}

pub fn log(level: &str, msg: impl Into<String>) {
    let entry = LogLine {
        level: level.to_string(),
        msg: msg.into(),
        ts: chrono::Local::now().format("%H:%M:%S%.3f").to_string(),
    };
    {
        let mut buf = LOG_BUFFER.lock().unwrap_or_else(|e| e.into_inner());
        if buf.len() >= MAX_BUFFERED_LOGS {
            buf.pop_front();
        }
        buf.push_back(entry.clone());
    }
    if let Some(host) = HOST.get() {
        crate::host::emit(host, "app-log", entry);
    }
}

pub fn info(msg: impl Into<String>) {
    log("info", msg);
}

pub fn warn(msg: impl Into<String>) {
    log("warn", msg);
}

pub fn error(msg: impl Into<String>) {
    log("error", msg);
}

pub fn proc(source: &str, line: &str) {
    log("proc", format!("[{source}] {line}"));
}
