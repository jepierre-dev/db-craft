use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};

use dbcraft_core::SshError;
use russh::client::{Handle, Msg};
use russh::ChannelStream;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::tunnel::Client;

/// Connection to the destination, seen from the SSH server. Dropping it closes it; dropping
/// the tunnel it came from cuts it.
pub struct SshStream {
    /// `None` only while being dropped.
    channel: Option<ChannelStream<Msg>>,
    session: Arc<Handle<Client>>,
    runtime: tokio::runtime::Handle,
}

impl Drop for SshStream {
    fn drop(&mut self) {
        // The channel spawns a task to say goodbye, which would panic outside the runtime.
        let _context = self.runtime.enter();
        self.channel.take();
    }
}

impl SshStream {
    pub(crate) fn new(channel: ChannelStream<Msg>, session: Arc<Handle<Client>>) -> Self {
        Self {
            channel: Some(channel),
            session,
            runtime: tokio::runtime::Handle::current(),
        }
    }

    fn channel(&mut self) -> io::Result<Pin<&mut ChannelStream<Msg>>> {
        self.channel.as_mut().map(Pin::new).ok_or_else(lost)
    }
}

impl AsyncRead for SshStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let (before, room) = (buf.filled().len(), buf.remaining());
        ready!(self.channel()?.poll_read(cx, buf))?;
        // The end of the data must not be confused with losing the SSH session half-way.
        if room > 0 && buf.filled().len() == before && self.session.is_closed() {
            return Poll::Ready(Err(lost()));
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for SshStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.session.is_closed() {
            return Poll::Ready(Err(lost()));
        }
        self.channel()?.poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.channel()?.poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.channel()?.poll_shutdown(cx)
    }
}

fn lost() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionReset, SshError::ConnectionLost)
}
