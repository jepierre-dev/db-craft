//! «Acerca de DB Craft»: where its links lead, and what happened to the last one pressed.

use std::io;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

/// Where the user can support the project. Only the browser goes there, and only when the user
/// presses the link. It stays in this crate, on which the server for AI agents does not depend.
const SUPPORT_PAGE: &str = "https://www.paypal.com/donate/?hosted_button_id=K23B7JMD7YH8U";
const REPOSITORY: &str = "https://github.com/jepierre-dev/db-craft";
/// Lets the user choose, and sends vulnerabilities to the private form.
const REPORT_PAGE: &str = "https://github.com/jepierre-dev/db-craft/issues/new/choose";

/// Opens an address in the browser of the user. It may take a while.
pub type Browser = Arc<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Repository,
    Report,
    Support,
}

impl Link {
    pub fn address(self) -> &'static str {
        match self {
            Self::Repository => REPOSITORY,
            Self::Report => REPORT_PAGE,
            Self::Support => SUPPORT_PAGE,
        }
    }
}

#[derive(Default)]
pub struct AboutState {
    pub open: bool,
    /// The user has asked for the support link: it gets the keyboard when the window appears.
    pub at_support: bool,
    /// What is being opened, with the answer once there is one.
    pub opening: Option<(Link, Receiver<io::Result<()>>)>,
    /// The browser could not be opened for it.
    pub failed: Option<Link>,
    pub copied: bool,
}

impl AboutState {
    /// Takes the answer of the browser, if it has arrived.
    pub fn attend(&mut self) {
        let Some((link, answer)) = &self.opening else {
            return;
        };
        let opened = match answer.try_recv() {
            Ok(Ok(())) => true,
            Ok(Err(err)) => {
                tracing::warn!("could not open the browser: {err}");
                false
            }
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => false,
        };
        self.failed = (!opened).then_some(*link);
        self.opening = None;
    }
}
