//! Every use of the vault is a place where the program can end, the vault can fail, or somebody
//! else can do something. Whatever happens, a password never goes to a server that is not its
//! own, and what the user is told is what happened.
use std::collections::HashSet;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use dbcraft_core::{ConnectionConfig, SshAuthMethod, SshConfig};
use uuid::Uuid;

use crate::secrets::{MemorySecretStore, SecretStore};
use crate::{AppStore, StorageError};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    Nothing,
    /// Another window looks at every step.
    Look,
    Fail,
    EndBefore,
    EndAfter,
}

type Meanwhile = Box<dyn FnMut(usize) + Send>;

#[derive(Default)]
struct Plan {
    step: usize,
    cut: Option<(usize, Cut)>,
    /// Called before each step, with its number.
    meanwhile: Option<Meanwhile>,
}

#[derive(Default)]
struct Vault {
    inner: MemorySecretStore,
    /// Only of the window being watched. The others use `inner`.
    plan: Mutex<Plan>,
}

impl Vault {
    fn step<T>(&self, use_it: impl FnOnce() -> T) -> Result<T, StorageError> {
        let (step, cut, meanwhile) = {
            let mut plan = self.plan.lock().unwrap();
            plan.step += 1;
            (plan.step - 1, plan.cut, plan.meanwhile.take())
        };
        if let Some(mut meanwhile) = meanwhile {
            meanwhile(step);
            self.plan.lock().unwrap().meanwhile = Some(meanwhile);
        }
        let cut = cut.filter(|(at, _)| *at == step).map(|(_, cut)| cut);
        let end = || resume_unwind(Box::new("the program ends"));
        match cut {
            Some(Cut::Fail) => return Err(StorageError::Secret("denegado".into())),
            Some(Cut::EndBefore) => end(),
            _ => {}
        }
        let done = use_it();
        if cut == Some(Cut::EndAfter) {
            end();
        }
        Ok(done)
    }
}

impl SecretStore for Vault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.step(|| self.inner.set_secret(account, secret))?
    }
    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.step(|| self.inner.get_secret(account))?
    }
    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.step(|| self.inner.delete_secret(account))?
    }
}

/// The same vault, seen by another window.
struct Other(Arc<Vault>);

impl SecretStore for Other {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.0.inner.set_secret(account, secret)
    }
    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.0.inner.get_secret(account)
    }
    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.0.inner.delete_secret(account)
    }
}

struct Bench {
    folder: PathBuf,
    vault: Arc<Vault>,
    id: Uuid,
}

