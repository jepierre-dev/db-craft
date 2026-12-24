//! The whole update against a local server: from the list of versions to the replaced programs.

mod common;

use std::future::Future;
use std::time::Duration;

use common::packages::file;
use common::server::Answer;
use common::{sign, sums, Running, World, HANGS, LIST};
use dbcraft_update::{watch, Obstacle, Outcome, Source, Stage, UpdateError, Updater, Version, Way};

const NEW: Version = Version::new(0, 5, 0);
const INSTALLED: Outcome = Outcome {
    already: false,
    server: true,
};

fn block_on<T>(work: impl Future<Output = T>) -> T {
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    runtime.enable_all().build().unwrap().block_on(work)
}

fn install(updater: &Updater) -> Result<Outcome, UpdateError> {
    let (_keep, cancel) = watch::channel(false);
    block_on(updater.install(&NEW, cancel, |_| {}))
}

/// The first start of the new version.
fn open_new(world: &World) {
    let app = Some(world.installed("dbcraft"));
    Updater::new(NEW, app, world.source()).tidy().unwrap();
}

/// The update fails and leaves no trace.
fn fails(world: &World) -> UpdateError {
    let before = world.files();
    let err = install(&world.updater()).unwrap_err();
    assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"], "{err}");
    assert_eq!(world.files(), before, "{err}");
    err
}

#[test]
fn finds_downloads_checks_and_replaces() {
    let world = World::new();
    let updater = world.updater();
    let release = block_on(updater.newest())
        .unwrap()
        .expect("a newer version");
    assert_eq!(release.version, NEW);
    assert!(release.notes.contains("Novedades"));
    assert_eq!(updater.way(), Way::Install);

    let mut stages = Vec::new();
    let (_keep, cancel) = watch::channel(false);
    let outcome = block_on(updater.install(&release.version, cancel, |s| stages.push(s)));
    assert_eq!(outcome.unwrap(), INSTALLED);
    assert_eq!(world.installed_versions(), ["0.5.0", "0.5.0"]);
    assert_eq!(stages.pop(), Some(Stage::Installing));
    assert_eq!(stages.pop(), Some(Stage::Trying));
    let Some(Stage::Downloading { done, total }) = stages.last() else {
        panic!("no progress");
    };
    assert_eq!(Some(*done), *total);

    // Another window that is still in the old version.
    assert!(install(&updater).unwrap().already);
    open_new(&world);
    assert!(!world.files().iter().any(|name| name.starts_with('.')));
}

#[test]
fn says_nothing_about_who_asks() {
    let world = World::new();
    block_on(world.updater().newest()).unwrap();
    install(&world.updater()).unwrap();
    let requests = world.server.requests();
    assert_eq!(requests.len(), 5);
    for request in requests {
        let mut headers: Vec<_> = request.lines().skip(1).filter(|l| !l.is_empty()).collect();
        headers.retain(|line| !line.starts_with("Host: "));
        let expected = [
            "User-Agent: dbcraft",
            "Accept: */*",
            "Accept-Encoding: identity",
            "Connection: close",
        ];
        assert_eq!(headers, expected);
    }
}

#[test]
fn a_running_server_goes_on_and_its_path_is_the_same() {
    let world = World::new();
    let mut server = Running::start(&world.installed("dbcraft-mcp"));
    let mut app = Running::start(&world.installed("dbcraft"));
    install(&world.updater()).unwrap();
    assert!(server.is_alive() && app.is_alive());
    assert_eq!(world.installed_versions(), ["0.5.0", "0.5.0"]);
    drop(app);

    // What is still running may not be deleted yet, and the next update does not mind.
    open_new(&world);
    assert!(server.is_alive());
    assert!(install(&world.updater()).unwrap().already);
    drop(server);
    open_new(&world);
    assert_eq!(world.files().len(), 2, "{:?}", world.files());
}

#[test]
fn two_updates_in_a_row_with_the_first_server_still_running() {
    let mut world = World::new();
    let mut server = Running::start(&world.installed("dbcraft-mcp"));
    install(&world.updater()).unwrap();
    let mut second = Running::start(&world.installed("dbcraft-mcp"));
    world.version = "0.6.0".to_string();
    world.publish(&world.good_package("0.6.0"));
    let (_keep, cancel) = watch::channel(false);
    let version = Version::new(0, 6, 0);
    block_on(world.updater().install(&version, cancel, |_| {})).unwrap();
    assert_eq!(world.installed_versions(), ["0.6.0", "0.6.0"]);
    assert!(server.is_alive() && second.is_alive());
}

