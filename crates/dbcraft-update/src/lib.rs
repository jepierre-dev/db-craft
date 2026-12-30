//! Finds newer versions of DB Craft on GitHub and replaces the installed programs.
//!
//! Nothing is installed without a signature made with a key that is inside this program. See
//! `docs/design/SELF_UPDATE.md`.

mod archive;
mod error;
mod folder;
mod http;
mod installation;
mod note;
mod platform;
mod programs;
mod releases;
mod signature;
#[cfg(feature = "trial")]
pub mod trial;
mod updater;

pub use error::UpdateError;
pub use installation::{Installation, Obstacle};
pub use platform::Platform;
pub use releases::Release;
pub use semver::Version;
pub use signature::{PublicKey, RELEASE_KEYS};
pub use tokio::sync::watch;
pub use updater::{Cancel, Outcome, Source, Stage, Updater, Way};

/// Where versions are published, for people.
pub const RELEASES_PAGE: &str = "https://github.com/jepierre-dev/db-craft/releases";