impl Bench {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("dbcraft-steps-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        Self {
            folder,
            vault: Arc::default(),
            id: Uuid::new_v4(),
        }
    }

    fn watched(&self) -> AppStore {
        AppStore::open_as_guest(&self.folder.join("db.sqlite"), self.vault.clone()).unwrap()
    }

    fn other(&self) -> AppStore {
        let vault = Arc::new(Other(self.vault.clone()));
        AppStore::open_at_path(&self.folder.join("db.sqlite"), vault).unwrap()
    }

    /// Runs `action` in the watched window, with `plan`. Returns how many steps there were.
    fn run<T>(
        &self,
        plan: Plan,
        action: impl FnOnce(&AppStore) -> Result<T, StorageError>,
    ) -> (Outcome, usize) {
        let store = self.watched();
        *self.vault.plan.lock().unwrap() = plan;
        let result = catch_unwind(AssertUnwindSafe(|| action(&store).map(drop)));
        let steps = std::mem::take(&mut *self.vault.plan.lock().unwrap()).step;
        let outcome = match result {
            Ok(Ok(())) => Outcome::Done,
            Ok(Err(err)) => Outcome::Told(err),
            Err(_) => Outcome::Ended,
        };
        (outcome, steps)
    }

    fn config(&self, host: &str, tunnel: Option<&str>, typed: bool) -> ConnectionConfig {
        let password = typed.then(|| format!("de-{host}"));
        let mut config = ConnectionConfig::postgres(host, host, 5432, "app", "ana", password);
        config.id = self.id;
        config.ssh = tunnel.map(|server| SshConfig {
            host: server.to_string(),
            port: 22,
            username: "ana".to_string(),
            auth: SshAuthMethod::Password,
        });
        config.ssh_secret = tunnel
            .filter(|_| typed)
            .map(|server| format!("de-{server}"));
        config
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[derive(Debug)]
enum Outcome {
    Done,
    Told(StorageError),
    Ended,
}

type Reached = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn reached(config: &ConnectionConfig) -> Reached {
    let server = config.ssh.as_ref().map(|ssh| ssh.host.clone());
    let (password, secret) = (config.password.clone(), config.ssh_secret.clone());
    (config.host.clone(), server, password, secret)
}

/// Where a window that opens the connection now would go, and with what.
fn look(store: &AppStore) -> Result<Reached, StorageError> {
    let shown = store.list_connections()?.remove(0);
    store.resolve_saved(&shown).map(|ready| reached(&ready))
}

const TUNNELS: [Option<&str>; 3] = [None, Some("uno"), Some("dos")];

/// From which tunnel to which one, whether the secrets are typed, and whether the server stays.
type Change = (Option<&'static str>, Option<&'static str>, bool, bool);

/// Most of the time goes to the disk, so several changes are tried at once. Returns how many
/// cases there were.
fn for_each_change(cases: impl Fn(Change) -> usize + Sync) -> usize {
    std::thread::scope(|scope| {
        let changes = changes();
        let parts = changes.chunks(4).map(|part| {
            let (part, cases) = (part.to_vec(), &cases);
            scope.spawn(move || part.into_iter().map(cases).sum::<usize>())
        });
        let running: Vec<_> = parts.collect();
        running.into_iter().map(|part| part.join().unwrap()).sum()
    })
}

fn changes() -> Vec<Change> {
    let mut changes = Vec::new();
    for from in [None, Some("uno")] {
        for to in TUNNELS {
            for typed in [true, false] {
                changes.extend([true, false].map(|same_host| (from, to, typed, same_host)));
            }
        }
    }
    changes
}

#[test]
fn a_save_cut_at_any_step_never_mixes_two_versions() {
    let cases = for_each_change(|(from, to, typed, same_host)| {
        let mut cases = 0;
        let cuts = [
            Cut::Nothing,
            Cut::Look,
            Cut::Fail,
            Cut::EndBefore,
            Cut::EndAfter,
        ];
        for cut in cuts {
            for at in 0.. {
                let bench = Bench::new();
                let store = bench.other();
                let old = bench.config("viejo", from, true);
                store.save_connection(&old).unwrap();
                let host = if same_host { "viejo" } else { "nuevo" };
                let new = bench.config(host, to, typed);
                let mut expected = new.clone();
                if !typed {
                    expected.password.clone_from(&old.password);
                    if from.is_some() && to.is_some() {
                        expected.ssh_secret.clone_from(&old.ssh_secret);
                    }
                }
                let read = store.saved_at(bench.id).unwrap();
                let (window, seen) = (bench.other(), Arc::new(Mutex::new(Vec::new())));
                let seen_by_other = seen.clone();
                let look_meanwhile = move |_| seen_by_other.lock().unwrap().push(look(&window));
                let plan = Plan {
                    cut: Some((at, cut)),
                    meanwhile: (cut == Cut::Look).then(|| Box::new(look_meanwhile) as Meanwhile),
                    ..Plan::default()
                };
                let (outcome, steps) =
                    bench.run(plan, |s| s.save_connection_over(&new, read.as_ref()));
                let case = format!("{from:?} -> {to:?} {typed} {same_host} {cut:?} {at}");
                cases += 1;
                for seen in seen.lock().unwrap().drain(..) {
                    match seen {
                        Ok(seen) => {
                            assert!(
                                [reached(&old), reached(&expected)].contains(&seen),
                                "{case}"
                            );
                        }
                        Err(StorageError::ConnectionBusy | StorageError::ConnectionChanged) => {}
                        Err(err) => panic!("{case}: {err}"),
                    }
                }

                // In this window, and after starting again.
                for store in [store, bench.other()] {
                    match (look(&store), &outcome) {
                        (Ok(now), Outcome::Done) => assert_eq!(now, reached(&expected), "{case}"),
                        (Ok(now), Outcome::Told(StorageError::Secret(_))) => {
                            assert_eq!(now, reached(&old), "{case}");
                        }
                        (Ok(now), Outcome::Ended) => {
                            assert!([reached(&old), reached(&expected)].contains(&now), "{case}");
                        }
                        (
                            Err(StorageError::ConnectionUnsettled),
                            Outcome::Ended | Outcome::Told(StorageError::SavedHalfway(_)),
                        ) => {}
                        (now, told) => panic!("{case}: {now:?} but {told:?}"),
                    }
                }
                // Nothing is left behind once it starts again.
                if matches!(outcome, Outcome::Done) {
                    let unused = match to {
                        Some(_) => format!("conn:{}", bench.id),
                        None => format!("tunnel-database:{}", bench.id),
                    };
                    let left = bench.vault.inner.get_secret(&unused).unwrap();
                    assert_eq!(left, None, "{case}");
                }
                if at >= steps || matches!(cut, Cut::Nothing | Cut::Look) {
                    break;
                }
            }
        }
        cases
    });
    assert_eq!(cases, 264);
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Save(Option<&'static str>),
    Rename,
    Group,
    Delete,
}

impl Action {
    fn config(self, bench: &Bench, shown: &ConnectionConfig) -> Option<ConnectionConfig> {
        match self {
            Self::Save(tunnel) => Some(bench.config("otra-ventana", tunnel, true)),
            Self::Rename => {
                let mut renamed = shown.clone();
                renamed.name = "otro nombre".into();
                Some(renamed)
            }
            Self::Group | Self::Delete => None,
        }
    }
}

const ACTIONS: [Action; 6] = [
    Action::Save(None),
    Action::Save(Some("uno")),
    Action::Save(Some("tres")),
    Action::Rename,
    Action::Group,
    Action::Delete,
];

/// While a window saves, another one with the same data does something at one of its steps, and
/// looks at every step from then on. Then the first one repeats what it was doing.
#[test]
fn two_windows_interleaved_at_any_step_never_mix_two_versions() {
    let cases = for_each_change(|(from, to, typed, same_host)| {
        let mut cases = 0;
        for action in ACTIONS {
            for at in 0.. {
                let bench = Bench::new();
                let store = bench.other();
                let old = bench.config("viejo", from, true);
                store.save_connection(&old).unwrap();
                let read = store.saved_at(bench.id).unwrap();
                let shown = store.list_connections().unwrap().remove(0);
                let host = if same_host { "viejo" } else { "nuevo" };
                let new = bench.config(host, to, typed);
                let theirs = action.config(&bench, &shown);

                let case = format!("{from:?} -> {to:?} {typed} {same_host} {action:?} {at}");
                let seen = Arc::new(Mutex::new(Vec::new()));
                let done = Arc::new(Mutex::new(None));
                let (seen_by_other, done_by_other) = (seen.clone(), done.clone());
                let (read_there, id) = (read.clone(), bench.id);
                let act = move |store: &AppStore| {
                    let read = read_there.as_ref();
                    match (&action, &theirs) {
                        (Action::Delete, _) => store.delete_connection_over(id, read),
                        (_, Some(config)) => store.save_connection_over(config, read).map(drop),
                        _ => store.move_connection_to_group(id, Some("Local")).map(drop),
                    }
                };
                let window = bench.other();
                let meanwhile = move |step| {
                    if step == at {
                        *done_by_other.lock().unwrap() = Some(act(&window));
                    }
                    if step >= at {
                        seen_by_other.lock().unwrap().push(look(&window));
                    }
                };
                let plan = Plan {
                    meanwhile: Some(Box::new(meanwhile)),
                    ..Plan::default()
                };
                let (outcome, steps) =
                    bench.run(plan, |s| s.save_connection_over(&new, read.as_ref()));
                if at >= steps {
                    break;
                }
                cases += 1;

                // The other one was told that it could not be, and so nothing of it is there.
                let told = done.lock().unwrap().take().unwrap();
                assert!(
                    matches!(told, Err(StorageError::ConnectionBusy)),
                    "{case}: {told:?}"
                );
                assert!(matches!(outcome, Outcome::Done), "{case}: {outcome:?}");
                let now = look(&store).unwrap();
                assert_eq!(
                    (&now.0, &now.1),
                    (&new.host, &to.map(String::from)),
                    "{case}"
                );
                for seen in seen.lock().unwrap().drain(..) {
                    match seen {
                        Ok(seen) => assert!([reached(&old), now.clone()].contains(&seen), "{case}"),
                        Err(StorageError::ConnectionBusy | StorageError::ConnectionChanged) => {}
                        Err(err) => panic!("{case}: {err}"),
                    }
                }
            }
        }
        cases
    });
    assert_eq!(cases, 288);
}

/// The other window is quicker: it ends before the first one begins, or in between its attempts.
#[test]
fn a_window_that_arrives_late_changes_nothing() {
    for_each_change(|(from, to, typed, _)| {
        for action in ACTIONS {
            let bench = Bench::new();
            let store = bench.other();
            store
                .save_connection(&bench.config("viejo", from, true))
                .unwrap();
            let read = store.saved_at(bench.id).unwrap();
            let shown = store.list_connections().unwrap().remove(0);
            let other = bench.other();
            match action.config(&bench, &shown) {
                Some(config) => drop(other.save_connection_over(&config, read.as_ref()).unwrap()),
                None if matches!(action, Action::Delete) => {
                    other
                        .delete_connection_over(bench.id, read.as_ref())
                        .unwrap();
                }
                None => drop(other.move_connection_to_group(bench.id, Some("x")).unwrap()),
            }
            let before = other.list_connections().unwrap();
            let secrets = before.first().map(|_| look(&other).unwrap());

            let late = bench.config("nuevo", to, typed);
            let (outcome, steps) = bench.run(Plan::default(), |s| {
                s.save_connection_over(&late, read.as_ref())
            });
            let is_told = matches!(outcome, Outcome::Told(StorageError::ConnectionChanged));
            assert!(is_told && steps == 0, "{action:?}: {outcome:?}");
            let after = other.list_connections().unwrap();
            assert_eq!(format!("{after:?}"), format!("{before:?}"));
            assert_eq!(before.first().map(|_| look(&other).unwrap()), secrets);
        }
        ACTIONS.len()
    });
}

#[test]
fn a_deletion_that_fails_says_whether_something_was_lost() {
    for tunnel in [None, Some("uno")] {
        // The first step only looks whether there is something to lose.
        for at in 1..5 {
            let bench = Bench::new();
            let store = bench.other();
            let config = bench.config("viejo", tunnel, true);
            store.save_connection(&config).unwrap();
            let read = store.saved_at(bench.id).unwrap();
            let plan = Plan {
                cut: Some((at, Cut::Fail)),
                ..Plan::default()
            };
            let (outcome, _) =
                bench.run(plan, |s| s.delete_connection_over(bench.id, read.as_ref()));
            let is_whole = look(&store).unwrap() == reached(&config);
            match outcome {
                Outcome::Told(StorageError::Secret(_)) => assert!(at == 1 && is_whole),
                Outcome::Told(StorageError::DeletedHalfway(_)) => assert!(at > 1 && !is_whole),
                other => panic!("{tunnel:?} {at}: {other:?}"),
            }
            store.delete_connection(bench.id).unwrap();
            let accounts = ["conn", "tunnel-database", "ssh-password", "ssh-passphrase"];
            let accounts: HashSet<_> = accounts.map(|a| format!("{a}:{}", bench.id)).into();
            for account in accounts {
                assert_eq!(bench.vault.inner.get_secret(&account).unwrap(), None);
            }
        }
    }
}

#[test]
fn a_deletion_that_fails_without_secrets_does_not_say_that_one_was_lost() {
    /// Fails with the second one that it is asked to delete.
    struct Failing(MemorySecretStore, AtomicUsize);
    impl SecretStore for Failing {
        fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
            self.0.set_secret(account, secret)
        }
        fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
            self.0.get_secret(account)
        }
        fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
            match self.1.fetch_add(1, Ordering::Relaxed) {
                1 => Err(StorageError::Secret("denegado".to_string())),
                _ => self.0.delete_secret(account),
            }
        }
    }
    for (password, is_lost) in [(None, false), (Some("clave".to_string()), true)] {
        let secrets = Arc::new(Failing(MemorySecretStore::new(), AtomicUsize::new(10)));
        let dir = Bench::new();
        let store =
            AppStore::open_at_path(&dir.folder.join("otro.sqlite"), secrets.clone()).unwrap();
        let config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", password);
        store.save_connection(&config).unwrap();
        secrets.1.store(0, Ordering::Relaxed);
        let err = store.delete_connection(config.id).unwrap_err();
        let says_so = matches!(err, StorageError::DeletedHalfway(_));
        assert_eq!(says_so, is_lost, "{err}");
    }
}

