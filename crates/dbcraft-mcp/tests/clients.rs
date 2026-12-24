//! Always in temporary folders: never with the real settings of anyone.
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::Folder;
use dbcraft_mcp::clients::{
    entry_text, plan_register, plan_unregister, status, ClientConfigError, ClientKind, ClientPaths,
    ClientStatus, ServerEntry,
};
use serde_json::{json, Value};

fn entry() -> ServerEntry {
    let root = if cfg!(windows) { "C:\\" } else { "/" };
    ServerEntry {
        command: Path::new(root).join("DB Craft").join("dbcraft-mcp"),
        data_dir: None,
    }
}

fn write(paths: &ClientPaths, kind: ClientKind, text: &str) -> PathBuf {
    let file = paths.config_file(kind);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, text).unwrap();
    file
}

/// Registers over a text and returns the new one.
fn register(kind: ClientKind, text: &str) -> Result<String, ClientConfigError> {
    let folder = Folder::new();
    let paths = ClientPaths::under(&folder.0);
    write(&paths, kind, text);
    let change = plan_register(kind, &paths, &entry())?.unwrap();
    Ok(change.new_text().to_string())
}

#[test]
fn every_application_goes_through_the_whole_cycle() {
    for kind in ClientKind::ALL {
        let folder = Folder::new();
        let paths = ClientPaths::under(&folder.0);
        let state = |entry: &ServerEntry| status(kind, &paths, entry);
        let mut entry = entry();
        assert_eq!(state(&entry), ClientStatus::NotInstalled);
        // Calculating a change writes nothing.
        let change = plan_register(kind, &paths, &entry).unwrap().unwrap();
        assert!(change.creates_file());
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 0);

        let applied = change.apply().unwrap();
        assert_eq!(applied.backup(), None);
        assert_eq!(state(&entry), ClientStatus::Registered);
        assert!(plan_register(kind, &paths, &entry).unwrap().is_none());
        let file = paths.config_file(kind);
        let first = fs::read_to_string(&file).unwrap();

        entry.data_dir = Some(folder.0.join("datos"));
        assert_eq!(state(&entry), ClientStatus::Outdated);
        let change = plan_register(kind, &paths, &entry).unwrap().unwrap();
        let updated = change.apply().unwrap();
        assert_eq!(state(&entry), ClientStatus::Registered);
        let backup = updated.backup().unwrap().to_path_buf();
        assert_eq!(fs::read_to_string(&backup).unwrap(), first);
        updated.undo().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), first);
        assert!(!backup.exists());

        let removed = plan_unregister(kind, &paths).unwrap().unwrap();
        let removed = removed.apply().unwrap();
        assert_eq!(state(&entry), ClientStatus::NotRegistered);
        assert!(plan_unregister(kind, &paths).unwrap().is_none());
        removed.undo().unwrap();
        applied.undo().unwrap();
        assert!(!file.exists());
        // Not even temporary files are left.
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 0);
    }
}

#[test]
fn each_application_gets_its_own_format() {
    let command = entry().command.to_str().unwrap().to_string();
    let parsed = |kind| -> Value { serde_json::from_str(&register(kind, "").unwrap()).unwrap() };
    let stdio = json!({ "type": "stdio", "command": command, "args": [] });
    let mut vs_code = stdio.clone();
    vs_code["tools"] = json!(["*"]);
    for (kind, expected) in [
        (ClientKind::ClaudeCode, stdio.clone()),
        (ClientKind::Cursor, stdio),
        (
            ClientKind::ClaudeDesktop,
            json!({ "command": command, "args": [] }),
        ),
        (ClientKind::VsCode, vs_code),
        (
            ClientKind::Antigravity,
            json!({ "command": command, "args": [] }),
        ),
        (
            ClientKind::GeminiCli,
            json!({ "command": command, "args": [] }),
        ),
    ] {
        assert_eq!(
            parsed(kind),
            json!({ "mcpServers": { "dbcraft": expected } })
        );
    }
    let codex = register(ClientKind::Codex, "").unwrap();
    assert!(
        codex.starts_with("[mcp_servers.dbcraft]\ncommand = "),
        "{codex}"
    );
}

