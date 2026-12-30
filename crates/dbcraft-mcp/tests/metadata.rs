//! What Windows shows about the program. The same check that every package goes through, so that a
//! mistake is known before a release.
#![cfg(windows)]

use std::process::Command;

#[test]
fn says_what_it_is() {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.github/scripts/check-metadata.ps1"
    );
    let answer = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script])
        .args(["-Exe", env!("CARGO_BIN_EXE_dbcraft-mcp")])
        .args(["-Version", env!("CARGO_PKG_VERSION")])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&answer.stdout);
    assert!(answer.status.success(), "{said}");
}
