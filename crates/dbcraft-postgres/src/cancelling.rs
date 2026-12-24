//! Requests to cancel, which PostgreSQL only takes on another connection. They say nothing about
//! which statement they are for: the server stops whatever the session is running when they get
//! there. So nothing else may start in a session until every request it had has arrived.
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use dbcraft_core::{CancelHandle, DbError};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::watch;
use tokio_postgres::{CancelToken, Client, Error};

use crate::route::Route;

/// Each request has its own limit, so waiting for them takes little longer than that.
const MARGIN: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub(crate) struct PostgresCancelHandle {
    token: CancelToken,
    /// Cancelling opens another connection, which must go the same way as the first one.
    route: Route,
    requests: Requests,
}

/// Whoever cancels never waits for the session: it may be the one who has to keep it going.
#[derive(Clone, Default)]
struct Requests(Arc<watch::Sender<State>>);

#[derive(Default)]
struct State {
    on_their_way: usize,
    /// Since the operation began.
    were_any: bool,
    /// While it lasts nothing is sent to the server.
    is_quiet: bool,
    /// Somebody asked meanwhile, since the operation began.
    was_held: bool,
    /// Nobody knows what became of a request: it may still stop anything that runs here.
    is_in_doubt: bool,
}

impl PostgresCancelHandle {
    pub(crate) fn new(client: &Client, route: Route) -> Self {
        Self {
            token: client.cancel_token(),
            route,
            requests: Requests::default(),
        }
    }

    /// To be called before anything else by each operation: what was asked for the previous one
    /// has nothing to do with it. Returns whether the session can still be used.
    pub(crate) async fn begin(&self) -> bool {
        self.requests.0.send_modify(|state| state.was_held = false);
        let limit = self.limit();
        let begin = |state: &mut State| {
            let can_go_on = state.on_their_way == 0 || state.is_in_doubt;
            if can_go_on {
                state.were_any = false;
            }
            can_go_on
        };
        self.requests.wait(limit, begin).await;
        !self.requests.0.borrow().is_in_doubt
    }

    /// Waits for the requests that are on their way and holds back the next ones, so that nothing
    /// stops what is sent while it lasts.
    pub(crate) async fn quiet(&self) -> Quiet<'_> {
        let quiet = |state: &mut State| {
            let can_go_on = (state.on_their_way == 0 && !state.is_quiet) || state.is_in_doubt;
            state.is_quiet |= can_go_on;
            can_go_on
        };
        self.requests.wait(self.limit(), quiet).await;
        Quiet(&self.requests)
    }

    /// Runs what ends or undoes something, which no request was meant for.
    pub(crate) async fn undisturbed(&self, client: &Client, sql: &str) -> Result<(), Error> {
        let _quiet = self.quiet().await;
        client.batch_execute(sql).await
    }

    /// Ends a transaction that is not of the user, whatever happens.
    pub(crate) async fn commit_own(&self, client: &Client) -> Result<(), Error> {
        let _quiet = self.quiet().await;
        let result = client.batch_execute("COMMIT").await;
        if result.is_err() {
            // Somebody else may have cancelled it, and then it is still open.
            let _ = client.batch_execute("ROLLBACK").await;
        }
        result
    }

    /// Asks the server and waits until no request can arrive any more. Returns whether that is
    /// certain. If not, nothing else may be sent in this session. For whoever is the only one that
    /// asks, and does it with no operation of its own in course.
    pub(crate) async fn cancel_and_settle(&self) -> bool {
        // If it could not even be handed over it will not arrive, and that is certain too.
        let _ = self.cancel().await;
        self.begin().await && self.route.tells_when_it_arrives()
    }

    /// Whether somebody asked to stop the operation when nothing could be stopped.
    pub(crate) fn was_held(&self) -> bool {
        self.requests.0.borrow().was_held
    }

    fn limit(&self) -> Duration {
        self.route.timeout() + MARGIN
    }
}

impl Requests {
    /// Tries `step` each time that something changes, until it says that it is done. If it takes
    /// too long there is something in doubt, and with that every step goes on.
    async fn wait(&self, limit: Duration, mut step: impl FnMut(&mut State) -> bool) {
        let mut changes = self.0.subscribe();
        let waiting = async {
            while !self.0.send_if_modified(&mut step) {
                // It cannot fail: the sender is here.
                let _ = changes.changed().await;
            }
        };
        if tokio::time::timeout(limit, waiting).await.is_err() {
            self.0.send_modify(|state| {
                state.is_in_doubt = true;
                step(state);
            });
        }
    }

    /// `None` if it has to be held back.
    fn send(&self) -> Option<OnItsWay> {
        let mut is_held = false;
        self.0.send_modify(|state| {
            is_held = state.is_quiet;
            match is_held {
                true => state.was_held = true,
                false => {
                    state.on_their_way += 1;
                    state.were_any = true;
                }
            }
        });
        (!is_held).then(|| OnItsWay {
            requests: self.clone(),
            may_arrive: false,
        })
    }
}

/// Lasts for as long as `quiet` does.
pub(crate) struct Quiet<'a>(&'a Requests);

impl Quiet<'_> {
    /// Whether there was any request since the operation began.
    pub(crate) fn after_any(&self) -> bool {
        self.0 .0.borrow().were_any
    }
}

impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        self.0 .0.send_modify(|state| state.is_quiet = false);
    }
}

/// It counts until it goes away, also if its task is dropped halfway.
struct OnItsWay {
    requests: Requests,
    /// It was handed over, and nobody has said yet that it arrived.
    may_arrive: bool,
}

impl Drop for OnItsWay {
    fn drop(&mut self) {
        self.requests.0.send_modify(|state| {
            state.on_their_way -= 1;
            state.is_in_doubt |= self.may_arrive;
        });
    }
}

#[async_trait]
impl CancelHandle for PostgresCancelHandle {
    async fn cancel(&self) -> Result<(), DbError> {
        let Some(request) = self.requests.send() else {
            return Ok(());
        };
        let (route, token) = (self.route.clone(), self.token.clone());
        // On its own: whoever asked may stop waiting, and that does not bring the request back.
        let sending = tokio::spawn(async move {
            // All of it, and not only the field: it has to last as long as this.
            let mut request = request;
            route.cancel(&token, &mut request.may_arrive).await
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

#[cfg(test)]
mod tests;