#[test]
fn json_keeps_everything_else_as_it_was() {
    let kind = ClientKind::Cursor;
    // Commas, comments, tabs, Windows line ends, a mark at the start and strange numbers.
    let commented = "\u{feff}// mío\r\n{\r\n\t\"z\": 1.50, // nota\r\n\t\"mcpServers\": {\r\n\
        \t\t\"otro\": {\"command\": \"x\", \"env\": {\"KEY\": \"abc\"}} /* fin */ // cola\r\n\
        \t},\r\n\t\"a\": 12345678901234567890,\r\n}\r\n";
    for text in [
        commented,
        "{}",
        "{ }",
        "{\n}\n",
        "{\n  // solo un comentario\n}\n",
        "{\"a\":1}",
        "{\"mcpServers\":{}}",
        "{\n    \"mcpServers\": {},\n    \"b\": [1, 2]\n}",
        "{\n  \"mcpServers\": {\n    \"otro\": {},\n  },\n}",
        "{\"mcpServers\": {\"otro\": {}}}",
    ] {
        let folder = Folder::new();
        let paths = ClientPaths::under(&folder.0);
        let file = write(&paths, kind, text);
        let change = plan_register(kind, &paths, &entry()).unwrap().unwrap();
        change.apply().unwrap();
        assert_eq!(status(kind, &paths, &entry()), ClientStatus::Registered);
        let registered = fs::read_to_string(&file).unwrap();
        // Everything that was there is still there and in the same order.
        let mut rest = registered.as_str();
        for word in text.split(['{', '}', ',', '\n', '\r']) {
            let at = rest
                .find(word)
                .unwrap_or_else(|| panic!("{word:?} in {registered}"));
            rest = &rest[at + word.len()..];
        }
        if text == commented {
            assert_eq!(
                registered.matches('\n').count(),
                registered.matches("\r\n").count()
            );
            assert!(
                registered.contains("\r\n\t\t\"dbcraft\": {\r\n\t\t\t\""),
                "{registered}"
            );
        }
        // With its section already there, removing the server gives back the original.
        if text.contains("otro") {
            plan_unregister(kind, &paths)
                .unwrap()
                .unwrap()
                .apply()
                .unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
    }
}

#[test]
fn updating_keeps_what_the_user_added_to_the_entry() {
    let kind = ClientKind::VsCode;
    let old = r#"{"mcpServers": {"dbcraft": {"type": "stdio", "command": "viejo",
        "tools": ["list_connections"], "env": {"OTRA": "1", "DBCRAFT_DATA_DIR": "x"}}, "b": {}}}"#;
    let new: Value = serde_json::from_str(&register(kind, old).unwrap()).unwrap();
    let server = &new["mcpServers"]["dbcraft"];
    assert_eq!(server["tools"], json!(["list_connections"]));
    assert_eq!(server["env"], json!({ "OTRA": "1" }));
    assert_eq!(server["command"], entry().command.to_str().unwrap());

    let old = "[mcp_servers.dbcraft]\ncommand = \"viejo\"\n# no tocar\nenabled = false\n";
    let new = register(ClientKind::Codex, old).unwrap();
    assert!(new.contains("# no tocar\nenabled = false") && !new.contains("viejo"));
}

#[test]
fn toml_keeps_everything_else_as_it_was() {
    let kind = ClientKind::Codex;
    let unix = "# mío\nmodel = \"x\" # nota\n\n[mcp_servers.otro]\ncommand = 'y'\n\n\
        [mcp_servers.otro.env]\nKEY = \"abc\"\n\n# final\n";
    for text in [
        unix.to_string(),
        unix.replace('\n', "\r\n"),
        "mcp_servers = { otro = { command = \"y\" } }\n".to_string(),
        "mcp_servers.otro.command = \"y\"\n[a]\nb = 1\n".to_string(),
    ] {
        let folder = Folder::new();
        let paths = ClientPaths::under(&folder.0);
        let file = write(&paths, kind, &text);
        let change = plan_register(kind, &paths, &entry()).unwrap().unwrap();
        change.apply().unwrap();
        assert_eq!(status(kind, &paths, &entry()), ClientStatus::Registered);
        let registered = fs::read_to_string(&file).unwrap();
        for line in text
            .lines()
            .filter(|line| !line.starts_with("mcp_servers = "))
        {
            assert!(
                registered.lines().any(|l| l == line),
                "{line} in {registered}"
            );
        }
        let change = plan_unregister(kind, &paths).unwrap().unwrap();
        change.apply().unwrap();
        let left = fs::read_to_string(&file).unwrap();
        assert_eq!(left.replace(' ', ""), text.replace(' ', ""));
    }
}

#[test]
fn a_file_that_is_not_understood_is_never_touched() {
    let json = ClientKind::ClaudeDesktop;
    let toml = ClientKind::Codex;
    for (kind, bytes) in [
        (json, &b"{\"mcpServers\": {"[..]),
        (json, b"[]"),
        (json, b"{\"mcpServers\": []}"),
        (json, b"{\"mcpServers\": null}"),
        (json, b"{\"a\": 1, \"a\": 2}"),
        (json, b"{\"clave\": \"\xff\"}"),
        (toml, b"clave = "),
        (toml, b"mcp_servers = 1"),
        (toml, b"mcp_servers = [{ a = 1 }]"),
    ] {
        let folder = Folder::new();
        let paths = ClientPaths::under(&folder.0);
        let file = write(&paths, kind, "");
        fs::write(&file, bytes).unwrap();
        let text = String::from_utf8_lossy(bytes);
        let error = plan_register(kind, &paths, &entry()).unwrap_err();
        assert!(!error.to_string().contains("clave"), "{error}");
        let state = status(kind, &paths, &entry());
        assert!(
            matches!(state, ClientStatus::Unreadable(_)),
            "{text}: {state:?}"
        );
        assert_eq!(fs::read(&file).unwrap(), bytes);
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }
    let relative = ServerEntry {
        command: "dbcraft-mcp".into(),
        data_dir: None,
    };
    let paths = ClientPaths::under(Folder::new().0.clone());
    assert!(plan_register(json, &paths, &relative).is_err());
}

