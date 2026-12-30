//! Where a change would be made, in the words of the dialog.

use dbcraft_core::{EngineKind, ServerAddress, ServerName, TlsMode, WriteTarget};

use crate::views::file_name;

/// Name and value of each fact. What the driver would do, and not only what is written: a URL can
/// begin with one server and end with another.
pub fn place(target: &WriteTarget) -> Vec<(&'static str, String)> {
    if target.engine == EngineKind::Sqlite {
        return vec![("Archivo", target.database.clone())];
    }
    let address = ServerAddress::of(target);
    let server = match &address {
        Some(address) => {
            let servers: Vec<_> = address.servers.iter().map(server).collect();
            format!("{} · {}", servers.join(" o "), encryption(target))
        }
        None => "no se entiende la dirección, así que no se podrá conectar".to_string(),
    };
    let mut out = vec![("Servidor", server)];
    if let Some(ssh) = &target.ssh {
        let text = format!("{}@{}:{}", ssh.username, ssh.host, ssh.port);
        out.push(("Túnel SSH", text));
    }
    if let Some(address) = address {
        let database = address.database;
        let database = database.unwrap_or_else(|| "la que se llama como el usuario".to_string());
        let user = match address.user {
            Some(user) => format!("usuario «{user}»"),
            None => "el usuario de tu sesión en este equipo".to_string(),
        };
        out.push(("Base", format!("{database} · {user}")));
    }
    let url = target.url.as_deref().map(str::trim);
    if let Some(url) = url.filter(|url| !url.is_empty()) {
        out.push(("URL", url.to_string()));
    }
    out
}

/// The same in a few words, to tell connections apart in a list.
pub fn short_place(target: &WriteTarget) -> String {
    if target.engine == EngineKind::Sqlite {
        return file_name(&target.database).to_string();
    }
    let Some(address) = ServerAddress::of(target) else {
        return "dirección sin entender".to_string();
    };
    let servers: Vec<_> = address.servers.iter().map(server).collect();
    let mut text = servers.join(" o ");
    if let Some(database) = address.database {
        text.push_str(&format!(" · {database}"));
    }
    if let Some(ssh) = &target.ssh {
        text.push_str(&format!(" · por {}", ssh.host));
    }
    text
}

fn server(server: &ServerName) -> String {
    let ServerName {
        host,
        port,
        known_as,
    } = server;
    let mut text = match host.contains(':') {
        true => format!("[{host}]:{port}"),
        false => format!("{host}:{port}"),
    };
    if let Some(name) = known_as {
        text.push_str(&format!(" (se presenta como «{name}»)"));
    }
    text
}

fn encryption(target: &WriteTarget) -> &'static str {
    match target.required_tls() {
        Some(TlsMode::Verify) => "cifra y comprueba el servidor",
        Some(TlsMode::Encrypt) => "cifra sin comprobar el servidor",
        Some(TlsMode::Disable) => "sin cifrar",
        None => "cifra solo si el servidor lo ofrece",
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_core::ConnectionConfig;

    use super::*;
    use crate::state::write_review::samples;

    fn of_url(url: &str) -> Vec<(&'static str, String)> {
        let mut config = ConnectionConfig::postgres("x", "h", 1, "otra", "u", None);
        config.url = Some(url.to_string());
        place(&WriteTarget::of(&config))
    }

    fn owned(facts: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
        facts.iter().map(|(n, t)| (*n, t.to_string())).collect()
    }

    #[test]
    fn every_part_of_the_way_is_said() {
        let expected = [
            (
                "Servidor",
                "db.interna:5432 · cifra y comprueba el servidor",
            ),
            ("Túnel SSH", "ana@bastion:22"),
            ("Base", "app · usuario «ana»"),
        ];
        assert_eq!(place(&samples::target()), owned(&expected));
        let file = ConnectionConfig::sqlite_file("x", "C:/datos/ventas.db");
        let expected = [("Archivo", "C:/datos/ventas.db")];
        assert_eq!(place(&WriteTarget::of(&file)), owned(&expected));
    }

    #[test]
    fn a_few_words_say_where_it_goes_and_never_a_secret() {
        let short = "db.interna:5432 · app · por bastion";
        assert_eq!(short_place(&samples::target()), short);
        let file = ConnectionConfig::sqlite_file("x", "C:/datos/ventas.db");
        assert_eq!(short_place(&WriteTarget::of(&file)), "ventas.db");
        let mut config = ConnectionConfig::postgres("x", "h", 1, "otra", "u", None);
        config.url = Some("postgres://ana:secreta@dev.interna/app".to_string());
        assert_eq!(
            short_place(&WriteTarget::of(&config)),
            "dev.interna:5432 · app"
        );
    }

    #[test]
    fn a_url_that_goes_somewhere_else_says_it() {
        let url = "postgres://ana@dev.interna/app?host=prod.interna&user=admin&sslmode=require";
        let expected = [
            (
                "Servidor",
                "dev.interna:5432 o prod.interna:5432 · cifra sin comprobar el servidor",
            ),
            ("Base", "app · usuario «admin»"),
            ("URL", url),
        ];
        assert_eq!(of_url(url), owned(&expected));
        let url = "host=localhost hostaddr=127.0.0.1 port=1";
        let expected = [
            (
                "Servidor",
                "127.0.0.1:1 (se presenta como «localhost») · cifra solo si el servidor lo ofrece",
            ),
            (
                "Base",
                "la que se llama como el usuario · el usuario de tu sesión en este equipo",
            ),
            ("URL", url),
        ];
        assert_eq!(of_url(url), owned(&expected));
        assert!(of_url("postgres:///app")[0].1.contains("no se entiende"));
    }
}