#[test]
fn a_tunnel_removed_without_its_password_is_saved_and_the_next_start_ends_it() {
    let bench = Bench::new();
    let store = bench.other();
    store
        .save_connection(&bench.config("viejo", Some("uno"), true))
        .unwrap();
    let read = store.saved_at(bench.id).unwrap();
    let direct = bench.config("nuevo", None, true);
    // Sets the new one, deletes that of the tunnel and fails with the last one.
    let plan = Plan {
        cut: Some((2, Cut::Fail)),
        ..Plan::default()
    };
    let mut saved = None;
    let (outcome, _) = bench.run(plan, |s| {
        saved = Some(s.save_connection_over(&direct, read.as_ref())?);
        Ok(())
    });
    assert!(matches!(outcome, Outcome::Done), "{outcome:?}");
    assert!(saved.unwrap().has_leftovers);
    assert_eq!(look(&store).unwrap(), reached(&direct));
    let left = format!("tunnel-database:{}", bench.id);
    assert!(bench.vault.inner.get_secret(&left).unwrap().is_some());

    let next = bench.other();
    assert_eq!(bench.vault.inner.get_secret(&left).unwrap(), None);
    assert_eq!(look(&next).unwrap(), reached(&direct));
    assert_eq!(next.protect_without_vault(), None, "nothing else to do");
}