#[test]
fn a_server_that_was_deleted_does_not_come_back() {
    let world = World::new();
    std::fs::remove_file(world.installed("dbcraft-mcp")).unwrap();
    assert!(!install(&world.updater()).unwrap().server);
    open_new(&world);
    assert_eq!(world.files().len(), 1);
}

#[test]
fn without_a_good_signature_the_package_is_not_even_asked_for() {
    let world = World::new();
    let name = world.package_name();
    let bytes = world.good_package("0.5.0");
    let signature = world.asset("SHA256SUMS.txt.sig");

    world.answer(&signature, Answer::status(404));
    assert!(matches!(fails(&world), UpdateError::NotSigned));
    world.answer(&signature, Answer::ok(sign(b"something else")));
    assert!(matches!(fails(&world), UpdateError::BadSignature));
    // An old release with the name of a new one.
    world.publish_sums(&sums("0.3.0", &name, &bytes));
    assert!(matches!(fails(&world), UpdateError::OtherVersion));
    world.publish_sums(&sums("0.5.0", "another.zip", &bytes));
    assert!(matches!(fails(&world), UpdateError::NotListed));
    let requests = world.server.requests();
    assert!(!requests.iter().any(|request| request.contains(&name)));
}

#[test]
fn a_package_that_is_not_the_signed_one_is_rejected() {
    let world = World::new();
    let mut bytes = world.good_package("0.5.0");
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    world.publish_package(Answer::ok(bytes));
    assert!(matches!(fails(&world), UpdateError::BadSum));
}

#[test]
fn a_cut_download_is_noticed() {
    let world = World::new();
    for chunked in [false, true] {
        for cut_at in [0, 50] {
            world.publish_package(Answer {
                cut_at: Some(cut_at),
                chunked,
                ..Answer::ok(world.good_package("0.5.0"))
            });
            let err = fails(&world);
            assert!(matches!(err, UpdateError::Truncated), "{err:?}");
        }
    }
}

#[test]
fn a_redirect_to_another_host_is_not_followed() {
    let world = World::new();
    for to in [
        "https://evil.test/package",
        "http://github.com/package",
        "https://github.com.evil.test/package",
    ] {
        world.answer(&world.asset(&world.package_name()), Answer::redirect(to));
        assert!(matches!(fails(&world), UpdateError::OtherHost(_)), "{to}");
    }
    let to_itself = format!("https://{}", world.asset(&world.package_name()));
    let itself = Answer::redirect(&to_itself);
    world.answer(&world.asset(&world.package_name()), itself);
    assert!(matches!(fails(&world), UpdateError::Protocol(_)));
}

#[test]
fn a_signed_package_with_a_hostile_path_is_rejected() {
    let world = World::new();
    let mut entries = vec![file("../../evil.txt", b"evil")];
    entries.push(world.entry("dbcraft", b"x"));
    world.publish(&world.pack(&entries));
    assert!(matches!(fails(&world), UpdateError::BadPackage(_)));
    assert!(!world.dir.0.join("../evil.txt").exists());
}

