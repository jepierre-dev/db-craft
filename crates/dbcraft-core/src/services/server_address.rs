//! Where a PostgreSQL connection really goes, read as its driver reads it. A connection string can
//! say one server at the start and another one further on, so showing it as it is is not enough.

use super::connection_url::{percent_decode, split_url_param};
use crate::domain::WriteTarget;

const DEFAULT_PORT: &str = "5432";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerAddress {
    /// The first that answers is used.
    pub servers: Vec<ServerName>,
    /// `None` if nobody says it: the server takes the one named like the user.
    pub database: Option<String>,
    /// `None` if nobody says it: it is the one of the session of the computer.
    pub user: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerName {
    /// Where it connects.
    pub host: String,
    pub port: String,
    /// The name that it is expected to have, if `host` comes from `hostaddr`.
    pub known_as: Option<String>,
}

impl ServerAddress {
    /// `None` if the connection string is not understood, and then the driver does not connect.
    pub fn of(target: &WriteTarget) -> Option<Self> {
        let url = target.url.as_deref().map(str::trim);
        if let Some(url) = url.filter(|url| !url.is_empty()) {
            return Found::read(url)?.address();
        }
        let host = target.host.as_deref().unwrap_or("localhost").trim();
        let port = target.port.map(|port| port.to_string());
        let some = |text: &str| (!text.is_empty()).then(|| text.to_string());
        Some(Self {
            servers: vec![ServerName {
                host: host.to_string(),
                port: port.unwrap_or_else(|| DEFAULT_PORT.to_string()),
                known_as: None,
            }],
            database: some(target.database.trim()),
            user: some(target.username.as_deref().unwrap_or_default()),
        })
    }
}

/// What the string says, in the order it says it.
#[derive(Default)]
struct Found {
    hosts: Vec<String>,
    addresses: Vec<String>,
    ports: Vec<String>,
    database: Option<String>,
    user: Option<String>,
}

impl Found {
    fn read(url: &str) -> Option<Self> {
        // The drivers take it out before reading the rest.
        let (url, _) = split_url_param(url, "sslmode");
        let schemes = ["postgres://", "postgresql://"];
        match schemes.iter().find_map(|scheme| url.strip_prefix(scheme)) {
            Some(rest) => Self::read_uri(rest),
            None => Self::read_pairs(&url),
        }
    }

    fn read_uri(rest: &str) -> Option<Self> {
        let mut found = Self::default();
        let rest = match rest.split_once('@') {
            Some((who, rest)) => {
                let user = who.split_once(':').map_or(who, |(user, _)| user);
                found.user = Some(percent_decode(user));
                rest
            }
            None => rest,
        };
        let (authority, rest) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        for server in authority.split(',').filter(|_| !authority.is_empty()) {
            let (host, port) = match server.strip_prefix('[') {
                Some(v6) => {
                    let (host, port) = v6.split_once(']')?;
                    let is_port = port.is_empty() || port.starts_with(':');
                    (host, is_port.then(|| port.strip_prefix(':'))?)
                }
                None => match server.split_once(':') {
                    Some((host, port)) => (host, Some(port)),
                    None => (server, None),
                },
            };
            found.set("host", &percent_decode(host));
            found.set("port", &percent_decode(port.unwrap_or(DEFAULT_PORT)));
        }
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let database = path.strip_prefix('/').unwrap_or_default();
        if !database.is_empty() {
            found.database = Some(percent_decode(database));
        }
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=')?;
            found.set(&percent_decode(key), &percent_decode(value));
        }
        Some(found)
    }

    /// `host=db user='ana maria'`.
    fn read_pairs(text: &str) -> Option<Self> {
        let mut found = Self::default();
        let mut rest = text.trim_start();
        while !rest.is_empty() {
            let (key, value) = rest.split_once('=')?;
            let mut chars = value.trim_start().chars();
            let is_quoted = chars.as_str().starts_with('\'');
            if is_quoted {
                chars.next();
            }
            let mut value = String::new();
            loop {
                match chars.next() {
                    Some('\\') => value.extend(chars.next()),
                    Some('\'') if is_quoted => break,
                    Some(c) if !is_quoted && c.is_whitespace() => break,
                    Some(c) => value.push(c),
                    None if is_quoted => return None,
                    None => break,
                }
            }
            found.set(key.trim_end(), &value);
            rest = chars.as_str().trim_start();
        }
        Some(found)
    }

    /// The servers add up, and of the rest the last one counts.
    fn set(&mut self, key: &str, value: &str) {
        let list = || value.split(',').map(str::to_string);
        match key {
            "host" => self.hosts.extend(list()),
            "hostaddr" => self.addresses.extend(list()),
            "port" => self.ports.extend(list().map(|port| match port.is_empty() {
                true => DEFAULT_PORT.to_string(),
                false => port,
            })),
            "dbname" => self.database = Some(value.to_string()),
            "user" => self.user = Some(value.to_string()),
            _ => {}
        }
    }

    fn address(self) -> Option<ServerAddress> {
        let count = self.hosts.len().max(self.addresses.len());
        let fits = |len: usize| len == 0 || len == count;
        // The driver refuses these.
        if count == 0 || !fits(self.hosts.len()) || !fits(self.addresses.len()) {
            return None;
        }
        if self.ports.len() > 1 && self.ports.len() != count {
            return None;
        }
        let server = |i: usize| {
            let port = self.ports.get(i).or(self.ports.first());
            let name = self.hosts.get(i).cloned();
            let address = self.addresses.get(i).cloned();
            ServerName {
                port: port.map_or(DEFAULT_PORT, String::as_str).to_string(),
                known_as: address.as_ref().and(name.clone()),
                host: address.or(name).unwrap_or_default(),
            }
        };
        Some(ServerAddress {
            servers: (0..count).map(server).collect(),
            database: self.database,
            user: self.user,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ConnectionConfig;

    /// Servers, database and user, as short as possible.
    fn read(url: &str) -> Option<String> {
        let mut config = ConnectionConfig::postgres("x", "del-formulario", 1, "otra", "otro", None);
        config.url = Some(url.to_string());
        let found = ServerAddress::of(&WriteTarget::of(&config))?;
        let servers = found.servers.iter().map(|s| {
            let name = s.known_as.as_ref().map(|name| format!("={name}"));
            format!("{}:{}{}", s.host, s.port, name.unwrap_or_default())
        });
        let servers: Vec<_> = servers.collect();
        Some(format!(
            "{} {} {}",
            servers.join(","),
            found.database.as_deref().unwrap_or("-"),
            found.user.as_deref().unwrap_or("-")
        ))
    }

    #[test]
    fn the_form_counts_only_without_a_url() {
        let mut config = ConnectionConfig::postgres("x", " db ", 5433, "app", "ana", None);
        let expected = ServerAddress {
            servers: vec![ServerName {
                host: "db".to_string(),
                port: "5433".to_string(),
                known_as: None,
            }],
            database: Some("app".to_string()),
            user: Some("ana".to_string()),
        };
        config.url = Some("  ".to_string());
        assert_eq!(ServerAddress::of(&WriteTarget::of(&config)), Some(expected));
    }

    #[test]
    fn a_url_says_where_it_goes_and_not_where_it_seems_to() {
        for (url, expected) in [
            ("postgres://ana@dev.interna/app", "dev.interna:5432 app ana"),
            // The driver tries both.
            (
                "postgres://ana@dev.interna/app?host=prod.interna",
                "dev.interna:5432,prod.interna:5432 app ana",
            ),
            (
                "postgres://dev.interna@prod.interna/app",
                "prod.interna:5432 app dev.interna",
            ),
            (
                "postgres://ana@dev/app?user=admin&dbname=prod&sslmode=require",
                "dev:5432 prod admin",
            ),
            (
                "postgres:///app?host=prod&port=6000&user=postgres",
                "prod:6000 app postgres",
            ),
            ("postgresql://a%40b@[::1]:77/x%20y", "::1:77 x y a@b"),
            (
                "postgres://dev:1/app?hostaddr=10.0.0.9",
                "10.0.0.9:1=dev app -",
            ),
            (
                "host=dev,prod user=ana dbname='mi \\'base'",
                "dev:5432,prod:5432 mi 'base ana",
            ),
            ("host = dev port=1 host=prod user=a", "dev:1,prod:1 - a"),
        ] {
            assert_eq!(read(url).as_deref(), Some(expected), "{url}");
        }
        for url in [
            "postgres:///app",
            "basura",
            "host='sin fin",
            "postgres://a,b/app?hostaddr=10.0.0.1",
            "postgres://[::1/app",
        ] {
            assert_eq!(read(url), None, "{url}");
        }
    }
}
