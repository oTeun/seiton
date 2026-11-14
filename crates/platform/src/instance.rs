//! Single instance (SHELL-01): the first Seiton owns a local endpoint (a named pipe on
//! Windows, a Unix socket elsewhere); a second launch connects, asks the first to show its
//! window, and exits.

use std::io;

/// Endpoint path for this user.
pub fn endpoint(name: &str) -> String {
    #[cfg(windows)]
    {
        format!(r"\\.\pipe\{name}")
    }
    #[cfg(not(windows))]
    {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        dir.join(format!("{name}.sock"))
            .to_string_lossy()
            .into_owned()
    }
}

/// Outcome of [`claim`].
pub enum Claim {
    /// We are the first instance; "show" requests from later launches arrive on the channel.
    Primary(async_channel::Receiver<()>),
    /// Another instance was asked to show itself; exit.
    Secondary,
}

#[cfg(windows)]
pub async fn claim(name: &str) -> io::Result<Claim> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};

    let path = endpoint(name);
    let first = match ServerOptions::new().first_pipe_instance(true).create(&path) {
        Ok(s) => s,
        Err(_) => {
            // Someone owns it: ask them to show up. Connecting is the request; the write is
            // best effort (the primary may already have handled us).
            let mut c = ClientOptions::new().open(&path)?;
            let _ = c.write_all(b"show\n").await;
            return Ok(Claim::Secondary);
        }
    };
    let (tx, rx) = async_channel::unbounded();
    tokio::spawn(async move {
        let mut server = first;
        loop {
            if server.connect().await.is_ok() {
                // Drain the request before closing so the client's write succeeds.
                let mut buf = [0u8; 16];
                let _ = tokio::time::timeout(
                    std::time::Duration::from_millis(500),
                    server.read(&mut buf),
                )
                .await;
                let _ = tx.send(()).await;
            }
            match ServerOptions::new().create(&path) {
                Ok(next) => server = next,
                Err(e) => {
                    tracing::warn!("single-instance pipe: {e}");
                    return;
                }
            }
            if tx.is_closed() {
                return;
            }
        }
    });
    Ok(Claim::Primary(rx))
}

#[cfg(unix)]
pub async fn claim(name: &str) -> io::Result<Claim> {
    use tokio::io::AsyncWriteExt;
    use tokio::net::{UnixListener, UnixStream};

    let path = endpoint(name);
    if let Ok(mut c) = UnixStream::connect(&path).await {
        let _ = c.write_all(b"show\n").await;
        return Ok(Claim::Secondary);
    }
    // Stale socket from a crash: replace it.
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    let (tx, rx) = async_channel::unbounded();
    tokio::spawn(async move {
        while listener.accept().await.is_ok() {
            if tx.send(()).await.is_err() {
                return;
            }
        }
    });
    Ok(Claim::Primary(rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn second_launch_reaches_the_first() {
        let name = format!("seiton-instance-test-{}", std::process::id());
        let Claim::Primary(rx) = claim(&name).await.unwrap() else {
            panic!("first claim must be primary");
        };
        assert!(matches!(claim(&name).await.unwrap(), Claim::Secondary));
        tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("show request")
            .unwrap();
    }

    /// #248: `main` claims with `block_on` before gpui exists. The primary's listener must
    /// keep answering on the runtime's workers after that `block_on` has returned.
    #[test]
    fn claim_from_sync_main_keeps_listening() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let name = format!("seiton-instance-sync-test-{}", std::process::id());
        let Claim::Primary(rx) = rt.block_on(claim(&name)).unwrap() else {
            panic!("first claim must be primary");
        };
        // A later launch, from its own runtime as a separate process would.
        let other = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert!(matches!(
            other.block_on(claim(&name)).unwrap(),
            Claim::Secondary
        ));
        let got = std::thread::spawn(move || rx.recv_blocking());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !got.is_finished() {
            assert!(std::time::Instant::now() < deadline, "no show request");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        got.join().unwrap().unwrap();
    }
}
