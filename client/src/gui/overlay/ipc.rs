//! Локальный JSON-lines IPC между главным клиентом и отдельным overlay-процессом.

use super::model::OverlaySnapshot;
use crate::config::OverlayLayout;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};

/// Максимальная длина одной JSON-строки в локальном IPC между главным процессом и overlay.
pub const MAX_IPC_LINE_BYTES: usize = 256 * 1024;

/// Читает одну строку из потока с жёстким лимитом байт (защита от неограниченного роста буфера).
pub fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = reader.take((max_bytes + 1) as u64).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("IPC line exceeds {max_bytes} bytes"),
        ));
    }
    let text = String::from_utf8(buf)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(Some(text))
}
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
        let writer = match std::thread::Builder::new()
            .name("overlay-ipc-writer".into())
            .spawn(move || {
                let mut output = BufWriter::new(stdin);
                loop {
                    match command_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(message) => {
                            let shutdown = matches!(&message, OverlayIpc::Shutdown);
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

                    let snapshot = match writer_snapshot.lock() {
                        Ok(mut slot) => slot.take(),
                        Err(_) => None,
                    };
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
            }) {
            Ok(writer) => writer,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error).context("поток записи overlay IPC");
            }
        };

        let reader = match std::thread::Builder::new()
            .name("overlay-ipc-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    match read_bounded_line(&mut reader, MAX_IPC_LINE_BYTES) {
                        Ok(None) => break,
                        Ok(Some(line)) if line.trim().is_empty() => {}
                        Ok(Some(line)) => match serde_json::from_str::<OverlayIpc>(&line) {
                            Ok(message) => {
                                if event_tx.send(message).is_err() {
                                    break;
                                }
                            }
                            Err(error) => {
                                let _ = event_tx
                                    .send(OverlayIpc::Error(format!("overlay IPC JSON: {error}")));
                            }
                        },
                        Err(error) => {
                            let _ = event_tx
                                .send(OverlayIpc::Error(format!("overlay IPC read: {error}")));
                            break;
                        }
                    }
                }
            }) {
            Ok(reader) => reader,
            Err(error) => {
                let _ = command_tx.send(OverlayIpc::Shutdown);
                let _ = child.kill();
                let _ = child.wait();
                let _ = writer.join();
                return Err(error).context("поток чтения overlay IPC");
            }
        };

        let process = Self {
            child,
            command_tx,
            writer: Some(writer),
            reader: Some(reader),
        };
        let handle = OverlayHandle {
            command_tx: process.command_tx.clone(),
            event_rx,
            snapshot,
        };
        process
            .command_tx
            .send(OverlayIpc::ReplaceLayout(initial_layout))
            .context("первичная раскладка overlay")?;
        Ok((process, handle))
    }

    fn shutdown_inner(&mut self) {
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
                Err(_) => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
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

impl Drop for OverlayProcess {
    fn drop(&mut self) {
        self.shutdown_inner();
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
            OverlayIpc::LayoutChanged(OverlayLayout::default()),
            OverlayIpc::Snapshot(OverlaySnapshot::default()),
            OverlayIpc::Error("test".into()),
            OverlayIpc::Shutdown,
        ];
        for message in messages {
            let json = serde_json::to_string(&message).unwrap();
            let decoded: OverlayIpc = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, message);
        }
    }

    #[test]
    fn writer_emits_one_json_object_per_line() {
        let messages = [
            OverlayIpc::SetEnabled(true),
            OverlayIpc::Snapshot(OverlaySnapshot::default()),
            OverlayIpc::Shutdown,
        ];
        let mut bytes = Vec::new();
        for message in &messages {
            write_message(&mut bytes, message).unwrap();
        }
        let decoded: Vec<_> = BufReader::new(bytes.as_slice())
            .lines()
            .map(|line| serde_json::from_str::<OverlayIpc>(&line.unwrap()).unwrap())
            .collect();
        assert_eq!(decoded, messages);
    }
}
