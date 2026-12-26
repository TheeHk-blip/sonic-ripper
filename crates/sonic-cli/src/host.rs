use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use directories::ProjectDirs;
use serde_json::Value;
use sonic_core::cancel::DownloadRegistry;
use sonic_core::host::{
    BoxFuture, Host, ProcessChild, ProcessEvent, ProcessOutput, SpawnedProcess,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, Notify};

use crate::cli::Cli;
#[cfg(unix)]
use crate::detach;
use crate::progress::Progress;

pub(crate) const BINARIES_DIR_ENV: &str = "SONIC_BINARIES_DIR";

pub(crate) struct CliProcessChild {
    pub(crate) killed: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) notify: Arc<Notify>,
}

impl ProcessChild for CliProcessChild {
    fn kill(&self) -> io::Result<()> {
        self.killed
            .store(true, std::sync::atomic::Ordering::Release);
        self.notify.notify_one();
        Ok(())
    }
}

pub(crate) struct CliHost {
    pub(crate) data_dir: PathBuf,
    pub(crate) binaries_dir: PathBuf,
    pub(crate) registry: Arc<DownloadRegistry>,
    pub(crate) progress: Arc<Progress>,
}

pub(crate) fn resolve_data_dir(cli: &Cli) -> PathBuf {
    cli.config_dir.clone().unwrap_or_else(|| {
        ProjectDirs::from("com", "TheeHk-blip", "sonic-ripper-cli")
            .map(|dirs| dirs.data_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".sonic-ripper-cli"))
    })
}

impl CliHost {
    pub(crate) fn new(cli: &Cli, progress: Arc<Progress>) -> Self {
        let data_dir = resolve_data_dir(cli);
        let binaries_dir = cli
            .binaries_dir
            .clone()
            .or_else(|| env::var_os(BINARIES_DIR_ENV).map(PathBuf::from))
            .unwrap_or_else(|| {
                env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(Path::to_path_buf))
                    .unwrap_or_else(|| PathBuf::from("."))
            });
        Self {
            data_dir,
            binaries_dir,
            registry: Arc::new(DownloadRegistry::default()),
            progress,
        }
    }
}

