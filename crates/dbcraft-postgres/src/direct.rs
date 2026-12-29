//! Connections without a tunnel. `tokio-postgres` does not tell which address it ended up in, and
//! a request to cancel has to go to that same one, so here it is given a single one each time.
use std::io;
use std::net::SocketAddr;

use dbcraft_core::DbError;
use tokio::net::{lookup_host, TcpStream};
use tokio_postgres::config::{Host, LoadBalanceHosts};
use tokio_postgres::Config;
use uuid::Uuid;

use crate::driver::map_connect_err;
use crate::route::{Connected, Connection};
use tokio_postgres_rustls::MakeRustlsConnect;

/// Where a session is, and who has to be there.
#[derive(Clone)]
pub(crate) struct Place {
    address: SocketAddr,
    pub tls_name: String,
}

impl Place {
    pub async fn open(&self) -> io::Result<TcpStream> {
        let stream = TcpStream::connect(self.address).await?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }
}

/// Tries the servers and their addresses in the same order as `tokio-postgres`. The place is
/// `None` for what has no address, such as a local socket.
pub(crate) async fn connect(
    config: &Config,
    tls: &MakeRustlsConnect,
) -> Result<(Connected, Option<Place>), DbError> {
    let mut last_error = None;
    for i in order(config) {
        #[cfg(unix)]
        if let Some(one) = only_socket(config, i) {
            match connect_to(&one, tls).await {
                Ok(connected) => return Ok((connected, None)),
                Err(error) => last_error = Some(error),
            }
            continue;
        }
        let Some(server) = Server::of(config, i) else {
            // Including what is wrong in the configuration, which it explains.
            return Ok((connect_to(config, tls).await?, None));
        };
        let addresses = match server.addresses(config).await {
            Ok(addresses) => addresses,
            Err(error) => {
                let reason = format!("error connecting to server: {error}");
                last_error = Some(DbError::Connection(reason));
                continue;
            }
        };
        for address in addresses {
            match connect_to(&server.only(config, address), tls).await {
                Ok(connected) => {
                    let tls_name = server.name.unwrap_or_default();
                    return Ok((connected, Some(Place { address, tls_name })));
                }
                Err(error) => last_error = Some(error),
            }
        }
    }
    match last_error {
        Some(error) => Err(error),
        None => Ok((connect_to(config, tls).await?, None)),
    }
}

async fn connect_to(config: &Config, tls: &MakeRustlsConnect) -> Result<Connected, DbError> {
    let connected = config.connect(tls.clone()).await;
    let (client, connection) = connected.map_err(map_connect_err)?;
    let connection: Connection = Box::pin(connection);
    Ok((client, connection))
}

fn order(config: &Config) -> Vec<usize> {
    let count = config.get_hosts().len().max(config.get_hostaddrs().len());
    shuffled((0..count).collect(), config)
}

fn shuffled<T>(mut items: Vec<T>, config: &Config) -> Vec<T> {
    if config.get_load_balance_hosts() == LoadBalanceHosts::Random {
        items.sort_by_cached_key(|_| Uuid::new_v4());
    }
    items
}

/// The same configuration, for the local socket that goes in that place and no other server.
#[cfg(unix)]
fn only_socket(all: &Config, i: usize) -> Option<Config> {
    let (Some(Host::Unix(path)), true) = (all.get_hosts().get(i), all.get_hostaddrs().is_empty())
    else {
        return None;
    };
    let ports = all.get_ports();
    if ports.len() > 1 && ports.len() != all.get_hosts().len() {
        return None;
    }
    let mut one = without_servers(all);
    one.host_path(path)
        .port(ports.get(i).or(ports.first()).copied().unwrap_or(5432));
    Some(one)
}

struct Server {
    name: Option<String>,
    /// A name or an address.
    host: String,
    port: u16,
}

