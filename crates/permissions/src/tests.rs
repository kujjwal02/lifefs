#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use std::sync::Mutex as StdMutex;

#[derive(Default)]
struct Fake {
    calls: StdMutex<Vec<&'static str>>,
    granted: bool,
    fail: bool,
    /// The privacy database's system-audio record; `None` when it cannot be read.
    audio_record: Option<PermissionState>,
}
#[async_trait]
impl PermissionBackend for Fake {
    async fn status(&self, permission: Permission) -> Result<PermissionState, Error> {
        self.calls.lock().unwrap().push("status");
        Ok(if permission == Permission::SystemAudio {
            self.audio_record.unwrap_or(PermissionState::Unknown)
        } else {
            PermissionState::Denied
        })
    }
    async fn request(&self, _: Permission) -> Result<PermissionState, Error> {
        self.calls.lock().unwrap().push("request");
        if self.fail {
            return Err(Error::Native);
        }
        Ok(if self.granted {
            PermissionState::Granted
        } else {
            PermissionState::Denied
        })
    }
    async fn open_settings(&self, _: Permission) -> Result<(), Error> {
        self.calls.lock().unwrap().push("pane");
        Ok(())
    }
}
#[async_trait]
impl SystemAudioProbe for Fake {
    async fn status(&self) -> Result<PermissionState, Error> {
        self.calls.lock().unwrap().push("audio_status");
        Ok(PermissionState::Unknown)
    }
    async fn request(&self) -> Result<PermissionState, Error> {
        self.calls.lock().unwrap().push("audio_request");
        Ok(PermissionState::Denied)
    }
}
fn service(root: &std::path::Path, fake: &Arc<Fake>) -> Permissions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    Permissions::with_backend(root.join("permissions-asked"), fake.clone(), fake.clone()).unwrap()
}

#[test]
fn maps_states_fail_closed() {
    for mapping in [microphone_state, calendar_state] {
        assert_eq!(mapping(0), PermissionState::NotDetermined);
        assert_eq!(mapping(3), PermissionState::Granted);
        for value in [-1, 1, 2, 4, 999] {
            assert_eq!(mapping(value), PermissionState::Denied);
        }
    }
    assert_eq!(notification_state(0), PermissionState::NotDetermined);
    for value in [2, 3, 4] {
        assert_eq!(notification_state(value), PermissionState::Granted);
    }
    for value in [-1, 1, 5] {
        assert_eq!(notification_state(value), PermissionState::Denied);
    }
    for (code, state) in [
        (0, PermissionState::Granted),
        (1, PermissionState::Denied),
        (2, PermissionState::NotDetermined),
        (3, PermissionState::Unknown),
        (-1, PermissionState::Unknown),
    ] {
        assert_eq!(access_state(code), state);
    }
}

#[test]
fn a_public_check_answers_only_without_a_record() {
    // A readable record is final, and the public check is not even asked: for an app macOS never
    // asked, the Accessibility check records a refusal.
    for recorded in [
        PermissionState::Granted,
        PermissionState::Denied,
        PermissionState::NotDetermined,
    ] {
        for public in [true, false] {
            let mut asked = false;
            let state = recorded_or(recorded, || {
                asked = true;
                public
            });
            assert_eq!((state, asked), (recorded, false));
        }
    }
    // Without a record a public yes is a grant, and a no stays unknown, never refused: Settings
    // would open on a list without the app.
    assert_eq!(
        recorded_or(PermissionState::Unknown, || true),
        PermissionState::Granted
    );
    assert_eq!(
        recorded_or(PermissionState::Unknown, || false),
        PermissionState::Unknown
    );
}

#[test]
fn a_reader_line_holds_exactly_four_codes() {
    assert_eq!(
        parse_records("0 2 1 0\n"),
        Some([
            PermissionState::Granted,
            PermissionState::NotDetermined,
            PermissionState::Denied,
            PermissionState::Granted,
        ])
    );
    // A framework without the call reports -1: unknown, never refused.
    assert_eq!(
        parse_records("-1 -1 -1 -1"),
        Some([PermissionState::Unknown; 4])
    );
    for bad in ["", "0 0 0", "0 0 0 0 0", "0 x 0 0", "usage: lifefs-desktop"] {
        assert_eq!(parse_records(bad), None, "{bad:?}");
    }
}

