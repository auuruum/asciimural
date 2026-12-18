use std::io::ErrorKind;
use std::time::Duration;

use asciimural_ipc::{Endpoint, Lines};
use tokio::time::timeout;

#[tokio::test]
async fn endpoint_is_exclusive_and_can_be_rebound_after_shutdown() {
    let scratch = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(scratch.path().join("ipc")).unwrap();
    let listener = endpoint.bind().await.unwrap();
    assert!(matches!(endpoint.bind().await, Err(e) if e.kind() == ErrorKind::AddrInUse));
    let (client, accepted) = timeout(Duration::from_secs(5), async {
        tokio::join!(endpoint.connect(), listener.accept())
    })
    .await
    .unwrap();
    let mut client = Lines::new(client.unwrap());
    let mut peer = Lines::new(accepted.unwrap());
    client
        .write(&serde_json::json!({"hello": "世界"}))
        .await
        .unwrap();
    assert_eq!(
        peer.read().await.unwrap().unwrap(),
        "{\"hello\":\"世界\"}".as_bytes()
    );
    drop(client);
    drop(peer);
    drop(listener);
    assert!(endpoint.connect().await.is_err());
    assert!(endpoint.bind().await.is_ok());
}

#[tokio::test]
async fn app_and_daemon_have_separate_lifetimes() {
    let scratch = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(scratch.path().join("ipc")).unwrap();
    let daemon = endpoint.bind().await.unwrap();
    let app = endpoint.try_lock_app().unwrap().unwrap();
    assert!(endpoint.try_lock_app().unwrap().is_none());
    drop(daemon);
    assert!(endpoint.try_lock_app().unwrap().is_none());
    drop(app);
    assert!(endpoint.try_lock_app().unwrap().is_some());
}

#[test]
fn a_directory_named_like_the_quit_marker_does_not_block_the_app() {
    let scratch = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(scratch.path().join("ipc")).unwrap();
    // Creates the private runtime directory.
    drop(endpoint.try_lock_app().unwrap().unwrap());
    std::fs::create_dir(scratch.path().join("ipc/app.quit")).unwrap();
    assert!(!endpoint.app_quit_requested());
    assert!(endpoint.try_lock_app().unwrap().is_some());
}

#[cfg(unix)]
#[tokio::test]
async fn unix_only_reclaims_a_stale_socket_in_a_private_directory() {
    use std::{
        fs,
        os::unix::{
            fs::{DirBuilderExt, PermissionsExt},
            net::UnixListener,
        },
    };
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("ipc");
    let endpoint = Endpoint::in_directory(path.clone()).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
    let socket = path.join("ipc.sock");
    let foreign_listener = UnixListener::bind(&socket).unwrap();
    assert!(matches!(endpoint.bind().await, Err(e) if e.kind() == ErrorKind::AddrInUse));
    assert!(socket.exists());
    drop(foreign_listener);
    let listener = endpoint.bind().await.unwrap();
    drop(listener);
    assert!(!socket.exists());

    fs::write(&socket, "not a socket").unwrap();
    assert!(matches!(endpoint.bind().await, Err(e) if e.kind() == ErrorKind::PermissionDenied));
    assert_eq!(fs::read_to_string(&socket).unwrap(), "not a socket");
    fs::remove_file(&socket).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(endpoint.bind().await, Err(e) if e.kind() == ErrorKind::PermissionDenied));
}

#[cfg(unix)]
#[tokio::test]
async fn a_portable_copy_can_use_a_long_scratch_root_without_sharing_its_endpoint() {
    use asciimural_ipc::Profile;
    use std::fs;

    let scratch = tempfile::tempdir().unwrap();
    let scratch_root = scratch.path().join("long-directory-".repeat(7));
    fs::create_dir(&scratch_root).unwrap();
    let runtime = scratch_root.join("ipc");
    let copy = |name| {
        let dir = scratch.path().join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("portable.flag"), "").unwrap();
        let exe = dir.join("asciimural");
        fs::write(&exe, "").unwrap();
        Profile::for_executable(&exe, Some(runtime.clone())).unwrap()
    };
    let (a, b) = (copy("one"), copy("two"));
    let _a = a.endpoint().bind().await.unwrap();
    assert!(a.endpoint().connect().await.is_ok());
    assert!(matches!(b.endpoint().connect().await, Err(e) if e.kind() == ErrorKind::NotFound));
    assert!(b.endpoint().bind().await.is_ok());
}

/// The terminal command selects the same profile as everything else, but
/// never needs the IPC runtime folder (`tests/cli_path.rs` runs it where
/// Windows can't find one).
#[test]
fn the_terminal_setup_selects_the_profile_without_an_endpoint() {
    use asciimural_ipc::Profile;
    use std::fs;

    let scratch = tempfile::tempdir().unwrap();
    let exe = scratch.path().join("asciimural");
    fs::write(&exe, "").unwrap();
    let installed = Profile::for_executable(&exe, None).unwrap();
    assert_eq!(
        Profile::terminal_setup(&exe).unwrap(),
        (false, installed.cli_path_record().map(ToOwned::to_owned))
    );
    let marker = scratch.path().join("portable.flag");
    fs::write(&marker, "").unwrap();
    assert!(Profile::for_executable(&exe, None).unwrap().portable());
    assert_eq!(Profile::terminal_setup(&exe).unwrap(), (true, None));
    // A marker that isn't a file selects nothing, as for the profile.
    fs::remove_file(&marker).unwrap();
    fs::create_dir(&marker).unwrap();
    assert!(Profile::for_executable(&exe, None).is_err());
    assert!(Profile::terminal_setup(&exe).is_err());
}

#[test]
fn the_app_lock_publishes_its_process_identity_for_its_lifetime() {
    use asciimural_ipc::AppIdentity;
    let scratch = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::in_directory(scratch.path().join("ipc")).unwrap();
    assert_eq!(endpoint.app_identity().unwrap(), None);
    let app = endpoint.try_lock_app().unwrap().unwrap();
    let me = AppIdentity {
        pid: std::process::id(),
        started: Some(1234),
    };
    app.publish(me).unwrap();
    assert_eq!(endpoint.app_identity().unwrap(), Some(me));
    drop(app);
    assert_eq!(endpoint.app_identity().unwrap(), None);

    // A killed app leaves its record; the next holder replaces it.
    let app = endpoint.try_lock_app().unwrap().unwrap();
    app.publish(AppIdentity {
        pid: 7,
        started: None,
    })
    .unwrap();
    std::mem::forget(app);
    assert_eq!(
        endpoint.app_identity().unwrap(),
        Some(AppIdentity {
            pid: 7,
            started: None
        })
    );
}
