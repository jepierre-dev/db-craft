use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{oneshot, watch};

/// Cuts the connection when dropped, even if the other end stopped answering. Needed because
/// the SSH session runs in its own task, which outlives a cancelled or abandoned connection.
pub(crate) struct KillSwitch {
    kill: Mutex<Option<oneshot::Sender<()>>>,
    ended: watch::Receiver<()>,
}

impl KillSwitch {
    pub fn wrap<S>(inner: S) -> (Self, Killable<S>) {
        let (kill, killed) = oneshot::channel();
        let (alive, ended) = watch::channel(());
        let switch = Self {
            kill: Mutex::new(Some(kill)),
            ended,
        };
        let stream = Killable {
            inner,
            killed: Some(killed),
            _alive: alive,
        };
        (switch, stream)
    }

    pub fn trigger(&self) {
        self.kill
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    /// Resolves once the session has let go of the connection.
    pub async fn ended(&self) {
        // No value is ever sent, so this only returns when the sender is dropped.
        let _ = self.ended.clone().changed().await;
    }
}

pub(crate) struct Killable<S> {
    inner: S,
    /// `None` once killed: a finished receiver must not be polled again.
    killed: Option<oneshot::Receiver<()>>,
    _alive: watch::Sender<()>,
}

impl<S> Killable<S> {
    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if let Some(killed) = &mut self.killed {
            if Pin::new(killed).poll(cx).is_pending() {
                return Ok(());
            }
            self.killed = None;
        }
        Err(io::ErrorKind::ConnectionAborted.into())
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Killable<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Killable<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