impl Host for CliHost {
    fn data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }

    fn app_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    fn emit(&self, event: &str, payload: Value) {
        self.progress.handle(event, &payload);
    }

    fn registry(&self) -> Arc<DownloadRegistry> {
        self.registry.clone()
    }

    fn run_output(
        &self,
        name: &str,
        args: Vec<String>,
    ) -> BoxFuture<'_, io::Result<ProcessOutput>> {
        let binary = self.resolve_binary(name);
        let name = name.to_string();
        Box::pin(async move {
            let binary = require_binary(binary, &name)?;
            let output = Command::new(binary)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .await?;
            Ok(ProcessOutput {
                success: output.status.success(),
                stdout: output.stdout,
                stderr: output.stderr,
            })
        })
    }

    fn spawn_stream(&self, name: &str, args: Vec<String>) -> io::Result<SpawnedProcess> {
        let binary = require_binary(self.resolve_binary(name), name)?;
        let mut child = Command::new(binary)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let stdout = child.stdout.take().expect("stdout piped");
        let stderr = child.stderr.take().expect("stderr piped");
        let (tx, events) = mpsc::channel(64);

        async fn pump_lines<R: tokio::io::AsyncRead + Unpin>(
            reader: R,
            tx: mpsc::Sender<ProcessEvent>,
            is_stderr: bool,
        ) {
            let mut br = BufReader::new(reader);
            let mut buf = Vec::with_capacity(512);
            loop {
                buf.clear();
                match br.read_until(b'\n', &mut buf).await {
                    Ok(0) => break,
                    Ok(_) => {
                        while matches!(buf.last(), Some(b'\n' | b'\r')) {
                            buf.pop();
                        }
                        let ev = if is_stderr {
                            ProcessEvent::Stderr(std::mem::take(&mut buf))
                        } else {
                            ProcessEvent::Stdout(std::mem::take(&mut buf))
                        };
                        if tx.send(ev).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        }

        let out_handle = tokio::spawn(pump_lines(stdout, tx.clone(), false));
        let err_handle = tokio::spawn(pump_lines(stderr, tx.clone(), true));

        let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let killed_wait = killed.clone();
        let notify_wait = notify.clone();
        let done_tx = tx.clone();

        tokio::spawn(async move {
            let status = if killed_wait.load(std::sync::atomic::Ordering::Acquire) {
                let _ = child.start_kill();
                child.wait().await
            } else {
                tokio::select! {
                    res = child.wait() => res,
                    _ = notify_wait.notified() => {
                        let _ = child.start_kill();
                        child.wait().await
                    }
                }
            };
            // Ensure stdout/stderr lines are flushed before emitting Terminated.
            let _ = out_handle.await;
            let _ = err_handle.await;
            match status {
                Ok(st) => {
                    let _ = done_tx.send(ProcessEvent::Terminated(st.code())).await;
                }
                Err(e) => {
                    let _ = done_tx.send(ProcessEvent::Error(e.to_string())).await;
                }
            }
        });

        Ok(SpawnedProcess {
            events,
            child: Arc::new(CliProcessChild { killed, notify }),
        })
    }

    fn resolve_binary(&self, name: &str) -> Option<PathBuf> {
        let bundled = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        };
        let local = self.binaries_dir.join(&bundled);
        if local.is_file() {
            return Some(local);
        }

        let system_name = match name {
            "sonic-yt-dlp" => "yt-dlp",
            "sonic-ffmpeg" => "ffmpeg",
            "sonic-deno" => "deno",
            _ => name,
        };
        let system_file = if cfg!(windows) {
            format!("{system_name}.exe")
        } else {
            system_name.to_string()
        };
        env::var_os("PATH").and_then(|paths| {
            env::split_paths(&paths)
                .map(|dir| dir.join(&system_file))
                .find(|path| path.is_file())
        })
    }
}

pub(crate) fn require_binary(path: Option<PathBuf>, name: &str) -> io::Result<PathBuf> {
    path.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "Could not find '{name}'. Put it in --binaries-dir, set {BINARIES_DIR_ENV}, \
                 or install '{name}' on PATH."
            ),
        )
    })
}

#[cfg(unix)]
pub(crate) fn spawn_signal_watcher(
    registry: Arc<DownloadRegistry>,
    progress: Arc<Progress>,
    data_dir: PathBuf,
    detached_slug: Option<String>,
    run_id: Option<String>,
) {
    tokio::spawn(async move {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        let mut sigint = signal(SignalKind::interrupt()).ok();

        let code = tokio::select! {
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => 143,
            _ = async {
                if let Some(ref mut s) = sigint {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => 130,
        };

        registry.cancel_all();
        // Give cancelled child processes a brief window to react before exiting.
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        // std::process::exit skips Drop, so explicitly remove active .download-* staging dirs.
        let removed = sonic_core::catalog::cleanup_active_work_dirs();
        progress.finish();
        if let Some(ref slug) = detached_slug {
            let _ = detach::remove_pidfile_if_matches(
                &data_dir,
                slug,
                run_id.as_deref().unwrap_or_default(),
            );
        }
        if removed > 0 {
            eprintln!(
                "[warn] Received termination signal, cancelled active downloads and removed {removed} partial staging folder(s)."
            );
        } else {
            eprintln!("[warn] Received termination signal, cancelling active downloads...");
        }
        std::process::exit(code);
    });
}

#[cfg(not(unix))]
pub(crate) fn spawn_signal_watcher(
    _registry: Arc<DownloadRegistry>,
    _progress: Arc<Progress>,
    _data_dir: PathBuf,
    _detached_slug: Option<String>,
    _run_id: Option<String>,
) {
}
