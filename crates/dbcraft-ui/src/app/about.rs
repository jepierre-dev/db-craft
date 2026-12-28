//! «Acerca de DB Craft» and the links in it. The app itself asks nothing to the network.

use std::sync::mpsc::channel;
use std::sync::Arc;

use crate::app::DbCraftApp;
use crate::state::about::{AboutState, Browser, Link};

impl DbCraftApp {
    /// Without it no link can be opened.
    pub fn with_browser(mut self, browser: Browser) -> Self {
        self.browser = browser;
        self
    }

    pub(crate) fn open_about(&mut self) {
        self.about = AboutState {
            open: true,
            ..AboutState::default()
        };
    }

    /// The same window, at the support link. Nothing is opened until the user presses it.
    pub(crate) fn open_support(&mut self) {
        self.open_about();
        self.about.at_support = true;
    }

    pub(crate) fn follow_link(&mut self, link: Link) {
        if self.about.opening.is_some() {
            return;
        }
        self.about.failed = None;
        self.about.copied = false;
        let (tell, answer) = channel();
        let (browser, ctx) = (Arc::clone(&self.browser), self.ctx.clone());
        // Starting another program can take a while, and on Linux it may wait for it to end.
        let thread = std::thread::Builder::new().name("browser".to_string());
        let started = thread.spawn(move || {
            let opened = browser(link.address());
            // The window may have been closed.
            let _ = tell.send(opened);
            ctx.request_repaint();
        });
        if let Err(err) = started {
            tracing::warn!("could not start the thread for the browser: {err}");
            self.ctx.request_repaint();
        }
        // Without a thread there is nobody to answer, and that counts as a failure.
        self.about.opening = Some((link, answer));
    }

    /// For when the browser could not be opened.
    pub(crate) fn copy_link(&mut self, link: Link) {
        self.ctx.copy_text(link.address().to_string());
        self.about.copied = true;
    }
}
