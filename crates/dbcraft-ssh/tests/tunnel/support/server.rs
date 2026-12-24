use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dbcraft_ssh::HostTrust;
use russh::keys::{PrivateKey, PublicKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Response, Session};
use russh::{Channel, ChannelOpenFailure, MethodKind, MethodSet};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::{keys, MemoryStore, PASSWORD, USER};

/// What the server accepts and where it can get to.
#[derive(Default)]
pub struct Setup {
    pub host_keys: Vec<PrivateKey>,
    pub methods: Vec<MethodKind>,
    pub authorized_key: Option<PublicKey>,
    /// Asks for a second factor after the password.
    pub second_factor: bool,
    /// Names only this server can resolve.
    pub names: HashMap<String, String>,
    pub forbids_forwarding: bool,
}

pub struct TestServer {
    pub port: u16,
    pub host_key: PublicKey,
    accepting: JoinHandle<()>,
    log: Arc<Mutex<Vec<String>>>,
    sessions: Arc<Mutex<Vec<JoinHandle<()>>>>,
    active: watch::Receiver<usize>,
}

impl TestServer {
    pub async fn start(mut setup: Setup) -> Self {
        if setup.host_keys.is_empty() {
            setup.host_keys.push(keys::ed25519());
        }
        if setup.methods.is_empty() {
            setup.methods = vec![MethodKind::Password, MethodKind::PublicKey];
        }
        let mut config = server::Config::default();
        config.keys = setup.host_keys.clone();
        config.methods = MethodSet::from(&setup.methods[..]);
        config.auth_rejection_time = Duration::from_millis(5);
        let (config, host_key) = (Arc::new(config), setup.host_keys[0].public_key().clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (count, active) = watch::channel(0);
        let (setup, count) = (Arc::new(setup), Arc::new(count));
        let log = Arc::new(Mutex::new(Vec::new()));
        let sessions = Arc::new(Mutex::new(Vec::new()));

        let accepting = tokio::spawn({
            let (log, sessions) = (Arc::clone(&log), Arc::clone(&sessions));
            async move {
                while let Ok((socket, _)) = listener.accept().await {
                    let handler = Connection {
                        setup: Arc::clone(&setup),
                        log: Arc::clone(&log),
                    };
                    let (config, active) = (Arc::clone(&config), Active::new(&count));
                    // Run here, and not in a task of `russh`, so that aborting cuts the socket.
                    sessions.lock().unwrap().push(tokio::spawn(async move {
                        let _active = active;
                        if let Ok((_, session)) =
                            server::start_stream(config, socket, handler).await
                        {
                            let _ = session.await;
                        }
                    }));
                }
            }
        });
        Self {
            port,
            host_key,
            accepting,
            log,
            sessions,
            active,
        }
    }

    pub fn trust(&self) -> HostTrust {
        MemoryStore::trusting("127.0.0.1", self.port, keys::fingerprint(&self.host_key))
    }

    /// Everything clients did: `password`, `publickey ssh-ed25519`, `open host:port`...
    pub fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    /// Cuts every connection without a word, as if the machine had lost power.
    pub fn crash(&self) {
        for session in self.sessions.lock().unwrap().drain(..) {
            session.abort();
        }
    }

    pub async fn wait_until_idle(&self) {
        super::soon(self.active.clone().wait_for(|count| *count == 0))
            .await
            .unwrap();
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.accepting.abort();
        self.crash();
    }
}

struct Active(Arc<watch::Sender<usize>>);

impl Active {
    fn new(count: &Arc<watch::Sender<usize>>) -> Self {
        count.send_modify(|n| *n += 1);
        Self(Arc::clone(count))
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

struct Connection {
    setup: Arc<Setup>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Connection {
    fn record(&self, event: impl Into<String>) {
        self.log.lock().unwrap().push(event.into());
    }

    fn answer(&self, accepted: bool) -> Auth {
        if !accepted {
            return Auth::reject();
        }
        if self.setup.second_factor {
            return Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(&[MethodKind::KeyboardInteractive][..])),
                partial_success: true,
            };
        }
        Auth::Accept
    }

    fn is_authorized(&self, user: &str, key: &PublicKey) -> bool {
        let authorized = self.setup.authorized_key.as_ref();
        user == USER && authorized.is_some_and(|k| k.key_data() == key.key_data())
    }
}

impl server::Handler for Connection {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, russh::Error> {
        self.record("password");
        Ok(self.answer(user == USER && password == PASSWORD))
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, russh::Error> {
        let Some(mut answers) = response else {
            return Ok(Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: vec![("Password: ".into(), false)].into(),
            });
        };
        self.record("keyboard-interactive");
        let right = answers.next().is_some_and(|a| a == PASSWORD.as_bytes());
        Ok(self.answer(user == USER && right))
    }

    async fn auth_publickey_offered(
        &mut self,
        user: &str,
        offer: server::PublicKeyOffer<'_>,
    ) -> Result<Auth, russh::Error> {
        Ok(match self.is_authorized(user, offer.public_key) {
            true => Auth::Accept,
            false => Auth::reject(),
        })
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, russh::Error> {
        self.record(format!("publickey {}", key.algorithm));
        Ok(self.answer(self.is_authorized(user, key.public_key)))
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _originator: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), russh::Error> {
        self.record(format!("open {host}:{port}"));
        if self.setup.forbids_forwarding {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        let address = self.setup.names.get(host).cloned();
        let address = address.unwrap_or_else(|| format!("{host}:{port}"));
        // In its own task: a slow destination must not stop the rest of the session.
        tokio::spawn(async move {
            let Ok(mut target) = TcpStream::connect(address).await else {
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
                return;
            };
            reply.accept().await;
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut target).await;
        });
        Ok(())
    }
}
