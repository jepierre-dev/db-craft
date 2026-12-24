use std::path::PathBuf;

use russh::keys::agent::client::AgentClient;
use russh::keys::agent::server::serve;
use russh::keys::PrivateKey;
use tokio::task::JoinHandle;

use super::TempDir;

/// SSH agent of the test, on its own pipe or socket.
pub struct TestAgent {
    pub socket: PathBuf,
    serving: JoinHandle<()>,
    _dir: TempDir,
}

impl Drop for TestAgent {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

impl TestAgent {
    pub async fn start(keys: &[PrivateKey]) -> Self {
        let dir = TempDir::new();
        let (socket, serving) = listen(&dir);
        #[cfg(windows)]
        let mut client = AgentClient::connect_named_pipe(&socket).await.unwrap();
        #[cfg(unix)]
        let mut client = AgentClient::connect_uds(&socket).await.unwrap();
        for key in keys {
            client.add_identity(key, &[]).await.unwrap();
        }
        Self {
            socket,
            serving,
            _dir: dir,
        }
    }
}

#[cfg(windows)]
fn listen(dir: &TempDir) -> (PathBuf, JoinHandle<()>) {
    use futures_util::stream;
    use tokio::net::windows::named_pipe::ServerOptions;

    let unique = dir.path().file_name().unwrap().to_str().unwrap();
    let name = format!(r"\\.\pipe\{unique}");
    let mut options = ServerOptions::new();
    let first = options.first_pipe_instance(true).create(&name).unwrap();
    let socket = PathBuf::from(&name);
    let clients = stream::unfold(first, move |pipe| {
        let name = name.clone();
        async move {
            pipe.connect().await.ok()?;
            let next = ServerOptions::new().create(&name).ok()?;
            Some((Ok(pipe), next))
        }
    });
    let serving = tokio::spawn(async move {
        let _ = serve(Box::pin(clients), ()).await;
    });
    (socket, serving)
}

#[cfg(unix)]
fn listen(dir: &TempDir) -> (PathBuf, JoinHandle<()>) {
    use futures_util::stream;

    let socket = dir.path().join("agent");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let clients = stream::unfold(listener, |listener| async move {
        let (client, _) = listener.accept().await.ok()?;
        Some((Ok(client), listener))
    });
    let serving = tokio::spawn(async move {
        let _ = serve(Box::pin(clients), ()).await;
    });
    (socket, serving)
}
