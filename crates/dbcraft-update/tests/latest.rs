//! Which release gets the mark of «latest», which is where the README and the page of the
//! repository lead.

#[test]
fn the_release_says_whether_it_is_the_latest() {
    let release = include_str!("../../../.github/workflows/release.yml");
    for needed in [
        "latest: ${{ steps.latest.outputs.latest }}",
        ".github/scripts/is-latest.sh \"$VERSION\"",
        "make_latest: ${{ needs.validate.outputs.latest }}",
        "--draft=false --latest=$LATEST",
        // Nothing of ours runs when a draft is published.
        "has been published since this draft was made",
    ] {
        assert!(release.contains(needed), "{needed}");
    }
}

/// Not on Windows, where `bash` may be the one of WSL.
#[cfg(unix)]
#[test]
fn only_the_highest_version_is_the_latest() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.github/scripts/is-latest.sh"
    );
    for (version, published, expected) in [
        ("0.5.1", "v0.6.0\nv0.5.0\n", "false"),
        ("0.5.9", "v0.5.10\n", "false"),
        ("0.10.0", "v0.9.9\nv0.2.0\n", "true"),
        ("0.6.0", "v0.6.0\nv0.5.9\n", "true"),
        ("0.5.0", "", "true"),
        ("0.5.0", "v0.4.0\nv0.6.0", "false"),
        ("0.5.0", "v0.4.0", "true"),
        ("0.5.0", "v0.9.0-rc.1\nnightly\n", "true"),
        ("0.7.0-rc.1", "v0.6.0\n", "false"),
        ("0.7.0-rc.1", "", "false"),
    ] {
        let mut bash = Command::new("bash");
        let bash = bash.args([script, version]).stdin(Stdio::piped());
        let mut child = bash.stdout(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(published.as_bytes()).unwrap();
        drop(input);
        let output = child.wait_with_output().unwrap();
        let answer = String::from_utf8(output.stdout).unwrap();
        assert_eq!(answer.trim(), expected, "{version} after {published:?}");
    }
}
