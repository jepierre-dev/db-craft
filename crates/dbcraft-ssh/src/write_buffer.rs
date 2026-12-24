use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::task::{ready, Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// A server lets each stream send about 2 MiB before it has to answer, so this is only reached
/// with several streams uploading at once.
const CAPACITY: usize = 8 * 1024 * 1024;

/// Lets the SSH session go on reading while the network is still taking what it wrote.
///
/// `russh` does not read while it writes. If the server does the same and both have a lot to
/// send, each waits for the other forever. What does not fit in the network waits here instead.
pub(crate) struct WriteBuffer<S> {
    inner: S,
    waiting: VecDeque<u8>,
}

impl<S: AsyncWrite + Unpin> WriteBuffer<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            waiting: VecDeque::new(),
        }
    }

    /// Ready once nothing is waiting.
    fn poll_drain(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while !self.waiting.is_empty() {
            let (next, _) = self.waiting.as_slices();
            let written = ready!(Pin::new(&mut self.inner).poll_write(cx, next))?;
            if written == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.waiting.drain(..written);
        }
        // Also gives back the memory a large upload needed.
        self.waiting = VecDeque::new();
        Poll::Ready(Ok(()))
    }

    /// Like `poll_drain`, but only waits when there is no room left.
    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.poll_drain(cx) {
            Poll::Pending if self.waiting.len() < CAPACITY => Poll::Ready(Ok(())),
            other => other,
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for WriteBuffer<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        // The session is always reading, so this is what keeps the waiting data moving.
        if let Poll::Ready(result) = self.poll_drain(cx) {
            result?;
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for WriteBuffer<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        ready!(self.poll_room(cx))?;
        if self.waiting.is_empty() {
            if let Poll::Ready(result) = Pin::new(&mut self.inner).poll_write(cx, buf) {
                return Poll::Ready(result);
            }
        }
        self.waiting.extend(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.poll_room(cx))?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.poll_drain(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
