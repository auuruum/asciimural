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
