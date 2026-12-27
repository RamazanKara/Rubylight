//! A PipeWire of the test's own, with devices that play nowhere.
#![allow(dead_code, reason = "each test uses its part")]
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub struct Server {
    directory: PathBuf,
    children: Vec<(&'static str, Child)>,
}
impl Drop for Server {
    fn drop(&mut self) {
        while let Some((_, mut child)) = self.children.pop() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
impl Server {
    pub fn start(&mut self, program: &'static str) -> bool {
        let child = Command::new(program)
            .env("XDG_CONFIG_HOME", &self.directory)
            .env("XDG_STATE_HOME", &self.directory)
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env_remove("DISPLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match child {
            Ok(child) => self.children.push((program, child)),
            Err(error) => {
                eprintln!("not run: {program}: {error}");
                return false;
            }
        }
        true
    }
    pub fn stop(&mut self, program: &str) {
        let at = self.children.iter().position(|(name, _)| *name == program);
        let (_, mut child) = self.children.remove(at.unwrap());
        // It says goodbye to the server, as when the desktop restarts it.
        let id = child.id().to_string();
        assert!(Command::new("kill").arg(id).status().unwrap().success());
        child.wait().unwrap();
    }
}

/// PipeWire and a session manager without hardware, reached only through `directory`.
///
/// # Safety
/// The process has no other thread that reads the environment yet.
pub unsafe fn serve(directory: &Path) -> Option<Server> {
    // SAFETY: see above.
    unsafe {
        std::env::set_var("XDG_RUNTIME_DIR", directory);
        std::env::set_var("PIPEWIRE_RUNTIME_DIR", directory);
        std::env::remove_var("PIPEWIRE_REMOTE");
    }
    // WirePlumber 0.4 (Ubuntu 24.04) uses Lua and otherwise requires logind and the
    // desktop's portal. 0.5 reads the profile instead. Keep both off the real seat.
    let configure = |name: &str, body: &str| {
        let file = directory.join("wireplumber").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, body).unwrap();
    };
    configure(
        "wireplumber.conf.d/80-no-hardware.conf",
        "wireplumber.profiles = { main = { hardware.audio = disabled, hardware.bluetooth = disabled, \
         hardware.video-capture = disabled, support.logind = disabled, support.reserve-device = disabled } }\n",
    );
    configure(
        "main.lua.d/80-no-hardware.lua",
        "alsa_monitor.enabled = false\nlibcamera_monitor.enabled = false\nv4l2_monitor.enabled = false\n\
         default_access.properties['enable-flatpak-portal'] = false\n",
    );
    configure(
        "bluetooth.lua.d/80-no-hardware.lua",
        "bluez_monitor.enabled = false\nif bluez_midi_monitor then bluez_midi_monitor.enabled = false end\n",
    );
    let mut server = Server {
        directory: directory.into(),
        children: Vec::new(),
    };
    for program in ["pipewire", "wireplumber"] {
        if !server.start(program) {
            return None;
        }
        wait_for("PipeWire's socket", || {
            directory.join("pipewire-0").exists().then_some(())
        });
    }
    Some(server)
}

/// Asks until there is an answer.
pub fn wait_for<T>(what: &str, mut ask: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(answer) = ask() {
            return answer;
        }
        assert!(Instant::now() < until, "waited for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
/// What one of PipeWire's own programs prints.
pub fn ask(program: &str, arguments: &[&str]) -> String {
    let run = Command::new(program).args(arguments).output();
    let run = run.unwrap_or_else(|error| panic!("{program}: {error}"));
    assert!(run.status.success(), "{program} {arguments:?}: {run:?}");
    String::from_utf8_lossy(&run.stdout).into_owned()
}
/// Plugs in an output called `name`, with its channels in this order.
pub fn plug_in(name: &str, channels: &str) {
    let count = channels.split(',').count();
    let node = format!(
        "{{ factory.name=support.null-audio-sink node.name={name} media.class=Audio/Sink \
         object.linger=true audio.channels={count} audio.position=[{channels}] }}"
    );
    ask("pw-cli", &["create-node", "adapter", &node]);
}
pub fn unplug(name: &str) {
    ask("pw-cli", &["destroy", name]);
}
/// Chooses the default output as the desktop's sound settings do.
pub fn choose(name: &str) {
    ask(
        "pw-metadata",
        &[
            "0",
            CONFIGURED,
            &format!("{{ \"name\": \"{name}\" }}"),
            "Spa:String:JSON",
        ],
    );
}
pub fn chosen(name: &str) -> bool {
    ask("pw-metadata", &["0", CONFIGURED]).contains(&format!("\"{name}\""))
}
const CONFIGURED: &str = "default.configured.audio.sink";

/// Plays a steady level on each channel of `output` while it lives.
pub struct Playing(Child);
impl Drop for Playing {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub fn play(directory: &Path, output: &str, channels: &str, levels: &[f32]) -> Playing {
    let count = levels.len() as u16;
    let data: Vec<u8> = std::iter::repeat_n(levels, 48_000 * 30)
        .flatten()
        .flat_map(|level| level.to_le_bytes())
        .collect();
    let mut wave = b"RIFF".to_vec();
    wave.extend((36 + data.len() as u32).to_le_bytes());
    wave.extend(b"WAVEfmt \x10\0\0\0\x03\0");
    wave.extend(count.to_le_bytes());
    wave.extend(48_000_u32.to_le_bytes());
    wave.extend((48_000 * 4 * u32::from(count)).to_le_bytes());
    wave.extend((4 * count).to_le_bytes());
    wave.extend(32_u16.to_le_bytes());
    wave.extend(b"data");
    wave.extend((data.len() as u32).to_le_bytes());
    wave.extend(data);
    let file = directory.join(format!("{output}.wav"));
    std::fs::write(&file, wave).unwrap();
    let child = Command::new("pw-cat")
        .args(["--playback", "--target", output, "--channel-map", channels])
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    Playing(child.unwrap())
}
