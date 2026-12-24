//! Requests to cancel, which PostgreSQL only takes on another connection. They say nothing about
//! which statement they are for: the server stops whatever the session is running when they get
//! there. So nothing else may start in a session until every request it had has arrived.
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{ready, Context, Poll};

use async_trait::async_trait;
use dbcraft_core::{CancelHandle, DbError};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::RwLock;
use tokio_postgres::{CancelToken, Client};

use crate::route::Route;

#[derive(Clone)]
pub(crate) struct PostgresCancelHandle {
    token: CancelToken,
    /// Cancelling opens another connection, which must go the same way as the first one.
    route: Route,
    requests: Arc<Requests>,
}

/// Each request that is on its way shares the lock.
#[derive(Default)]
struct Requests {
    on_their_way: Arc<RwLock<()>>,
    /// Since the last time that somebody asked.
    were_any: AtomicBool,
}

impl PostgresCancelHandle {
    pub(crate) fn new(client: &Client, route: Route) -> Self {
        Self {
            token: client.cancel_token(),
            route,
            requests: Arc::default(),
        }
    }

    /// Waits until what is sent next is safe from the requests made so far. Tells whether there
    /// has been any since the last time.
    pub(crate) async fn settled(&self) -> bool {
        drop(self.requests.on_their_way.write().await);
        self.requests.were_any.swap(false, Ordering::SeqCst)
    }

    /// Whether it is certain that the server has already dealt with the request. If not, it may
    /// still arrive at any moment, and nothing else should be sent in this session.
    pub(crate) async fn cancel_and_know(&self) -> bool {
        self.cancel().await.is_ok() && self.route.tells_when_it_arrives()
    }
}

#[async_trait]
impl CancelHandle for PostgresCancelHandle {
    async fn cancel(&self) -> Result<(), DbError> {
        let on_its_way = Arc::clone(&self.requests.on_their_way).read_owned().await;
        self.requests.were_any.store(true, Ordering::SeqCst);
        let (route, token) = (self.route.clone(), self.token.clone());
        // On its own: whoever asked may stop waiting, and that does not bring the request back.
        let sending = tokio::spawn(async move {
            let result = route.cancel(&token).await;
            drop(on_its_way);
            result
        });
        let result = sending.await;
        result.unwrap_or_else(|error| Err(DbError::Internal(error.to_string())))
    }
}

/// Closing it also waits for the other end to do the same. PostgreSQL does it once it has
/// signalled the session, and that is its only answer to a request to cancel.
pub(crate) struct UntilClosed<S>(pub S);

impl<S: AsyncRead + Unpin> AsyncRead for UntilClosed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for UntilClosed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // First the other end: something in between, such as a forwarded port, may take a
        // half-closed connection as finished and close it before the server has read anything.
        loop {
            let mut ignored = [0; 256];
            let mut ignored = ReadBuf::new(&mut ignored);
            // A connection that is reset is closed as well.
            let result = ready!(Pin::new(&mut self.0).poll_read(cx, &mut ignored));
            if result.is_err() || ignored.filled().is_empty() {
                break;
            }
        }
        // It may be gone altogether by now, which is fine.
        let _ = ready!(Pin::new(&mut self.0).poll_shutdown(cx));
        Poll::Ready(Ok(()))
    }
}
