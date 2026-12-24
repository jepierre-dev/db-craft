//! Codex keeps its servers in `[mcp_servers.<name>]` tables.
use toml_edit::{value, Array, DocumentMut, InlineTable, Item, Table, TableLike, Value};

use super::{ClientConfigError, ServerEntry, DATA_DIR_VAR, SERVER_NAME};

const SERVERS: &str = "mcp_servers";

pub(super) fn is_registered(text: &str) -> Result<bool, ClientConfigError> {
    let document = Document::parse(text.trim_start_matches('\u{feff}'))?;
    let servers = document.toml.get(SERVERS).and_then(Item::as_table_like);
    Ok(servers.is_some_and(|servers| servers.contains_key(SERVER_NAME)))
}

pub(super) fn register(text: &str, entry: &ServerEntry) -> Result<String, ClientConfigError> {
    let command = entry.command_text()?;
    let data_dir = entry.data_dir_text()?;
    let mut document = Document::parse(text)?;
    let servers = document.toml.entry(SERVERS).or_insert_with(|| {
        // Without a header of its own.
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    let needs_inline = match &*servers {
        Item::Table(table) => table.is_dotted(),
        _ => true,
    };
    let servers = as_table(servers, "«mcp_servers» no es una tabla")?;
    if !servers.contains_key(SERVER_NAME) {
        let new = if needs_inline {
            value(InlineTable::new())
        } else {
            Item::Table(Table::new())
        };
        servers.insert(SERVER_NAME, new);
    }
    let server = servers.get_mut(SERVER_NAME);
    let server = server.ok_or_else(|| ClientConfigError::not_understood("falta la entrada"))?;
    let server = as_table(server, "la entrada «dbcraft» no es una tabla")?;

    // Only what differs is written, to keep the comments of the user.
    if server.get("command").and_then(Item::as_str) != Some(command) {
        server.insert("command", value(command));
    }
    let args = server.get("args").and_then(Item::as_array);
    if !args.is_some_and(Array::is_empty) {
        server.insert("args", value(Array::new()));
    }
    set_data_dir(server, data_dir)?;
    document.finish(|server| {
        let env = server.get("env").and_then(Item::as_table_like);
        let dir = env
            .and_then(|env| env.get(DATA_DIR_VAR))
            .and_then(Item::as_str);
        server.get("command").and_then(Item::as_str) == Some(command) && dir == data_dir
    })
}

fn set_data_dir(server: &mut dyn TableLike, dir: Option<&str>) -> Result<(), ClientConfigError> {
    let Some(env) = server.get_mut("env") else {
        if let Some(dir) = dir {
            let mut env = InlineTable::new();
            env.insert(DATA_DIR_VAR, Value::from(dir));
            server.insert("env", value(env));
        }
        return Ok(());
    };
    let env = as_table(env, "«env» no es una tabla")?;
    match dir {
        Some(dir) if env.get(DATA_DIR_VAR).and_then(Item::as_str) == Some(dir) => {}
        Some(dir) => {
            env.insert(DATA_DIR_VAR, value(dir));
        }
        None => {
            env.remove(DATA_DIR_VAR);
        }
    }
    Ok(())
}

pub(super) fn unregister(text: &str) -> Result<String, ClientConfigError> {
    if !is_registered(text)? {
        return Ok(text.to_string());
    }
    let mut document = Document::parse(text)?;
    if let Some(servers) = document.toml.get_mut(SERVERS) {
        as_table(servers, "«mcp_servers» no es una tabla")?.remove(SERVER_NAME);
    }
    let edited = document.render();
    if is_registered(&edited)? {
        return Err(unsafe_format());
    }
    Ok(edited)
}

fn as_table<'a>(
    item: &'a mut Item,
    reason: &str,
) -> Result<&'a mut dyn TableLike, ClientConfigError> {
    item.as_table_like_mut()
        .ok_or_else(|| ClientConfigError::not_understood(reason))
}

fn unsafe_format() -> ClientConfigError {
    ClientConfigError::not_understood("su formato no permite cambiarlo con seguridad")
}

struct Document {
    toml: DocumentMut,
    has_crlf: bool,
}

impl Document {
    fn parse(text: &str) -> Result<Self, ClientConfigError> {
        // The library writes every line end the same way, so it is told apart here.
        let has_crlf = text.contains("\r\n");
        let toml: DocumentMut = text.parse().map_err(|_| {
            // Its message quotes the line, which could be a key.
            ClientConfigError::not_understood("no es TOML válido")
        })?;
        let document = Self { toml, has_crlf };
        // If it cannot reproduce the file untouched, it cannot be trusted to change it.
        if document.render() == text {
            Ok(document)
        } else {
            Err(unsafe_format())
        }
    }

    fn render(&self) -> String {
        let text = self.toml.to_string();
        if self.has_crlf {
            text.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            text
        }
    }

    fn finish(
        self,
        is_right: impl FnOnce(&dyn TableLike) -> bool,
    ) -> Result<String, ClientConfigError> {
        let text = self.render();
        let again = Self::parse(&text)?;
        let servers = again.toml.get(SERVERS).and_then(Item::as_table_like);
        let server = servers.and_then(|servers| servers.get(SERVER_NAME));
        let server = server.and_then(Item::as_table_like);
        if server.is_some_and(is_right) {
            Ok(text)
        } else {
            Err(unsafe_format())
        }
    }
}