#[test]
fn programs_that_do_not_run_or_lie_are_not_installed() {
    let world = World::new();
    // Signed, but built from another version.
    world.publish(&world.good_package("0.4.9"));
    assert!(matches!(fails(&world), UpdateError::DoesNotRun));
    let names = ["dbcraft-mcp", "dbcraft"];
    let names = names.map(|name| format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let garbage = names.map(|name| world.entry(&name, b"for another system"));
    world.publish(&world.pack(&garbage));
    assert!(matches!(fails(&world), UpdateError::DoesNotRun));
}

#[test]
fn cancelling_stops_a_download_that_does_not_advance() {
    let world = World::new();
    world.publish_package(Answer {
        stop_at: Some(100),
        ..Answer::ok(world.good_package("0.5.0"))
    });
    let updater = world.updater();
    let (tx, cancel) = watch::channel(false);
    let mut tx = Some(tx);
    let mut cancelled = None;
    let result = block_on(updater.install(&NEW, cancel, |stage| {
        if matches!(stage, Stage::Downloading { done, .. } if done > 0) {
            tx.take().map(|tx| tx.send(true));
            cancelled.get_or_insert_with(std::time::Instant::now);
        }
    }));
    assert!(matches!(result, Err(UpdateError::Cancelled)));
    assert!(cancelled.unwrap().elapsed().as_secs() < 5);
    assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"]);
    assert_eq!(world.files().len(), 2);
}

#[test]
fn never_installs_an_older_version() {
    let world = World::new();
    let updater = Updater::new(NEW, Some(world.installed("dbcraft")), world.source());
    assert_eq!(block_on(updater.newest()).unwrap(), None);
    assert!(matches!(install(&updater), Err(UpdateError::OtherVersion)));
    assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"]);
}

#[test]
fn problems_of_the_list_are_told() {
    let world = World::new();
    let newest = || block_on(world.updater().newest()).unwrap_err();
    world.answer(LIST, Answer::status(403));
    assert!(matches!(newest(), UpdateError::Server(403, None)));
    let busy = Answer {
        retry_after: Some(90),
        ..Answer::status(429)
    };
    world.answer(LIST, busy);
    let wait = Some(Duration::from_secs(90));
    assert!(matches!(newest(), UpdateError::Server(429, w) if w == wait));
    world.answer(LIST, Answer::ok("<html>"));
    assert!(matches!(newest(), UpdateError::Protocol(_)));
    for chunked in [true, false] {
        world.answer(
            LIST,
            Answer {
                chunked,
                ..Answer::ok(vec![b' '; 3 * 1024 * 1024])
            },
        );
        assert!(matches!(newest(), UpdateError::TooLarge));
    }
    // Nobody listens there, as without network.
    let nowhere = Source {
        local: world.source().local.map(|(roots, mut address)| {
            address.set_port(1);
            (roots, address)
        }),
        ..world.source()
    };
    let offline = Updater::new(Version::new(0, 4, 0), None, nowhere);
    assert!(matches!(
        block_on(offline.newest()),
        Err(UpdateError::Network(_))
    ));
}

#[test]
fn a_certificate_of_nobody_is_not_trusted() {
    let world = World::new();
    let source = Source {
        local: Some((rustls::RootCertStore::empty(), world.server.address)),
        ..world.source()
    };
    let updater = Updater::new(Version::new(0, 4, 0), None, source);
    assert!(matches!(
        block_on(updater.newest()),
        Err(UpdateError::Network(_))
    ));
}

#[test]
fn without_a_key_or_an_installed_copy_there_is_only_the_page() {
    let world = World::new();
    let app = Some(world.installed("dbcraft"));
    let current = Version::new(0, 4, 0);
    let no_key = Source {
        keys: Vec::new(),
        ..world.source()
    };
    let updater = Updater::new(current.clone(), app, no_key);
    assert_eq!(updater.way(), Way::Page(Obstacle::NoKey));
    assert!(matches!(
        install(&updater),
        Err(UpdateError::NotInstallable)
    ));
    // It still finds out that there is a new one.
    assert!(block_on(updater.newest()).unwrap().is_some());

    let built = world.dir.0.join("dbcraft-ui");
    let updater = Updater::new(current, Some(built), world.source());
    assert_eq!(updater.way(), Way::Page(Obstacle::NotInstalled));
}

/// Until it is dropped, nobody can write in the folder.
struct Locked<'a>(&'a World);

impl<'a> Locked<'a> {
    fn new(world: &'a World) -> Self {
        Self::set(world, true);
        Self(world)
    }

    #[cfg(unix)]
    fn set(world: &World, locked: bool) {
        use std::os::unix::fs::PermissionsExt;
        let mode = if locked { 0o555 } else { 0o755 };
        let permissions = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&world.dir.0, permissions).unwrap();
    }

    #[cfg(windows)]
    fn set(world: &World, locked: bool) {
        // Everybody, by its number because its name depends on the language.
        let what = if locked {
            ["/deny", "*S-1-1-0:(WD,AD,DC)"]
        } else {
            ["/remove:d", "*S-1-1-0"]
        };
        let mut icacls = std::process::Command::new("icacls");
        let output = icacls.arg(&world.dir.0).args(what).output().unwrap();
        assert!(output.status.success());
    }
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        Self::set(self.0, false);
    }
}

