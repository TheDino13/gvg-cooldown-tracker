//! Локальный JSON-lines IPC между главным клиентом и отдельным overlay-процессом.

use super::model::OverlaySnapshot;
use crate::config::OverlayLayout;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum OverlayIpc {
    Snapshot(OverlaySnapshot),
    SetEnabled(bool),
    SetEditing(bool),
    ReplaceLayout(OverlayLayout),
    LayoutChanged(OverlayLayout),
    Shutdown,
    Error(String),
}

pub type SharedSnapshot = Arc<Mutex<Option<OverlaySnapshot>>>;

pub struct OverlayHandle {
    pub command_tx: Sender<OverlayIpc>,
    pub event_rx: Receiver<OverlayIpc>,
    pub snapshot: SharedSnapshot,
}

pub struct OverlayProcess {
    child: Child,
    command_tx: Sender<OverlayIpc>,
    writer: Option<JoinHandle<()>>,
    reader: Option<JoinHandle<()>>,
}

impl OverlayProcess {
    pub fn spawn(initial_layout: OverlayLayout) -> Result<(Self, OverlayHandle)> {
        let exe = std::env::current_exe().context("путь к текущему exe")?;
        let mut child = Command::new(exe)
            .arg("--overlay-child")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("запуск overlay-процесса")?;
        let stdin = child.stdin.take().context("stdin overlay-процесса")?;
        let stdout = child.stdout.take().context("stdout overlay-процесса")?;

        let (command_tx, command_rx) = mpsc::channel::<OverlayIpc>();
        let (event_tx, event_rx) = mpsc::channel::<OverlayIpc>();
        let snapshot = SharedSnapshot::default();

        let writer_snapshot = Arc::clone(&snapshot);
        let writer_events = event_tx.clone();
        let writer = std::thread::Builder::new()
            .name("overlay-ipc-writer".into())
            .spawn(move || {
                let mut output = BufWriter::new(stdin);
                loop {
                    let mut shutdown = false;
                    match command_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(message) => {
                            shutdown = matches!(&message, OverlayIpc::Shutdown);
                            if let Err(error) = write_message(&mut output, &message) {
                                let _ = writer_events.send(OverlayIpc::Error(format!(
                                    "overlay IPC write: {error:#}"
                                )));
                                break;
                            }
                            if shutdown {
                                break;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }

                    let snapshot = writer_snapshot.lock().unwrap().take();
                    if let Some(snapshot) = snapshot {
                        if let Err(error) =
                            write_message(&mut output, &OverlayIpc::Snapshot(snapshot))
                        {
                            let _ = writer_events.send(OverlayIpc::Error(format!(
                                "overlay IPC snapshot: {error:#}"
                            )));
                            break;
                        }
                    }
                }
            })
            .context("поток записи overlay IPC")?;

        let reader = std::thread::Builder::new()
            .name("overlay-ipc-reader".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    match line {
                        Ok(line) if line.trim().is_empty() => {}
                        Ok(line) => match serde_json::from_str::<OverlayIpc>(&line) {
                            Ok(message) => {
                                if event_tx.send(message).is_err() {
                                    break;
                                }
                            }
                            Err(error) => {
                                let _ = event_tx.send(OverlayIpc::Error(format!(
                                    "overlay IPC JSON: {error}"
                                )));
                            }
                        },
                        Err(error) => {
                            let _ = event_tx.send(OverlayIpc::Error(format!(
                                "overlay IPC read: {error}"
                            )));
                            break;
                        }
                    }
                }
            })
            .context("поток чтения overlay IPC")?;

        command_tx
            .send(OverlayIpc::ReplaceLayout(initial_layout))
            .context("первичная раскладка overlay")?;
        let handle_tx = command_tx.clone();
        Ok((
            Self {
                child,
                command_tx,
                writer: Some(writer),
                reader: Some(reader),
            },
            OverlayHandle {
                command_tx: handle_tx,
                event_rx,
                snapshot,
            },
        ))
    }

    pub fn shutdown(mut self) {
        let _ = self.command_tx.send(OverlayIpc::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(None) => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
                Err(_) => break,
            }
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn write_message(writer: &mut impl Write, message: &OverlayIpc) -> Result<()> {
    serde_json::to_writer(&mut *writer, message).context("сериализация overlay IPC")?;
    writer.write_all(b"\n").context("newline overlay IPC")?;
    writer.flush().context("flush overlay IPC")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_messages_roundtrip_as_json_lines() {
        let messages = vec![
            OverlayIpc::SetEnabled(true),
            OverlayIpc::SetEditing(false),
            OverlayIpc::ReplaceLayout(OverlayLayout::default()),
            OverlayIpc::Snapshot(OverlaySnapshot::default()),
            OverlayIpc::Shutdown,
        ];
        for message in messages {
            let json = serde_json::to_string(&message).unwrap();
                let decoded: OverlayIpc = serde_json::from_str(&json).unwrap();
            match (message, decoded) {
                (OverlayIpc::SetEnabled(a), OverlayIpc::SetEnabled(b)) => assert_eq!(a, b),
                (OverlayIpc::SetEditing(a), OverlayIpc::SetEditing(b)) => assert_eq!(a, b),
                (OverlayIpc::ReplaceLayout(a), OverlayIpc::ReplaceLayout(b)) => assert_eq!(a, b),
                (OverlayIpc::Snapshot(a), OverlayIpc::Snapshot(b)) => assert_eq!(a, b),
                (OverlayIpc::Shutdown, OverlayIpc::Shutdown) => {}
                (a, b) => panic!("IPC mismatch: {a:?} != {b:?}"),
            }
        }
    }
}
