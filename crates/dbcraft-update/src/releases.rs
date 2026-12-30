use semver::Version;
use serde::Deserialize;

use crate::RELEASES_PAGE;

const MAX_NOTES: usize = 20_000;

/// A version that can be offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// Markdown written by whoever published it. Not signed: only to be shown as text.
    pub notes: String,
}

impl Release {
    pub fn page(&self) -> String {
        format!("{RELEASES_PAGE}/tag/v{}", self.version)
    }
}

/// What the API of GitHub says of each one. The rest is ignored, also its mark of pre-release,
/// which finished versions have had too. The version is what tells.
#[derive(Deserialize)]
pub(crate) struct Published {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    body: Option<String>,
}

/// The highest version after `current`, if there is one.
pub(crate) fn newest(published: Vec<Published>, current: &Version) -> Option<Release> {
    let public = published.into_iter().filter(|p| !p.draft);
    let versions = public.filter_map(|p| Some((version_of(&p.tag_name)?, p.body)));
    let newer = versions.filter(|(version, _)| version > current);
    let (version, notes) = newer.max_by(|a, b| a.0.cmp(&b.0))?;
    let mut notes = notes.unwrap_or_default();
    if let Some((end, _)) = notes.char_indices().nth(MAX_NOTES) {
        notes.truncate(end);
        notes.push('…');
    }
    Some(Release { version, notes })
}

fn version_of(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix('v')?).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn newest_of(json: &str, current: &str) -> Option<String> {
        let published = serde_json::from_str(json).unwrap();
        let current = Version::parse(current).unwrap();
        newest(published, &current).map(|r| r.version.to_string())
    }

    #[test]
    fn offers_the_highest_version_and_only_if_it_is_newer() {
        let json = r#"[{"tag_name":"v0.9.0","body":null},{"tag_name":"v0.10.1","assets":[]},
                       {"tag_name":"v0.10.0"},{"tag_name":"v0.4.0"}]"#;
        assert_eq!(newest_of(json, "0.4.0").as_deref(), Some("0.10.1"));
        assert_eq!(newest_of(json, "0.10.1"), None);
        assert_eq!(newest_of(json, "1.0.0"), None);
        // Somebody trying a version before it comes out.
        assert_eq!(newest_of(json, "0.10.1-rc.1").as_deref(), Some("0.10.1"));
        assert_eq!(newest_of("[]", "0.1.0"), None);
    }

    #[test]
    fn a_plain_version_counts_with_and_without_the_mark_of_pre_release() {
        let json = r#"[{"tag_name":"v0.3.2","draft":false,"prerelease":true},
                       {"tag_name":"v0.4.0-rc.1","draft":false,"prerelease":true},
                       {"tag_name":"v0.3.1","draft":false,"prerelease":true},
                       {"tag_name":"v0.1.0","draft":false,"prerelease":true}]"#;
        assert_eq!(newest_of(json, "0.1.0").as_deref(), Some("0.3.2"));
        assert_eq!(newest_of(json, "0.3.2"), None);
        // One by one, or not said at all, and a candidate that forgot it.
        let json = r#"[{"tag_name":"v0.6.0-rc.1","draft":false,"prerelease":false},
                       {"tag_name":"v0.5.0","draft":false,"prerelease":false},
                       {"tag_name":"v0.4.1","draft":false,"prerelease":true},
                       {"tag_name":"v0.4.0","draft":false}]"#;
        assert_eq!(newest_of(json, "0.4.0").as_deref(), Some("0.5.0"));
        let json = json
            .replace("false", "true")
            .replace(r#""draft":true"#, r#""draft":false"#);
        assert_eq!(newest_of(&json, "0.4.0").as_deref(), Some("0.5.0"));
        assert_eq!(newest_of(&json, "0.5.0"), None);
    }

    #[test]
    fn ignores_what_is_not_a_finished_release() {
        let json = r#"[{"tag_name":"v9.0.0","draft":true},{"tag_name":"v7.0.0-rc.1"},{"tag_name":"v6.0.0+x"},{"tag_name":"6.0.0"},
                       {"tag_name":"v5/../../evil"},{"tag_name":"nightly"},{"tag_name":"v5.0"}]"#;
        assert_eq!(newest_of(json, "0.1.0"), None);
    }

    #[test]
    fn long_notes_are_cut() {
        let published = vec![Published {
            tag_name: "v1.0.0".into(),
            draft: false,
            body: Some("ñ".repeat(MAX_NOTES * 2)),
        }];
        let release = newest(published, &Version::new(0, 1, 0)).unwrap();
        assert_eq!(release.notes.chars().count(), MAX_NOTES + 1);
        assert!(release.page().ends_with("/releases/tag/v1.0.0"));
    }
}
