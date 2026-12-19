//! Zero-TCP Named Pipe IPC server mode (`atlas --ipc-only`) — Issue #96.
//!
//! Creates an owner-SID DACL Named Pipe (`D:P(A;;GA;;;<CurrentUserSID>)`) with
//! `PIPE_REJECT_REMOTE_CLIENTS` and serves the existing `build_router(state)`
//! directly via `axum::serve` with zero `TcpListener::bind`.

/// Returns the default per-user Named Pipe path (`\\.\pipe\atlas-ipc-<username>`).
pub fn default_ipc_pipe_name() -> String {
    let raw_user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "local".to_string());
    let sanitized: String = raw_user
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let suffix = if sanitized.is_empty() {
        "local"
    } else {
        sanitized.as_str()
    };
    format!(r"\\.\pipe\atlas-ipc-{suffix}")
}

#[cfg(target_os = "windows")]
mod win_pipe_server {
    use super::super::{build_router, AppState};
    use crate::platform::ipc_dacl::{
        create_owner_only_pipe_async, current_user_sid_string, validate_atlas_pipe_name,
    };
    use axum::serve::Listener;
    use std::future::Future;
    use std::io;
    use std::sync::Arc;
    use tokio::net::windows::named_pipe::NamedPipeServer;

    struct OwnerPipeListener {
        pipe_name: String,
        owner_sid: String,
        next_server: NamedPipeServer,
    }

    impl OwnerPipeListener {
        fn new(pipe_name: String, owner_sid: String) -> Result<Self, String> {
            let first = Self::make_instance(&pipe_name, &owner_sid, true)?;
            Ok(Self {
                pipe_name,
                owner_sid,
                next_server: first,
            })
        }

        fn make_instance(
            pipe_name: &str,
            owner_sid: &str,
            first_instance: bool,
        ) -> Result<NamedPipeServer, String> {
            let raw_pipe = create_owner_only_pipe_async(
                pipe_name,
                owner_sid,
                first_instance,
                255, // PIPE_UNLIMITED_INSTANCES
                64 * 1024,
            )?;
            let raw_handle = raw_pipe.0;
            std::mem::forget(raw_pipe);
            unsafe { NamedPipeServer::from_raw_handle(raw_handle.cast()) }
                .map_err(|e| format!("NamedPipeServer::from_raw_handle failed: {e}"))
        }
    }

    impl Listener for OwnerPipeListener {
        type Io = NamedPipeServer;
        type Addr = String;

        async fn accept(&mut self) -> (Self::Io, Self::Addr) {
            loop {
                if let Err(err) = self.next_server.connect().await {
                    eprintln!("IPC pipe connect error: {err}");
                    if let Ok(fresh) = Self::make_instance(&self.pipe_name, &self.owner_sid, false)
                    {
                        self.next_server = fresh;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                    continue;
                }
                match Self::make_instance(&self.pipe_name, &self.owner_sid, false) {
                    Ok(replacement) => {
                        let connected = std::mem::replace(&mut self.next_server, replacement);
                        return (connected, self.pipe_name.clone());
                    }
                    Err(err) => {
                        eprintln!("IPC pipe re-arm error: {err}");
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                }
            }
        }

        fn local_addr(&self) -> io::Result<Self::Addr> {
            Ok(self.pipe_name.clone())
        }
    }

    /// Runs the ATLAS HTTP/1.1 router over an owner-only Named Pipe (zero TCP sockets).
    pub async fn serve_ipc_pipe<F>(
        pipe_name: &str,
        state: Arc<AppState>,
        shutdown: F,
    ) -> Result<(), String>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        validate_atlas_pipe_name(pipe_name)?;
        let owner_sid = current_user_sid_string()?;
        let listener = OwnerPipeListener::new(pipe_name.to_string(), owner_sid)?;
        let app = build_router(state);
        axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await
            .map_err(|e| format!("IPC pipe server error: {e}"))
    }
}

/// Runs the ATLAS HTTP/1.1 router over an owner-only Named Pipe (zero TCP sockets).
#[cfg(target_os = "windows")]
pub async fn serve_ipc_pipe<F>(
    pipe_name: &str,
    state: std::sync::Arc<super::AppState>,
    shutdown: F,
) -> Result<(), String>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    win_pipe_server::serve_ipc_pipe(pipe_name, state, shutdown).await
}

#[cfg(not(target_os = "windows"))]
pub async fn serve_ipc_pipe<F>(
    _pipe_name: &str,
    _state: std::sync::Arc<super::AppState>,
    _shutdown: F,
) -> Result<(), String>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    Err("Named Pipe IPC server mode is only supported on Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::ipc_dacl::validate_atlas_pipe_name;

    #[test]
    fn default_ipc_pipe_name_is_valid_atlas_pipe() {
        let name = default_ipc_pipe_name();
        validate_atlas_pipe_name(&name).expect("valid default IPC pipe name");
        assert!(name.starts_with(r"\\.\pipe\atlas-ipc-"));
    }

    #[cfg(target_os = "windows")]
    #[tokio::test]
    async fn named_pipe_serves_health_and_overview_without_tcp() {
        use std::io::{Read, Write};

        let dir = std::env::temp_dir().join(format!(
            "atlas_ipc_pipe_test_{}_{}",
            std::process::id(),
            crate::journal::new_item_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        // Port 80 lets `Host: localhost` pass `middleware::is_allowed_host` without any TCP bind.
        let state = super::super::AppState::new_for_test("127.0.0.1".to_string(), 80, dir.clone());
        let token = state.session_token.clone();
        let pipe_name = format!(r"\\.\pipe\atlas-ipc-test-{}", std::process::id());
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();

        let srv_pipe = pipe_name.clone();
        let srv_task = tokio::spawn(async move {
            serve_ipc_pipe(&srv_pipe, state, async move {
                let _ = rx.await;
            })
            .await
        });

        // Wait briefly for the first pipe instance to be armed.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let p1 = pipe_name.clone();
        let health_resp = tokio::task::spawn_blocking(move || {
            let mut f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&p1)
                .expect("open ipc pipe");
            f.write_all(
                b"GET /api/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
            let mut out = String::new();
            f.read_to_string(&mut out).unwrap();
            out
        })
        .await
        .unwrap();
        assert!(health_resp.contains("200 OK"), "health resp: {health_resp}");
        assert!(
            health_resp.contains("\"status\":\"ok\""),
            "health body: {health_resp}"
        );

        let p2 = pipe_name.clone();
        let overview_resp = tokio::task::spawn_blocking(move || {
            let mut f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&p2)
                .expect("open ipc pipe for overview");
            let req = format!(
                "GET /api/overview HTTP/1.1\r\nHost: localhost\r\nX-Atlas-Token: {token}\r\nConnection: close\r\n\r\n"
            );
            f.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            f.read_to_string(&mut out).unwrap();
            out
        })
        .await
        .unwrap();
        assert!(
            overview_resp.contains("200 OK"),
            "overview resp: {overview_resp}"
        );

        let _ = tx.send(());
        let _ = srv_task.await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
