use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use tracing::{debug, info, warn};

/// Result of attempting to become the primary GlassTube desktop instance.
pub enum InstanceAcquisition {
    /// This process is the primary running instance; `rx` receives deep-link URLs forwarded by future launches.
    Primary {
        guard: SingleInstanceGuard,
        rx: mpsc::Receiver<String>,
    },
    /// Another GlassTube instance was already running and received our focus/deep-link payload.
    ForwardedToPrimary,
}

/// Cleans up the instance port file when the primary process exits.
pub struct SingleInstanceGuard {
    lock_file: PathBuf,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_file);
    }
}

/// Ensures only one primary GlassTube desktop window runs per user data directory.
/// If another instance is already alive, forwards `forwarded_arg` (or `"FOCUS"`) to it via loopback IPC.
pub fn acquire_or_forward(
    data_dir: &Path,
    forwarded_arg: Option<&str>,
) -> Result<InstanceAcquisition> {
    let lock_file = data_dir.join("glasstube.instance");

    if let Ok(raw) = fs::read_to_string(&lock_file)
        && let Ok(port) = raw.trim().parse::<u16>()
    {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) {
            let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
            let payload = forwarded_arg.unwrap_or("FOCUS");
            if writeln!(stream, "{payload}").is_ok() {
                let _ = stream.flush();
                info!(
                    port,
                    payload, "forwarded launch to running GlassTube instance"
                );
                return Ok(InstanceAcquisition::ForwardedToPrimary);
            }
        }
    }

    // Either no lock file existed or the previous process exited ungracefully; bind a fresh loopback port.
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
    let port = listener.local_addr()?.port();
    fs::create_dir_all(data_dir)?;
    fs::write(&lock_file, port.to_string())?;

    let (tx, rx) = mpsc::channel::<String>();
    std::thread::Builder::new()
        .name("gt-single-instance".into())
        .spawn(move || {
            for incoming in listener.incoming() {
                match incoming {
                    Ok(stream) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut reader = BufReader::new(stream);
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_ok() {
                            let msg = line.trim().to_string();
                            if !msg.is_empty() {
                                debug!(msg = %msg, "received single-instance IPC message");
                                if tx.send(msg).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Err(err) => {
                        warn!("single-instance IPC accept error: {err}");
                        break;
                    }
                }
            }
        })?;

    Ok(InstanceAcquisition::Primary {
        guard: SingleInstanceGuard { lock_file },
        rx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_instance_forwards_deep_link_to_primary() {
        let dir =
            std::env::temp_dir().join(format!("glasstube-instance-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let first = acquire_or_forward(&dir, None).expect("acquire primary");
        let (guard, rx) = match first {
            InstanceAcquisition::Primary { guard, rx } => (guard, rx),
            InstanceAcquisition::ForwardedToPrimary => panic!("expected primary instance"),
        };

        let second =
            acquire_or_forward(&dir, Some("glasstube://play/dQw4w9WgXcQ")).expect("forward second");
        assert!(matches!(second, InstanceAcquisition::ForwardedToPrimary));

        let received = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("primary receives forwarded URL");
        assert_eq!(received, "glasstube://play/dQw4w9WgXcQ");

        drop(guard);
        let _ = fs::remove_dir_all(&dir);
    }
}
