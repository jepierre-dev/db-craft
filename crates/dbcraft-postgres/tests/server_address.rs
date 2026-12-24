//! Where the user is told that a connection goes, against what the driver understands of the same
//! text. Nothing connects.

use dbcraft_core::{split_url_param, ConnectionConfig, ServerAddress, WriteTarget};
use tokio_postgres::config::Host;
use tokio_postgres::Config;

/// Servers with their port, database and user.
type Place = (Vec<(String, String)>, Option<String>, Option<String>);

fn shown(url: &str) -> Option<Place> {
    let mut config = ConnectionConfig::postgres("x", "h", 1, "d", "u", None);
    config.url = Some(url.to_string());
    let found = ServerAddress::of(&WriteTarget::of(&config))?;
    let servers = found.servers.into_iter().map(|s| (s.host, s.port));
    Some((servers.collect(), found.database, found.user))
}

fn driven(url: &str) -> Option<Place> {
    let config: Config = split_url_param(url, "sslmode").0.parse().ok()?;
    let (hosts, addresses) = (config.get_hosts(), config.get_hostaddrs());
    let count = hosts.len().max(addresses.len());
    let ports = config.get_ports();
    let fits = |len: usize| len == 0 || len == count;
    if count == 0
        || !fits(hosts.len())
        || !fits(addresses.len())
        || (ports.len() > 1 && !fits(ports.len()))
    {
        return None;
    }
    let server = |i: usize| {
        let port = ports.get(i).or(ports.first()).copied().unwrap_or(5432);
        let host = match (addresses.get(i), hosts.get(i)) {
            (Some(address), _) => address.to_string(),
            (None, Some(Host::Tcp(name))) => name.clone(),
            #[cfg(unix)]
            (None, Some(Host::Unix(path))) => path.display().to_string(),
            (None, None) => String::new(),
        };
        (host, port.to_string())
    };
    let own = |text: Option<&str>| text.map(str::to_string);
    let servers = (0..count).map(server).collect();
    Some((servers, own(config.get_dbname()), own(config.get_user())))
}

#[test]
fn the_user_is_told_what_the_driver_understands() {
    let mut urls: Vec<String> = [
        "postgres:///app",
        "postgres://",
        "host=a hostaddr=10.0.0.1 port=7",
        "host=a,b hostaddr=10.0.0.1",
        "host = 'a b' port = 1 user= x",
        r"host=a\ b user='it\'s'",
        "host=a user=ana options='-c search_path=otro'",
        "postgres://a,b:7,[::1]:8/x",
        "postgres://u@v@w/x",
        "postgres://%61%40:p@h%2ex/d%3f?user=z",
        "Postgres://ana@db/app",
        "postgres://db/app?application_name=a?b",
        "postgres://db/app?host=a,b&port=1,2,3",
        "postgres://db/app#x",
        "postgres://db:/app",
        "postgres://db/?dbname=z",
    ]
    .map(String::from)
    .into();
    // Every combination of what changes the place.
    for who in ["", "ana@", "ana:p%40@", "@"] {
        for server in ["", "db", "db:6000", "a,b", "a:1,b:2", "[::1]", "[::1]:9"] {
            for path in ["", "/", "/app", "/a%20b/c"] {
                for query in [
                    "",
                    "?",
                    "?host=otro",
                    "?host=otro&port=1",
                    "?hostaddr=10.0.0.1",
                    "?hostaddr=10.0.0.1,10.0.0.2",
                    "?user=x&dbname=y&sslmode=verify-full",
                    "?port=1,2",
                    "?port=",
                ] {
                    urls.push(format!("postgresql://{who}{server}{path}{query}"));
                }
            }
        }
    }
    let mut understood = 0;
    for url in urls {
        let driven = driven(&url);
        understood += usize::from(driven.is_some());
        // What the driver refuses never connects, whatever is shown.
        if driven.is_some() {
            assert_eq!(shown(&url), driven, "{url}");
        }
    }
    assert!(understood > 500, "{understood}");
}