#[test]
fn without_permission_it_neither_tries_nor_asks_for_more() {
    let world = World::new();
    let locked = Locked::new(&world);
    if std::fs::write(world.dir.0.join("x"), "").is_ok() {
        eprintln!("not tested: this user can write everywhere");
        return;
    }
    let updater = world.updater();
    assert_eq!(updater.way(), Way::Page(Obstacle::NoPermission));
    assert!(matches!(install(&updater), Err(UpdateError::NoPermission)));
    assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"]);
    drop(locked);
    assert_eq!(world.files().len(), 2);
    assert!(world.server.requests().is_empty());
}

/// Somebody has the app open without letting anybody move it: it fails after the server.
#[cfg(windows)]
#[test]
fn a_failure_after_the_first_program_puts_it_back() {
    use std::os::windows::fs::OpenOptionsExt;
    let world = World::new();
    let app = world.installed("dbcraft");
    const SHARE_READ: u32 = 1;
    let mut options = std::fs::File::options();
    let taken = options.read(true).share_mode(SHARE_READ).open(app).unwrap();
    let err = install(&world.updater()).unwrap_err();
    assert!(!matches!(err, UpdateError::NotRestored(_)), "{err}");
    drop(taken);
    assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"]);
    install(&world.updater()).unwrap();
    assert_eq!(world.installed_versions(), ["0.5.0", "0.5.0"]);
}

/// With a disk of 1 MB: `DBCRAFT_TEST_SMALL_DISK` is a folder of it.
#[test]
#[ignore = "needs a small disk"]
fn a_full_disk_leaves_everything_as_it_was() {
    let small = std::env::var_os("DBCRAFT_TEST_SMALL_DISK").expect("DBCRAFT_TEST_SMALL_DISK");
    let world = World::new();
    let folder = std::path::PathBuf::from(small).join("app");
    std::fs::create_dir(&folder).unwrap();
    for name in ["dbcraft", "dbcraft-mcp"] {
        let from = world.installed(name);
        std::fs::copy(&from, folder.join(from.file_name().unwrap())).unwrap();
    }
    // Noise, so that it cannot be compressed.
    let mut noise = 1_u32;
    let noise = std::iter::repeat_with(|| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (noise >> 24) as u8
    });
    let noise: Vec<u8> = noise.take(3_000_000).collect();
    world.publish(&world.pack(&[world.entry("dbcraft", &noise)]));
    let app = folder.join(world.installed("dbcraft").file_name().unwrap());
    let updater = Updater::new(Version::new(0, 4, 0), Some(app), world.source());
    let err = install(&updater).unwrap_err();
    assert!(matches!(err, UpdateError::NoSpace), "{err:?}");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    std::fs::remove_dir_all(folder).unwrap();
}

/// Something put there by anybody, or left by a disk that failed.
#[test]
fn without_a_key_what_is_in_the_folder_is_not_touched() {
    let world = World::new();
    std::fs::create_dir_all(world.kept()).unwrap();
    let app = world.installed("dbcraft");
    let planted = world.kept().join(app.file_name().unwrap());
    std::fs::write(&planted, "unsigned").unwrap();
    std::fs::write(world.kept().join("version.dll"), "unsigned").unwrap();
    let no_key = Source {
        keys: Vec::new(),
        ..world.source()
    };
    Updater::new(Version::new(0, 4, 0), Some(app), no_key)
        .tidy()
        .unwrap();
    assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"]);
    assert_eq!(world.files().len(), 3);
    assert!(planted.exists());

    // With a key, nothing that is not one of the programs can come out of there.
    world.updater().tidy().unwrap();
    assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"]);
    assert_eq!(world.files().len(), 2, "{:?}", world.files());
}

#[test]
fn the_previous_version_stays_until_the_new_one_has_opened() {
    let world = World::new();
    install(&world.updater()).unwrap();
    assert!(world.kept().exists());
    // Another window of the old version: it asks for the same, and it also tidies after starting.
    install(&world.updater()).unwrap();
    assert!(world.kept().exists());
    world.updater().tidy().unwrap();
    assert!(world.kept().exists());
    open_new(&world);
    assert_eq!(world.files().len(), 2, "{:?}", world.files());
}

