//! Changes one entry of `mcpServers`, the format of all the applications except Codex.
use serde::Serialize;
use serde_json::ser::{PrettyFormatter, Serializer};
use serde_json::{json, Value};

use super::json::{parse, Member, Node};
use super::{ClientConfigError, ClientKind, ServerEntry, DATA_DIR_VAR, SERVER_NAME};

const SERVERS: &str = "mcpServers";
/// Other ways to reach a server, which the applications of Google prefer to `command`.
const REMOTE: [&str; 4] = ["url", "httpUrl", "serverUrl", "tcp"];

pub(super) fn is_registered(text: &str) -> Result<bool, ClientConfigError> {
    let text = or_empty_object(text.trim_start_matches('\u{feff}'));
    let root = parse(text)?;
    let servers = servers(&root)?;
    Ok(servers.is_some_and(|servers| find(servers, SERVER_NAME).is_some()))
}

pub(super) fn register(
    text: &str,
    kind: ClientKind,
    entry: &ServerEntry,
) -> Result<String, ClientConfigError> {
    let source = or_empty_object(text);
    let root = parse(source)?;
    let layout = Layout::of(source, &root);
    let old_value = root.to_value();
    let (edited, new_entry) = match servers(&root)? {
        None => {
            let new_entry = merge(None, kind, entry)?;
            let servers = json!({ SERVER_NAME: new_entry });
            (layout.insert(&root, SERVERS, &servers), new_entry)
        }
        Some(servers) => match find(servers, SERVER_NAME) {
            None => {
                let new_entry = merge(None, kind, entry)?;
                (layout.insert(servers, SERVER_NAME, &new_entry), new_entry)
            }
            Some(member) => {
                let old_entry = member.value.to_value();
                let new_entry = merge(Some(&old_entry), kind, entry)?;
                if new_entry == old_entry {
                    return Ok(text.to_string());
                }
                let indent = layout.indent_at(member.start);
                let json = layout.format(&new_entry, &indent);
                let Node { start, end, .. } = member.value;
                let edited = [&source[..start], &json, &source[end..]].concat();
                (edited, new_entry)
            }
        },
    };
    let mut expected = old_value;
    expected[SERVERS][SERVER_NAME] = new_entry;
    verified(edited, &expected)
}

pub(super) fn unregister(text: &str) -> Result<String, ClientConfigError> {
    let source = or_empty_object(text);
    let root = parse(source)?;
    let Some(servers) = servers(&root)? else {
        return Ok(text.to_string());
    };
    let members = servers.members().unwrap_or_default();
    let Some(index) = members.iter().position(|m| m.key == SERVER_NAME) else {
        return Ok(text.to_string());
    };
    let member = &members[index];
    let before = source[..member.start].trim_end_matches([' ', '\t']);
    let before = before.strip_suffix('\n').unwrap_or(before);
    let start = before.strip_suffix('\r').unwrap_or(before).len();
    let mut edited = source.to_string();
    match (member.comma, index.checked_sub(1)) {
        (Some(comma), _) => {
            // In two parts, so that a comment before the comma stays.
            edited.remove(comma);
            edited.replace_range(start..member.value.end, "");
        }
        (None, previous) => {
            edited.replace_range(start..member.value.end, "");
            // The previous one is now the last.
            if let Some(comma) = previous.and_then(|i| members[i].comma) {
                edited.remove(comma);
            }
        }
    }
    let mut expected = root.to_value();
    if let Some(servers) = expected[SERVERS].as_object_mut() {
        servers.remove(SERVER_NAME);
    }
    verified(edited, &expected)
}

/// The last defence of the user's file: the result has to mean exactly what was intended.
fn verified(edited: String, expected: &Value) -> Result<String, ClientConfigError> {
    let is_right = parse(&edited).is_ok_and(|node| node.to_value() == *expected);
    is_right.then_some(edited).ok_or_else(|| {
        ClientConfigError::not_understood("su formato no permite cambiarlo con seguridad")
    })
}

fn or_empty_object(text: &str) -> &str {
    if text.trim().is_empty() {
        "{}\n"
    } else {
        text
    }
}

fn servers(root: &Node) -> Result<Option<&Node>, ClientConfigError> {
    if root.members().is_none() {
        return Err(ClientConfigError::not_understood("no contiene un objeto"));
    }
    match find(root, SERVERS) {
        None => Ok(None),
        Some(member) if member.value.members().is_some() => Ok(Some(&member.value)),
        Some(_) => Err(ClientConfigError::not_understood(
            "«mcpServers» no es un objeto",
        )),
    }
}