impl Server {
    fn of(config: &Config, i: usize) -> Option<Self> {
        let (hosts, addresses) = (config.get_hosts(), config.get_hostaddrs());
        let count = hosts.len().max(addresses.len());
        let ports = config.get_ports();
        let disagree = !hosts.is_empty() && !addresses.is_empty() && hosts.len() != addresses.len();
        if disagree || (ports.len() > 1 && ports.len() != count) {
            return None;
        }
        let name = match hosts.get(i) {
            Some(Host::Tcp(name)) => Some(name.clone()),
            None => None,
            #[cfg(unix)]
            Some(Host::Unix(_)) => return None,
        };
        let address = addresses.get(i).map(ToString::to_string);
        Some(Self {
            host: address.or_else(|| name.clone())?,
            name,
            port: ports.get(i).or(ports.first()).copied().unwrap_or(5432),
        })
    }

    async fn addresses(&self, config: &Config) -> io::Result<Vec<SocketAddr>> {
        let found: Vec<_> = lookup_host((&*self.host, self.port)).await?.collect();
        match found.is_empty() {
            true => Err(io::Error::other("could not resolve any addresses")),
            false => Ok(shuffled(found, config)),
        }
    }

    /// The same configuration, for this server in this address and no other.
    fn only(&self, all: &Config, address: SocketAddr) -> Config {
        let mut one = without_servers(all);
        if let Some(name) = &self.name {
            one.host(name);
        }
        one.hostaddr(address.ip()).port(self.port);
        one
    }
}

/// Everything but where to connect.
fn without_servers(all: &Config) -> Config {
    let mut one = Config::new();
    if let Some(user) = all.get_user() {
        one.user(user);
    }
    if let Some(password) = all.get_password() {
        one.password(password);
    }
    if let Some(name) = all.get_dbname() {
        one.dbname(name);
    }
    if let Some(options) = all.get_options() {
        one.options(options);
    }
    if let Some(name) = all.get_application_name() {
        one.application_name(name);
    }
    if let Some(limit) = all.get_connect_timeout() {
        one.connect_timeout(*limit);
    }
    if let Some(limit) = all.get_tcp_user_timeout() {
        one.tcp_user_timeout(*limit);
    }
    if let Some(interval) = all.get_keepalives_interval() {
        one.keepalives_interval(interval);
    }
    if let Some(retries) = all.get_keepalives_retries() {
        one.keepalives_retries(retries);
    }
    one.keepalives(all.get_keepalives())
        .keepalives_idle(all.get_keepalives_idle())
        .ssl_mode(all.get_ssl_mode())
        .ssl_negotiation(all.get_ssl_negotiation())
        .channel_binding(all.get_channel_binding())
        .target_session_attrs(all.get_target_session_attrs())
        .load_balance_hosts(all.get_load_balance_hosts());
    one
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERYTHING: &str = "user=ana password=x dbname=app options='-c a=b' application_name=y \
        sslmode=require connect_timeout=3 tcp_user_timeout=4 keepalives=0 keepalives_idle=5 \
        keepalives_interval=6 keepalives_retries=7 target_session_attrs=read-write \
        channel_binding=require load_balance_hosts=random sslnegotiation=direct";

    #[test]
    fn choosing_one_address_changes_nothing_else() {
        let all: Config = format!("host=uno,dos port=1,2 {EVERYTHING}")
            .parse()
            .unwrap();
        let server = Server::of(&all, 1).unwrap();
        let one = server.only(&all, "10.0.0.2:2".parse().unwrap());
        let expected = format!("host=dos hostaddr=10.0.0.2 port=2 {EVERYTHING}");
        assert_eq!(one, expected.parse().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_goes_alone_as_well() {
        let all: Config = format!("host=uno,/run/pg port=1,2 {EVERYTHING}")
            .parse()
            .unwrap();
        let expected = format!("host=/run/pg port=2 {EVERYTHING}");
        assert_eq!(only_socket(&all, 1), Some(expected.parse().unwrap()));
        assert_eq!(only_socket(&all, 0), None);
    }

    #[test]
    fn what_does_not_add_up_is_left_to_the_library() {
        for text in [
            "host=uno,dos hostaddr=10.0.0.1 user=u",
            "host=a,b,c port=1,2 user=u",
        ] {
            assert!(Server::of(&text.parse().unwrap(), 0).is_none(), "{text}");
        }
        let found = Server::of(&"hostaddr=10.0.0.5 user=u".parse().unwrap(), 0).unwrap();
        assert_eq!(
            (found.name, &*found.host, found.port),
            (None, "10.0.0.5", 5432)
        );
    }
}