/// The sum has to be of what is going to be opened, not of what arrived.
#[test]
fn a_package_that_changes_on_disk_is_not_installed() {
    let world = World::new();
    let changed = [
        world.entry("dbcraft-mcp", b"unsigned"),
        world.entry("dbcraft", b"unsigned"),
    ];
    let other = world.pack(&changed);
    let package = world.dir.0.join(".dbcraft-update").join("package");
    let (_keep, cancel) = watch::channel(false);
    let mut is_changed = false;
    let result = block_on(world.updater().install(&NEW, cancel, |stage| {
        if matches!(stage, Stage::Downloading { done, total } if Some(done) == total) {
            // Windows does not even let anybody write in it.
            is_changed = std::fs::write(&package, &other).is_ok();
        }
    }));
    if is_changed {
        assert!(matches!(result, Err(UpdateError::BadSum)), "{result:?}");
        assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"]);
    } else {
        result.unwrap();
        assert_eq!(world.installed_versions(), ["0.5.0", "0.5.0"]);
    }
    assert_eq!(is_changed, cfg!(unix));
}

#[test]
fn cancelling_works_while_a_new_program_does_not_answer() {
    let world = World::new();
    world.publish(&world.good_package(HANGS));
    let (tx, cancel) = watch::channel(false);
    let updater = world.updater();
    let (tell, stages) = std::sync::mpsc::channel();
    let install = std::thread::spawn(move || {
        block_on(updater.install(&NEW, cancel, |stage| tell.send(stage).unwrap()))
    });
    while stages.recv().unwrap() != Stage::Trying {}
    std::thread::sleep(Duration::from_secs(3));
    assert!(!install.is_finished());
    tx.send(true).unwrap();
    let cancelled = std::time::Instant::now();
    let result = install.join().unwrap();
    assert!(matches!(result, Err(UpdateError::Cancelled)), "{result:?}");
    assert!(cancelled.elapsed().as_secs() < 5);
    assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"]);
    assert_eq!(world.files().len(), 2, "{:?}", world.files());
}

/// It is how it was written when it was started, not how it is in the disk.
#[cfg(windows)]
#[test]
fn started_with_other_capitals_it_is_the_same_program() {
    let world = World::new();
    let app = world.dir.0.join("DBCraft.EXE");
    let updater = Updater::new(Version::new(0, 4, 0), Some(app), world.source());
    assert_eq!(updater.way(), Way::Install);
    install(&updater).unwrap();
    assert_eq!(world.installed_versions(), ["0.5.0", "0.5.0"]);
}

#[test]
fn a_download_that_advances_but_never_ends_is_given_up() {
    let world = World::new();
    world.publish_package(Answer {
        trickles: true,
        ..Answer::ok(world.good_package("0.5.0"))
    });
    let source = Source {
        patience: Duration::from_secs(2),
        ..world.source()
    };
    let app = Some(world.installed("dbcraft"));
    let updater = Updater::new(Version::new(0, 4, 0), app, source);
    let (_keep, cancel) = watch::channel(false);
    let mut advances = 0;
    let version = NEW;
    let result = block_on(async {
        let install = updater.install(&version, cancel, |stage| {
            advances += usize::from(matches!(stage, Stage::Downloading { done, .. } if done > 0));
        });
        tokio::time::timeout(Duration::from_secs(30), install).await
    });
    let err = result.expect("it goes on for ever").unwrap_err();
    assert!(matches!(err, UpdateError::Network(_)), "{err:?}");
    assert!(advances > 5, "it was advancing: {advances}");
    assert_eq!(world.installed_versions(), ["0.4.0", "0.4.0"]);
    assert_eq!(world.files().len(), 2, "{:?}", world.files());
    assert_eq!(Source::github().patience, Duration::from_secs(3_600));
}

/// From a window of the first version that nobody has closed.
#[test]
fn the_note_says_which_version_it_keeps() {
    let mut world = World::new();
    install(&world.updater()).unwrap();
    world.version = "0.6.0".to_string();
    world.publish(&world.good_package("0.6.0"));
    let (_keep, cancel) = watch::channel(false);
    let version = Version::new(0, 6, 0);
    block_on(world.updater().install(&version, cancel, |_| {})).unwrap();
    let first_line = |old: &str| {
        let note = world.kept().with_file_name(old).join("note");
        let note = std::fs::read_to_string(note).unwrap();
        note.lines().next().unwrap().to_string()
    };
    assert_eq!(first_line("old-1"), "0.4.0 -> 0.5.0");
    assert_eq!(first_line("old-2"), "0.5.0 -> 0.6.0");
}