fn find<'a>(object: &'a Node, key: &str) -> Option<&'a Member> {
    object.members()?.iter().find(|member| member.key == key)
}

/// What the user added to the entry, such as permissions of the application, is kept.
fn merge(
    old: Option<&Value>,
    kind: ClientKind,
    entry: &ServerEntry,
) -> Result<Value, ClientConfigError> {
    let is_new = old.is_none();
    let mut new = match old {
        Some(Value::Object(old)) => old.clone(),
        _ => serde_json::Map::new(),
    };
    new.insert("command".to_string(), json!(entry.command_text()?));
    new.insert("args".to_string(), json!([]));
    match kind {
        // It only starts local programs, so it has no field for the transport.
        ClientKind::ClaudeDesktop => {}
        // Their documentation deduces the transport from `command`. `trust`, which would stop
        // Gemini CLI from asking the user before each call, is never added.
        ClientKind::Antigravity | ClientKind::GeminiCli => {
            new.remove("type");
            new.retain(|key, _| !REMOTE.iter().any(|name| name.eq_ignore_ascii_case(key)));
        }
        _ => {
            new.insert("type".to_string(), json!("stdio"));
        }
    }
    if kind == ClientKind::VsCode && is_new {
        new.insert("tools".to_string(), json!(["*"]));
    }
    let mut env = match new.remove("env") {
        Some(Value::Object(env)) => env,
        _ => serde_json::Map::new(),
    };
    env.remove(DATA_DIR_VAR);
    if let Some(dir) = entry.data_dir_text()? {
        env.insert(DATA_DIR_VAR.to_string(), json!(dir));
    }
    if !env.is_empty() {
        new.insert("env".to_string(), Value::Object(env));
    }
    Ok(Value::Object(new))
}

/// How the user's file is written, to write the same way.
struct Layout<'a> {
    source: &'a str,
    newline: &'static str,
    unit: String,
}

impl<'a> Layout<'a> {
    fn of(source: &'a str, root: &Node) -> Self {
        let mut layout = Self {
            source,
            newline: if source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            },
            unit: "  ".to_string(),
        };
        if let Some(first) = root.members().and_then(<[Member]>::first) {
            let indent = layout.indent_at(first.start);
            if !indent.is_empty() {
                layout.unit = indent;
            }
        }
        layout
    }

    /// Spaces at the start of the line of a position.
    fn indent_at(&self, position: usize) -> String {
        let line = self.source[..position].rfind('\n').map_or(0, |i| i + 1);
        let line = &self.source[line..];
        line[..line.len() - line.trim_start_matches([' ', '\t']).len()].to_string()
    }

    fn format(&self, value: &Value, indent: &str) -> String {
        let mut out = Vec::new();
        let style = PrettyFormatter::with_indent(self.unit.as_bytes());
        let written = value.serialize(&mut Serializer::with_formatter(&mut out, style));
        debug_assert!(written.is_ok());
        let text = String::from_utf8(out).unwrap_or_default();
        text.replace('\n', &format!("{}{indent}", self.newline))
    }

    /// Adds a member at the end of an object, after any comment.
    fn insert(&self, object: &Node, key: &str, value: &Value) -> String {
        let source = self.source;
        let close = object.end - 1;
        let members = object.members().unwrap_or_default();
        let key = json!(key);
        let mut out = String::new();

        let Some(last) = members.last() else {
            let outer = self.indent_at(object.start);
            let indent = format!("{outer}{}", self.unit);
            let inside = &source[object.start + 1..close];
            let nl = self.newline;
            let value = self.format(value, &indent);
            let inside = inside.trim_end();
            let head = &source[..object.start + 1];
            let tail = &source[close..];
            return format!("{head}{inside}{nl}{indent}{key}: {value}{nl}{outer}{tail}");
        };

        // The comma goes right after the last value; the member, after its comments.
        let end = source[..close].trim_end().len();
        match last.comma {
            Some(_) => out.push_str(&source[..end]),
            None => {
                out.push_str(&source[..last.value.end]);
                out.push(',');
                out.push_str(&source[last.value.end..end]);
            }
        }
        let is_one_line = !source[object.start..close].contains('\n');
        if is_one_line {
            out.push_str(&format!(" {key}: {value}"));
        } else {
            let indent = self.indent_at(last.start);
            let value = self.format(value, &indent);
            out.push_str(&format!("{}{indent}{key}: {value}", self.newline));
        }
        if last.comma.is_some() {
            out.push(',');
        }
        out.push_str(&source[end..]);
        out
    }
}
