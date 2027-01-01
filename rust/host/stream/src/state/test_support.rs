//! Shared host state test fixtures for parity and protocol integration tests.

use super::*;
use crate::tls::Connection;
use butterpollo_media_policy::rtsp::Negotiated;
use butterpollo_session::{session::Role, state::Client};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

const TEST_HOST_CERT_PEM: &str = include_str!("../../../../core/crypto/testdata/test-host.pem");
const TEST_HOST_KEY_PEM: &str = include_str!("../../../../core/crypto/testdata/test-host.key");

/// Use the real temporary directory on macOS. /var is a symlink, which
/// would trip the same link checks these tests exercise below the root.
pub(crate) fn test_temp_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir();
    #[cfg(target_os = "macos")]
    let dir = dir.canonicalize().unwrap();
    dir
}

/// Windows Firewall asks about each new test program that listens beyond this PC, over the dimmed
/// screen. At a person's PC such a test stays away; on CI nobody is asked.
#[cfg(test)]
pub(crate) fn may_listen_everywhere() -> bool {
    !cfg!(windows) || std::env::var_os("CI").is_some()
}

/// Scratch storage for tests that do not need a full host.
#[cfg(test)]
pub(crate) struct TestFolder(pub(crate) std::path::PathBuf);

#[cfg(test)]
impl TestFolder {
    pub(crate) fn new() -> Self {
        let folder = test_temp_dir().join(format!("rubylight-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        Self(folder)
    }
}

#[cfg(test)]
impl Drop for TestFolder {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0)
            && error.kind() != std::io::ErrorKind::NotFound
            && !std::thread::panicking()
        {
            panic!("cleaning {}: {error}", self.0.display());
        }
    }
}

pub struct Fixture {
    pub host: Shared,
}
impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}
impl Fixture {
    pub fn new() -> Self {
        Self::load(Self::profile())
    }
    /// A new profile directory holding the fixture's static test-only host identity.
    pub fn profile() -> std::path::PathBuf {
        let directory =
            test_temp_dir().join(format!("butterpollo-parity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(directory.join("credentials")).unwrap();
        std::fs::write(directory.join("credentials/cacert.pem"), TEST_HOST_CERT_PEM).unwrap();
        std::fs::write(directory.join("credentials/cakey.pem"), TEST_HOST_KEY_PEM).unwrap();
        directory
    }
    /// The host from the profile in `directory`.
    pub fn load(directory: std::path::PathBuf) -> Self {
        let host = Host::load(directory.clone(), directory.join("assets"), None).unwrap();
        // Model the AMF capabilities in the default serverinfo snapshots.
        *host.probed_encoder.lock().unwrap() = "amf";
        host.codecs.store(0x1 | 0x100 | 0x200, Ordering::Release);
        host.probing_codecs.store(false, Ordering::Release);
        host.startup_codecs.send_replace(true);
        host.startup_packed.send_replace(true);
        Self { host }
    }
    pub fn client(&self, perm: u32) -> Client {
        let client = Client {
            name: "Parity device".into(),
            cert: self.host.identity.certificate.clone(),
            uuid: "parity-device".into(),
            perm,
            enabled: true,
            extra: Default::default(),
        };
        self.host
            .paired
            .write()
            .unwrap()
            .add(&self.host.paired_path, client.clone())
            .unwrap();
        client
    }
    pub fn connection(&self, tls: bool) -> Connection {
        Connection {
            peer: "127.0.0.1:12345".parse().unwrap(),
            local: "127.0.0.1:47984".parse().unwrap(),
            certificate: tls.then(|| self.host.identity.der.clone()),
            tls,
            second_screen: false,
        }
    }
    pub fn launch(&self, client: Client, role: Role) -> Launch {
        Launch {
            id: uuid::Uuid::new_v4().to_string(),
            client,
            peer: "127.0.0.1".parse().unwrap(),
            app_id: self.host.apps.read().unwrap()[0].id(),
            background: None,
            key: [0; 16],
            key_id: 1,
            ping: "parity".into(),
            connect_data: 1,
            role,
            created: Instant::now(),
            rtsp_encrypted: true,
            rtsp_counter: Default::default(),
            rtsp_received: Default::default(),
            timeline: Default::default(),
            preparation: Default::default(),
            limiter_policy: Default::default(),
            vrr_requested: false,
            host_audio: false,
            requested_rate: 60_000,
            options: Default::default(),
            curtain: Default::default(),
            audio_preparation: Default::default(),
            preparing: Default::default(),
            transport: Default::default(),
            roaming_offered: Default::default(),
            claimed_until: None,
            nucleus: None,
            isolated: false,
            held: None,
            warnings: Default::default(),
        }
    }
    /// A guest stream with no keyboard grant, even for an all-permissions pairing.
    pub fn guest_stream(&self, client: Client) -> Arc<Session> {
        let mut launch = self.launch(client, Role::Stream);
        launch.options.insert(
            butterpollo_session::multiclient::LAUNCH_OPTION.into(),
            "1".into(),
        );
        let guest = Session::new(launch, Negotiated::default());
        self.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(guest.launch.id.clone(), guest.clone());
        guest
    }

    /// A stand-in stream without a worker. Nothing takes it off the host's list when it is
    /// stopped, so End session and Close game wait only briefly for it, and from then on for every
    /// stream of this host.
    pub fn session(&self, client: Client, role: Role) -> Arc<Session> {
        self.stream(self.launch(client, role))
    }
    /// As [`Self::session`], of a launch the test made.
    pub fn stream(&self, launch: Launch) -> Arc<Session> {
        *self.host.teardown_wait.lock().unwrap() = Some(Duration::from_millis(300));
        let session = Session::new(launch, Negotiated::default());
        self.host
            .sessions
            .lock()
            .unwrap()
            .active
            .insert(session.launch.id.clone(), session.clone());
        session
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.host.stop_app(crate::state::AppStop::Test);
        // The journal and history writers must be done before the directory goes.
        self.host.session_flush();
        self.host.session_history.flush();
        self.host.stream_tips.flush();
        let _ = std::fs::remove_dir_all(&self.host.directory);
    }
}

/// Runs `call` while another thread holds `lock`, and asserts that it returned with the lock
/// still held. A call that waits for the lock returns only after the holder gives up and says so,
/// so the verdict depends neither on how fast the machine runs `call` nor on who takes the lock
/// next.
pub fn returns_while_locked<T: Send, R>(lock: &Mutex<T>, call: impl FnOnce() -> R) -> R {
    let gave_up = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let gave_up = &gave_up;
        let (held, holding) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        scope.spawn(move || {
            let _held = lock.lock().unwrap();
            held.send(()).unwrap();
            if released.recv_timeout(Duration::from_secs(30))
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
                // Still under the lock, so a call that waited for it sees this.
                gave_up.store(true, Ordering::Release);
            }
        });
        holding.recv().unwrap();
        let result = call();
        assert!(
            !gave_up.load(Ordering::Acquire),
            "the call waited for the lock"
        );
        let _ = release.send(());
        result
    })
}
