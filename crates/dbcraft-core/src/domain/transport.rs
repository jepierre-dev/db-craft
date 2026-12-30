use serde::{Deserialize, Serialize};

use crate::domain::connection::ConnectionConfig;
use crate::services::connection_url::{percent_decode, split_url_param};

/// How the traffic of a network connection is protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TlsMode {
    /// Encrypted, and the server proves who it is with a trusted certificate.
    Verify,
    /// Encrypted, but nothing proves that the other end is the real server.
    Encrypt,
    /// Clear text.
    Disable,
}

impl TlsMode {
    pub fn as_str(self) -> &'static str {
        match self {
            TlsMode::Verify => "verify",
            TlsMode::Encrypt => "encrypt",
            TlsMode::Disable => "disable",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [TlsMode::Verify, TlsMode::Encrypt, TlsMode::Disable]
            .into_iter()
            .find(|mode| mode.as_str() == text)
    }
}

impl ConnectionConfig {
    /// Protection the connection must have, from the most to the least specific source: the
    /// user's choice, the `sslmode` of the URL and, by default, verified TLS.
    ///
    /// `None` only happens on this machine when nobody chose: use TLS if the server offers it.
    pub fn required_tls(&self) -> Option<TlsMode> {
        if self.tls.is_some() {
            return self.tls;
        }
        let sslmode = self.raw_url().and_then(|u| split_url_param(u, "sslmode").1);
        match sslmode.as_deref() {
            Some("disable") => Some(TlsMode::Disable),
            Some("require") => Some(TlsMode::Encrypt),
            Some("verify-ca" | "verify-full") => Some(TlsMode::Verify),
            // `allow` and `prefer` accept clear text silently, so they don't count as a choice.
            _ if self.is_local() => None,
            _ => Some(TlsMode::Verify),
        }
    }

    /// True when traffic never leaves this machine.
    pub fn is_local(&self) -> bool {
        self.hosts().iter().all(|host| {
            host.is_empty()
                || host.starts_with('/')
                || host.eq_ignore_ascii_case("localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
    }

    fn raw_url(&self) -> Option<&str> {
        self.url.as_deref().map(str::trim).filter(|u| !u.is_empty())
    }

    /// Every host the connection may reach. A URL can name several, and its `host` and
    /// `hostaddr` parameters count too: `localhost` alone would hide a remote address.
    fn hosts(&self) -> Vec<String> {
        let Some(url) = self.raw_url() else {
            return vec![self.host.as_deref().unwrap_or_default().trim().to_string()];
        };
        let mut hosts: Vec<String> = ["host", "hostaddr"]
            .into_iter()
            .filter_map(|key| split_url_param(url, key).1)
            .flat_map(|value| value.split(',').map(str::to_string).collect::<Vec<_>>())
            .collect();
        if let Some((_, rest)) = url.split_once("://") {
            // Credentials end at the first '@', matching how the PostgreSQL driver reads the URL.
            let rest = rest.split_once('@').map_or(rest, |(_, tail)| tail);
            let authority = rest.split(['/', '?']).next().unwrap_or_default();
            hosts.extend(authority.split(',').map(|host_port| {
                percent_decode(match host_port.strip_prefix('[') {
                    Some(v6) => v6.split(']').next().unwrap_or_default(),
                    None => host_port.split(':').next().unwrap_or_default(),
                })
            }));
        }
        hosts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_host(host: &str) -> ConnectionConfig {
        ConnectionConfig::postgres("x", host, 5432, "db", "u", None)
    }

    fn with_url(url: &str) -> ConnectionConfig {
        let mut cfg = with_host("localhost");
        cfg.url = Some(url.to_string());
        cfg
    }

    #[test]
    fn locality_follows_the_url_when_present() {
        for host in ["localhost", "127.0.0.1", "::1", "/var/run/postgresql"] {
            assert!(with_host(host).is_local(), "{host}");
        }
        assert!(!with_host("db.internal").is_local());
        for url in [
            "postgres://u@[::1]:5432/app",
            "postgres://%2Fvar%2Frun/app",
            "host=/tmp user=u",
        ] {
            assert!(with_url(url).is_local(), "{url}");
        }
        for url in [
            "postgres://u@db.internal:5432/app",
            "host=10.0.0.5 user=u",
            // Ways to look local while reaching somewhere else.
            "postgres://localhost,db.internal/app",
            "postgres://localhost/app?hostaddr=10.0.0.5",
            "postgres://localhost/app?host=db.internal",
            "host=localhost hostaddr=10.0.0.5",
        ] {
            assert!(!with_url(url).is_local(), "{url}");
        }
    }

    #[test]
    fn remote_connections_are_verified_unless_told_otherwise() {
        assert_eq!(
            with_host("db.internal").required_tls(),
            Some(TlsMode::Verify)
        );
        assert_eq!(with_host("localhost").required_tls(), None);

        let mode =
            |sslmode| with_url(&format!("postgres://db/app?sslmode={sslmode}")).required_tls();
        assert_eq!(mode("prefer"), Some(TlsMode::Verify));
        assert_eq!(mode("require"), Some(TlsMode::Encrypt));
        assert_eq!(mode("verify-full"), Some(TlsMode::Verify));
        assert_eq!(mode("disable"), Some(TlsMode::Disable));

        let mut explicit = with_url("postgres://db/app?sslmode=disable");
        explicit.tls = Some(TlsMode::Verify);
        assert_eq!(explicit.required_tls(), Some(TlsMode::Verify));
    }

    #[test]
    fn stored_names_round_trip() {
        for mode in [TlsMode::Verify, TlsMode::Encrypt, TlsMode::Disable] {
            assert_eq!(TlsMode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(TlsMode::parse("otro"), None);
    }
}
