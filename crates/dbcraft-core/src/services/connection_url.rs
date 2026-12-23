/// Extracts the password from a connection string so it can live in the OS credential vault.
///
/// Supports both `scheme://user:pass@host/db?password=...` and libpq `key=value` strings.
/// Returns the string without the password plus the decoded password, if any.
pub fn split_url_password(raw: &str) -> (String, Option<String>) {
    match raw.find("://") {
        Some(pos) => split_uri(raw, pos + 3),
        None => split_conninfo(raw, "password"),
    }
}

/// Takes a parameter out of a connection string, returning the rest and its decoded value.
pub fn split_url_param(raw: &str, key: &str) -> (String, Option<String>) {
    if raw.contains("://") {
        split_query(raw, key)
    } else {
        split_conninfo(raw, key)
    }
}

/// Masks the password of any `scheme://user:pass@host` found in free text.
pub fn redact_url_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel) = text[cursor..].find("://") {
        let auth_start = cursor + rel + 3;
        let auth_end = text[auth_start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '\'' | '"'))
            .map_or(text.len(), |n| auth_start + n);
        let authority = &text[auth_start..auth_end];
        match (authority.rfind('@'), authority.find(':')) {
            (Some(at), Some(colon)) if colon < at => {
                out.push_str(&text[cursor..auth_start + colon + 1]);
                out.push_str("***");
                cursor = auth_start + at;
            }
            _ => {
                out.push_str(&text[cursor..auth_end]);
                cursor = auth_end;
            }
        }
    }
    out.push_str(&text[cursor..]);
    out
}

fn split_uri(raw: &str, auth_start: usize) -> (String, Option<String>) {
    let (scheme, rest) = raw.split_at(auth_start);
    let mut password = None;

    // Credentials end at the first '@', matching how the PostgreSQL driver reads the URL.
    let rest = match rest.split_once('@') {
        Some((creds, tail)) => match creds.split_once(':') {
            Some((user, pass)) => {
                password = Some(percent_decode(pass));
                format!("{user}@{tail}")
            }
            None => rest.to_string(),
        },
        None => rest.to_string(),
    };

    let (rest, from_query) = split_query(&rest, "password");
    (format!("{scheme}{rest}"), from_query.or(password))
}

fn split_query(url: &str, key: &str) -> (String, Option<String>) {
    let Some((base, query)) = url.split_once('?') else {
        return (url.to_string(), None);
    };
    let mut value = None;
    let mut kept = Vec::new();
    for param in query.split('&') {
        match param.split_once('=') {
            Some((name, text)) if name == key => value = Some(percent_decode(text)),
            _ => kept.push(param),
        }
    }
    let rest = match kept.join("&") {
        params if params.is_empty() => base.to_string(),
        params => format!("{base}?{params}"),
    };
    (rest, value)
}

fn split_conninfo(raw: &str, wanted: &str) -> (String, Option<String>) {
    let bytes = raw.as_bytes();
    let mut kept = Vec::new();
    let mut found = None;
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i] != b'=' {
            i += 1;
        }
        let key = raw[start..i].trim();
        i = (i + 1).min(bytes.len());
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value_start = i;
        let quoted = bytes.get(i) == Some(&b'\'');
        if quoted {
            i += 1;
        }
        while i < bytes.len() {
            match bytes[i] {
                b'\\' => i += 1,
                b'\'' if quoted => {
                    i += 1;
                    break;
                }
                b if !quoted && b.is_ascii_whitespace() => break,
                _ => {}
            }
            i += 1;
        }
        i = i.min(bytes.len());
        if key == wanted {
            found = Some(unescape_conninfo(&raw[value_start..i]));
        } else {
            kept.push(raw[start..i].trim_end());
        }
    }

    match found {
        Some(_) => (kept.join(" "), found),
        None => (raw.to_string(), None),
    }
}

fn unescape_conninfo(value: &str) -> String {
    let inner = value
        .strip_prefix('\'')
        .map_or(value, |v| v.strip_suffix('\'').unwrap_or(v));
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.extend(chars.next());
        } else {
            out.push(c);
        }
    }
    out
}

pub fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let decoded = (bytes[i] == b'%')
            .then(|| Some(hex(*bytes.get(i + 1)?)? * 16 + hex(*bytes.get(i + 2)?)?))
            .flatten();
        match decoded {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(raw: &str) -> (String, Option<String>) {
        split_url_password(raw)
    }

    #[test]
    fn moves_the_password_out_of_uris() {
        assert_eq!(
            split("postgres://ana:p%40ss%2Fw@db:5432/app?sslmode=require"),
            (
                "postgres://ana@db:5432/app?sslmode=require".into(),
                Some("p@ss/w".into())
            )
        );
        assert_eq!(
            split("postgres://db/app?password=abc&sslmode=require"),
            (
                "postgres://db/app?sslmode=require".into(),
                Some("abc".into())
            )
        );
        assert_eq!(
            split("postgres://db/app?password=abc"),
            ("postgres://db/app".into(), Some("abc".into()))
        );
    }

    #[test]
    fn moves_the_password_out_of_key_value_strings() {
        assert_eq!(
            split(r"host=db password='a b\'c' user=ana"),
            ("host=db user=ana".into(), Some("a b'c".into()))
        );
    }

    #[test]
    fn takes_other_parameters_out_too() {
        assert_eq!(
            split_url_param("postgres://db/app?a=1&sslmode=verify-full&b=2", "sslmode"),
            (
                "postgres://db/app?a=1&b=2".into(),
                Some("verify-full".into())
            )
        );
        assert_eq!(
            split_url_param("host=db sslmode=require", "sslmode"),
            ("host=db".into(), Some("require".into()))
        );
    }

    #[test]
    fn leaves_strings_without_password_untouched() {
        for raw in ["postgres://ana@db/app", "host=db  user=ana", "", "basura"] {
            assert_eq!(split(raw), (raw.to_string(), None));
        }
    }

    #[test]
    fn redacts_credentials_inside_text() {
        assert_eq!(
            redact_url_credentials("ver postgres://u:p@h/d y https://x.io:80/a"),
            "ver postgres://u:***@h/d y https://x.io:80/a"
        );
    }
}