/// The text shown to the user is exactly what a new file gets, and an existing entry gains
/// nothing that is not in it.
#[test]
fn what_is_shown_is_what_is_written() {
    let mut entry = entry();
    for data_dir in [None, Some(entry.command.with_file_name("datos"))] {
        entry.data_dir = data_dir;
        for kind in ClientKind::ALL {
            let folder = Folder::new();
            let paths = ClientPaths::under(&folder.0);
            let change = plan_register(kind, &paths, &entry).unwrap().unwrap();
            let shown = entry_text(kind, &entry, false).unwrap();
            assert_eq!(change.new_text().trim(), shown);
            assert!(shown.contains("dbcraft-mcp"));

            let (old, secret) = match kind {
                ClientKind::Codex => ("[mcp_servers.dbcraft]\nnota = \"clave\"\n", "clave"),
                _ => (
                    r#"{"mcpServers":{"dbcraft":{"nota":"clave"},"b":{}}}"#,
                    "clave",
                ),
            };
            write(&paths, kind, old);
            let change = plan_register(kind, &paths, &entry).unwrap().unwrap();
            let shown = entry_text(kind, &entry, true).unwrap();
            assert!(!shown.contains(secret));
            for word in shown.split_whitespace() {
                assert!(
                    change.new_text().contains(word.trim_end_matches(',')),
                    "{word}"
                );
            }
        }
    }
}

#[test]
fn without_a_server_to_compare_the_rest_is_still_known() {
    let folder = Folder::new();
    let paths = ClientPaths::under(&folder.0);
    let kind = ClientKind::Cursor;
    assert_eq!(status(kind, &paths, None), ClientStatus::NotInstalled);
    write(&paths, kind, "{}");
    assert_eq!(status(kind, &paths, None), ClientStatus::NotRegistered);
    let other = ServerEntry {
        command: entry().command.with_file_name("otro"),
        data_dir: None,
    };
    let change = plan_register(kind, &paths, &other).unwrap().unwrap();
    change.apply().unwrap();
    assert_eq!(status(kind, &paths, None), ClientStatus::Registered);
    assert_eq!(status(kind, &paths, &entry()), ClientStatus::Outdated);
}

#[test]
fn changes_by_others_are_respected() {
    let kind = ClientKind::ClaudeCode;
    let folder = Folder::new();
    let paths = ClientPaths::under(&folder.0);
    let file = write(&paths, kind, "{}");
    let plan = || plan_register(kind, &paths, &entry()).unwrap().unwrap();

    let change = plan();
    fs::write(&file, "{\"a\": 1}").unwrap();
    let error = change.apply().unwrap_err();
    assert!(matches!(error, ClientConfigError::ChangedMeanwhile));
    assert_eq!(fs::read_to_string(&file).unwrap(), "{\"a\": 1}");
    assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1);

    let applied = plan().apply().unwrap();
    let backup = applied.backup().unwrap().to_path_buf();
    fs::write(&file, "{\"b\": 2}").unwrap();
    let error = applied.undo().unwrap_err();
    assert!(matches!(error, ClientConfigError::ChangedMeanwhile));
    assert_eq!(fs::read_to_string(&file).unwrap(), "{\"b\": 2}");
    // The copy is still there for the user.
    assert_eq!(fs::read_to_string(backup).unwrap(), "{\"a\": 1}");
}

#[cfg(unix)]
#[test]
fn links_and_permissions_survive() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let kind = ClientKind::ClaudeCode;
    let folder = Folder::new();
    let paths = ClientPaths::under(&folder.0);
    let real = folder.0.join("real.json");
    fs::write(&real, "{}").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&real, paths.config_file(kind)).unwrap();
    let change = plan_register(kind, &paths, &entry()).unwrap().unwrap();
    let applied = change.apply().unwrap();
    let is_link = |path: &Path| fs::symlink_metadata(path).unwrap().is_symlink();
    assert!(is_link(&paths.config_file(kind)));
    for file in [real.as_path(), applied.backup().unwrap()] {
        assert_eq!(
            fs::metadata(file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
