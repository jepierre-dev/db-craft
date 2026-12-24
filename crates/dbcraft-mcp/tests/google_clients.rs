//! Antigravity and Gemini CLI, which share the folder `.gemini` but not their file. Always in
//! temporary folders: never with the real settings of anyone.
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::Folder;
use dbcraft_mcp::clients::{
    entry_text, plan_register, plan_unregister, status, ClientConfigError, ClientKind, ClientPaths,
    ClientStatus, ServerEntry,
};
use serde_json::{json, Value};

const BOTH: [ClientKind; 2] = [ClientKind::Antigravity, ClientKind::GeminiCli];

fn entry() -> ServerEntry {
    let root = if cfg!(windows) { "C:\\" } else { "/" };
    let folder = Path::new(root).join("Users").join("José Ñandú");
    ServerEntry {
        command: folder.join("DB Craft").join("dbcraft-mcp"),
        data_dir: Some(folder.join("mis datos")),
    }
}

fn write(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// Creates one thing in a home folder and says which applications are found.
fn found_with(place: impl Fn(&ClientPaths) -> PathBuf) -> Vec<ClientKind> {
    let folder = Folder::new();
    let mut paths = ClientPaths::under(folder.0.join("home"));
    paths.system = Some(folder.0.join("system"));
    fs::create_dir_all(place(&paths)).unwrap();
    let is_found = |kind: &ClientKind| paths.is_installed(*kind);
    BOTH.into_iter().filter(is_found).collect()
}

#[test]
fn each_one_has_its_own_file() {
    let folder = Folder::new();
    let mut paths = ClientPaths::under(&folder.0);
    let gemini = folder.0.join(".gemini");
    let shared = gemini.join("config").join("mcp_config.json");
    assert_eq!(paths.config_file(ClientKind::Antigravity), shared);
    let settings = gemini.join("settings.json");
    assert_eq!(paths.config_file(ClientKind::GeminiCli), settings);

    // The variable replaces the home folder, not `.gemini`, and only for Gemini CLI.
    let other = folder.0.join("otra");
    paths.gemini_cli_home = Some(other.clone());
    let settings = other.join(".gemini").join("settings.json");
    assert_eq!(paths.config_file(ClientKind::GeminiCli), settings);
    assert_eq!(paths.config_file(ClientKind::Antigravity), shared);
}

#[test]
fn one_is_not_taken_for_the_other() {
    let gemini = |paths: &ClientPaths| paths.home.join(".gemini");
    let antigravity = [ClientKind::Antigravity];
    assert_eq!(found_with(gemini), []);
    for name in [
        "config",
        "antigravity",
        "antigravity-ide",
        "antigravity-cli",
    ] {
        assert_eq!(found_with(|p| gemini(p).join(name)), antigravity, "{name}");
    }
    for name in ["Antigravity", "Antigravity IDE"] {
        assert_eq!(found_with(|p| p.app_config.join(name)), antigravity);
    }
    for name in ["settings.json", "projects.json"] {
        let found = found_with(|p| gemini(p).join(name));
        assert_eq!(found, [ClientKind::GeminiCli], "{name}");
    }
}

#[test]
fn an_application_never_opened_is_found() {
    let antigravity = [ClientKind::Antigravity];
    let gemini = [ClientKind::GeminiCli];
    assert_eq!(found_with(|p| p.home.join(".local/bin/agy")), antigravity);
    if cfg!(windows) {
        for name in ["Programs/Antigravity", "Programs/Antigravity IDE"] {
            assert_eq!(found_with(|p| p.local_data.join(name)), antigravity);
        }
        let agy = |p: &ClientPaths| p.local_data.join("agy/bin/agy.exe");
        assert_eq!(found_with(agy), antigravity);
        assert_eq!(found_with(|p| p.app_config.join("npm/gemini.cmd")), gemini);
    } else {
        let system = |name: &str| found_with(|p| p.system.as_ref().unwrap().join(name));
        for name in [
            "Applications/Antigravity.app",
            "Applications/Antigravity IDE.app",
            "usr/bin/antigravity",
            "usr/bin/antigravity-app",
        ] {
            assert_eq!(system(name), antigravity, "{name}");
        }
        for name in ["usr/local/bin/gemini", "opt/homebrew/bin/gemini"] {
            assert_eq!(system(name), gemini, "{name}");
        }
    }
}

#[test]
fn an_old_antigravity_is_said_and_nothing_is_written() {
    let kind = ClientKind::Antigravity;
    for old in ["antigravity", "antigravity-cli"] {
        let folder = Folder::new();
        let paths = ClientPaths::under(&folder.0);
        let gemini = folder.0.join(".gemini");
        let old = gemini.join(old).join("mcp_config.json");
        write(&old, "{\"mcpServers\": {\"otro\": {}}}");
        let state = status(kind, &paths, &entry());
        assert!(
            matches!(&state, ClientStatus::Unreadable(why) if why.contains("antigua")),
            "{state:?}"
        );
        let error = plan_register(kind, &paths, &entry()).unwrap_err();
        assert!(matches!(error, ClientConfigError::OldVersion));
        assert!(!gemini.join("config").exists());

        // The current versions create this folder and leave the old file behind.
        fs::create_dir(gemini.join("config")).unwrap();
        assert_eq!(status(kind, &paths, &entry()), ClientStatus::NotRegistered);
        let change = plan_register(kind, &paths, &entry()).unwrap().unwrap();
        assert!(!change.new_text().contains("otro"));
        change.apply().unwrap();
        assert!(!fs::read_to_string(&old).unwrap().contains("dbcraft"));
    }
}

#[test]
fn a_real_looking_file_only_gains_the_entry() {
    let secret = "clave-de-otro";
    // Comments, tabs, Windows line ends, accents and settings in an unusual order.
    let text = format!(
        "// mis ajustes\r\n{{\r\n\t\"ui\": {{ \"theme\": \"Año\" }}, // tema\r\n\
         \t\"mcpServers\": {{\r\n\t\t\"otro\": {{ \"command\": \"x\", \"trust\": true,\r\n\
         \t\t\t\"env\": {{ \"KEY\": \"{secret}\" }} }} /* fin */\r\n\t}},\r\n\
         \t\"security\": {{ \"auth\": {{}} }}\r\n}}\r\n"
    );
    for kind in BOTH {
        let folder = Folder::new();
        let paths = ClientPaths::under(&folder.0);
        let file = paths.config_file(kind);
        write(&file, &text);
        let change = plan_register(kind, &paths, &entry()).unwrap().unwrap();
        assert!(!format!("{change:?}").contains(secret));
        assert!(!entry_text(kind, &entry(), false).unwrap().contains(secret));
        let applied = change.apply().unwrap();
        assert_eq!(status(kind, &paths, &entry()), ClientStatus::Registered);
        let new = fs::read_to_string(&file).unwrap();
        assert_eq!(new.matches('\n').count(), new.matches("\r\n").count());
        assert_eq!(new.matches("trust").count(), 1, "only the one of the user");
        assert!(new.contains("José Ñandú") && new.contains("mis datos"));

        // Removing it by hand or undoing it gives back the same bytes.
        let change = plan_unregister(kind, &paths).unwrap().unwrap();
        change.apply().unwrap().undo().unwrap();
        applied.undo().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    }
}

#[test]
fn an_empty_file_is_a_file_without_servers() {
    for kind in BOTH {
        for text in ["", "\n", "{}"] {
            let folder = Folder::new();
            let paths = ClientPaths::under(&folder.0);
            let file = paths.config_file(kind);
            write(&file, text);
            assert_eq!(status(kind, &paths, &entry()), ClientStatus::NotRegistered);
            let change = plan_register(kind, &paths, &entry()).unwrap().unwrap();
            let applied = change.apply().unwrap();
            let new: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
            let command = entry().command;
            let server = &new["mcpServers"]["dbcraft"];
            assert_eq!(server["command"], command.to_str().unwrap());
            applied.undo().unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
    }
}

/// Both applications prefer an address to `command`, so one left there would win.
#[test]
fn an_entry_made_by_hand_is_updated_and_keeps_what_is_the_users() {
    let old = r#"{"mcpServers": {"dbcraft": {"type": "http", "url": "http://a",
        "httpUrl": "http://b", "serverURL": "http://c", "command": "viejo", "args": ["-v"],
        "trust": true, "disabled": true, "env": {"OTRA": "1"}}, "otro": {"url": "http://d"}}}"#;
    let entry = entry();
    for kind in BOTH {
        let folder = Folder::new();
        let paths = ClientPaths::under(&folder.0);
        let file = paths.config_file(kind);
        write(&file, old);
        assert_eq!(status(kind, &paths, &entry), ClientStatus::Outdated);
        let change = plan_register(kind, &paths, &entry).unwrap().unwrap();
        change.apply().unwrap();
        assert_eq!(status(kind, &paths, &entry), ClientStatus::Registered);
        let new: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        let expected = json!({
            "command": entry.command.to_str().unwrap(),
            "args": [],
            // Choices of the user, which DB Craft neither makes nor undoes.
            "trust": true,
            "disabled": true,
            "env": { "OTRA": "1", "DBCRAFT_DATA_DIR": entry.data_dir.as_ref().unwrap() },
        });
        assert_eq!(new["mcpServers"]["dbcraft"], expected);
        assert_eq!(new["mcpServers"]["otro"], json!({ "url": "http://d" }));
    }
}