#[tokio::test]
async fn system_audio_prefers_the_privacy_record_over_the_probe() {
    let root = tempfile::tempdir().unwrap();
    for record in [PermissionState::Granted, PermissionState::NotDetermined] {
        let fake = Arc::new(Fake {
            audio_record: Some(record),
            ..Fake::default()
        });
        let permissions = service(root.path(), &fake);
        assert_eq!(
            permissions.status(Permission::SystemAudio).await.unwrap(),
            record
        );
        assert_eq!(*fake.calls.lock().unwrap(), ["status"]);
    }
}

#[tokio::test]
async fn asks_api_first_then_opens_on_repeat_across_restart() {
    let root = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let permissions = service(root.path(), &fake);
    permissions.request(Permission::Calendar).await.unwrap();
    assert_eq!(*fake.calls.lock().unwrap(), ["request"]);
    drop(permissions);
    service(root.path(), &fake)
        .request(Permission::Calendar)
        .await
        .unwrap();
    assert_eq!(*fake.calls.lock().unwrap(), ["request", "request", "pane"]);
    service(root.path(), &fake)
        .request(Permission::Microphone)
        .await
        .unwrap();
    assert_eq!(fake.calls.lock().unwrap().last(), Some(&"request"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(root.path().join("permissions-asked"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[tokio::test]
async fn granted_repeat_does_not_open_and_failed_request_is_recorded() {
    let root = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake {
        granted: true,
        ..Fake::default()
    });
    let permissions = service(root.path(), &fake);
    for _ in 0..2 {
        permissions.request(Permission::Microphone).await.unwrap();
    }
    assert_eq!(*fake.calls.lock().unwrap(), ["request", "request"]);
    let fake = Arc::new(Fake {
        fail: true,
        ..Fake::default()
    });
    let permissions = service(root.path(), &fake);
    assert!(permissions.request(Permission::Calendar).await.is_err());
    assert!(permissions.request(Permission::Calendar).await.is_err());
    assert_eq!(*fake.calls.lock().unwrap(), ["request", "request", "pane"]);
}

#[tokio::test]
async fn statuses_never_request_and_audio_is_unknown_until_probe() {
    let root = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let permissions = service(root.path(), &fake);
    let states = permissions.statuses().await.unwrap();
    assert_eq!(
        states
            .iter()
            .map(|value| value.permission)
            .collect::<Vec<_>>(),
        Permission::ALL
    );
    assert_eq!(
        states.get(1).map(|value| value.state),
        Some(PermissionState::Unknown)
    );
    assert!(!root.path().join("permissions-asked").exists());
    assert!(
        fake.calls
            .lock()
            .unwrap()
            .iter()
            .all(|value| ["status", "audio_status"].contains(value))
    );
    permissions.request(Permission::SystemAudio).await.unwrap();
    // The helper's run shows the prompt, then the privacy record gives the answer.
    assert!(
        fake.calls
            .lock()
            .unwrap()
            .ends_with(&["audio_request", "status"])
    );
}

#[tokio::test]
async fn invalid_marker_prevents_native_api() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("permissions-asked");
    let fake = Arc::new(Fake::default());
    let permissions = service(root.path(), &fake);
    for bytes in [
        b"not json".as_slice(),
        &[b' '; 1025],
        b"[\"not_a_permission\"]",
    ] {
        std::fs::write(&path, bytes).unwrap();
        assert!(permissions.request(Permission::Calendar).await.is_err());
    }
    #[cfg(unix)]
    {
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(root.path().join("elsewhere"), &path).unwrap();
        assert!(permissions.request(Permission::Calendar).await.is_err());
    }
    assert!(fake.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn simultaneous_requests_are_serialized() {
    let root = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let permissions = service(root.path(), &fake);
    let (first, second) = tokio::join!(
        permissions.request(Permission::Calendar),
        permissions.request(Permission::Calendar)
    );
    first.unwrap();
    second.unwrap();
    assert_eq!(*fake.calls.lock().unwrap(), ["request", "request", "pane"]);
}

#[test]
fn panes_are_fixed_and_distinct() {
    let urls: std::collections::HashSet<_> =
        Permission::ALL.into_iter().map(settings_url).collect();
    assert_eq!(urls.len(), 7);
    assert!(
        urls.iter()
            .all(|url| url.starts_with("x-apple.systempreferences:"))
    );
}
