use dbcraft_update::{Release, Way};

/// The «Actualizaciones» dialog, and what is known about newer versions.
#[derive(Default)]
pub struct UpdatesState {
    pub open: bool,
    /// Look for them once a day without being asked.
    pub automatic: bool,
    /// The user is being told, before the first time, that it is going to look for them.
    pub notice: bool,
    /// A version that the user does not want to hear about.
    pub skipped: Option<String>,
    pub found: Option<Found>,
    /// The newer version of the last check, which may have been in another window or before opening
    /// this one. Only to say that there is one: to install it, it has to be found again.
    pub remembered: Option<String>,
    pub step: UpdateStep,
    /// `dbcraft-mcp` was replaced too, and may still be running for others.
    pub server_replaced: bool,
}

pub struct Found {
    pub release: Release,
    pub way: Way,
    /// The notes of the release, as they are shown.
    pub notes: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum UpdateStep {
    #[default]
    Idle,
    Checking,
    CheckFailed(String),
    UpToDate,
    /// There is a newer version, in `found`.
    Offer,
    Downloading {
        done: u64,
        total: Option<u64>,
    },
    /// Checking what was downloaded: nothing has changed yet.
    Trying,
    /// Replacing the programs: it can no longer be cancelled.
    Installing,
    /// The new version is in its place and will be the one that opens next time.
    Ready,
    /// To install what is in `found`.
    Failed(String),
}

impl UpdatesState {
    /// Whether there is something that the user may want to see.
    pub fn has_news(&self) -> bool {
        match self.step {
            UpdateStep::Ready => true,
            _ => {
                let found = self.found.as_ref();
                found.is_some_and(|found| !self.is_skipped(&found.release))
                    || self.remembered.is_some() && self.remembered != self.skipped
            }
        }
    }

    /// What there is to show when nothing is going on.
    pub fn rest(&mut self) {
        self.step = match self.found {
            Some(_) => UpdateStep::Offer,
            None => UpdateStep::Idle,
        };
    }

    pub fn is_skipped(&self, release: &Release) -> bool {
        self.skipped.as_deref() == Some(release.version.to_string().as_str())
    }

    /// Whether something is going on, and so nothing else can start.
    pub fn is_busy(&self) -> bool {
        matches!(
            self.step,
            UpdateStep::Checking
                | UpdateStep::Downloading { .. }
                | UpdateStep::Trying
                | UpdateStep::Installing
        )
    }
}

/// Markdown of a release as plain text. Links lose their address: the notes are not signed.
pub fn plain_notes(markdown: &str) -> String {
    let mut text = String::new();
    for line in markdown.lines() {
        let line = line.trim_start_matches(['>', ' ']).trim_end();
        // «[!IMPORTANT]» only gives a color to what follows.
        if line.starts_with("[!") && line.ends_with(']') {
            continue;
        }
        let line = match line.strip_prefix(['-', '*']) {
            Some(item) if item.starts_with(' ') => format!("•{item}"),
            _ => line.trim_start_matches('#').trim_start().to_string(),
        };
        text += &without_links(&line.replace("**", "").replace('`', ""));
        text.push('\n');
    }
    text.trim().to_string()
}

fn without_links(line: &str) -> String {
    let (mut text, mut rest) = (String::new(), line);
    while let Some((before, link)) = rest.split_once('[') {
        let parts = link.split_once("](").and_then(|(label, after)| {
            let (_, after) = after.split_once(')')?;
            Some((label, after))
        });
        let Some((label, after)) = parts else {
            break;
        };
        text += before;
        text += label;
        rest = after;
    }
    text + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_read_without_their_marks() {
        let notes = "> [!IMPORTANT]\n> **Update** from [0.3.0](https://x.y/z).\n\n## Added\n\n\
                     - One `thing`\n* Two [a](b) and [c](d)\n- 2 * 3 [no link] -x\n";
        assert_eq!(
            plain_notes(notes),
            "Update from 0.3.0.\n\nAdded\n\n• One thing\n• Two a and c\n• 2 * 3 [no link] -x"
        );
        assert_eq!(plain_notes(""), "");
        assert_eq!(plain_notes("[a](b"), "[a](b");
    }
}
