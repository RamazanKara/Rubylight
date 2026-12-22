//! A stand-in for a game, for rust/release/workstation_run.py. Not packaged.
//!
//!   game_probe                        the game: a window with a moving picture and a quiet tone
//!   game_probe watch SECONDS [FILE]   only listens, for the session of the PC's own user
//!
//! Both write what reaches them, one JSON object a line, into `seen-<session>.jsonl` beside the
//! program: the Windows session they run in, every change XInput shows, keys and mouse buttons,
//! whether the window is in front, and the loudest level of the default speakers each second. The
//! game rumbles while A is held. Nothing is recorded that somebody typed, only that a key came.
//!
//! The game takes no options, as a background game may have none, and ends by itself after
//! [`LONGEST`], so one that was left behind doesn't stay.

#[cfg(not(windows))]
fn main() {
    eprintln!("This probe requires Windows.");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    probe::run()
}

/// What XInput shows, in the report's form. Only a difference is written.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pad {
    player: u32,
    buttons: u16,
    triggers: [u8; 2],
    left: [i16; 2],
}

/// Lines of the report since the last call: the players that are there when anything changed.
#[cfg_attr(not(windows), allow(dead_code))]
fn changed(before: &mut Option<Vec<Pad>>, now: Vec<Pad>) -> Option<serde_json::Value> {
    if before.as_ref() == Some(&now) {
        return None;
    }
    let players: Vec<_> = now
        .iter()
        .map(|pad| {
            serde_json::json!({
                "player": pad.player, "buttons": pad.buttons,
                "triggers": pad.triggers, "left": pad.left,
            })
        })
        .collect();
    *before = Some(now);
    Some(serde_json::json!({ "event": "pads", "players": players }))
}

#[cfg(windows)]
mod probe {
    use super::{Pad, changed};
    use anyhow::{Context, Result, bail};
    use butterpollo_win_graphics::capture::{ComGuard, enable_dpi_awareness};
    use butterpollo_win_io::process::current_session;
    use serde_json::{Value, json};
    use std::{
        fs::File,
        io::Write,
        path::PathBuf,
        sync::atomic::{AtomicU32, Ordering},
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            Foundation::*,
            Graphics::Gdi::*,
            Media::Audio::{Endpoints::IAudioMeterInformation, *},
            System::{Com::*, LibraryLoader::GetModuleHandleW},
            UI::{Input::XboxController::*, WindowsAndMessaging::*},
        },
        core::w,
    };

    const LONGEST: Duration = Duration::from_secs(20 * 60);
    /// About a frame at 125 Hz.
    const TURN: Duration = Duration::from_millis(8);
    const A: u16 = 0x1000;
    const RATE: u32 = 48_000;

    static KEYS: AtomicU32 = AtomicU32::new(0);
    static CLICKS: AtomicU32 = AtomicU32::new(0);
    static FRAME: AtomicU32 = AtomicU32::new(0);

    struct Report {
        file: File,
        started: Instant,
    }
    impl Report {
        fn open(path: Option<PathBuf>) -> Result<Self> {
            let session = current_session()?;
            let path = match path {
                Some(path) => path,
                None => std::env::current_exe()?.with_file_name(format!("seen-{session}.jsonl")),
            };
            let file = File::create(&path).with_context(|| path.display().to_string())?;
            let mut report = Self {
                file,
                started: Instant::now(),
            };
            let pid = std::process::id();
            report.line(json!({ "event": "start", "session": session, "pid": pid }))?;
            Ok(report)
        }
        fn line(&mut self, mut line: Value) -> Result<()> {
            line["ms"] = json!(self.started.elapsed().as_millis() as u64);
            writeln!(self.file, "{line}")?;
            Ok(self.file.flush()?)
        }
    }

    fn pads() -> Vec<Pad> {
        (0..XUSER_MAX_COUNT)
            .filter_map(|player| {
                let mut state = XINPUT_STATE::default();
                // SAFETY: `player` is one of XInput's slots and `state` outlives the call.
                let found = unsafe { XInputGetState(player, &mut state) } == ERROR_SUCCESS.0;
                let pad = state.Gamepad;
                found.then_some(Pad {
                    player,
                    buttons: pad.wButtons.0,
                    triggers: [pad.bLeftTrigger, pad.bRightTrigger],
                    left: [pad.sThumbLX, pad.sThumbLY],
                })
            })
            .collect()
    }

    fn rumble(player: u32, on: bool) {
        let speed = if on { 0x8000 } else { 0 };
        let motors = XINPUT_VIBRATION {
            wLeftMotorSpeed: speed,
            wRightMotorSpeed: speed / 2,
        };
        // SAFETY: as in `pads`.
        unsafe { XInputSetState(player, &motors) };
    }

    /// The level Windows mixes for the default speakers of this session.
    fn meter() -> Result<IAudioMeterInformation> {
        // SAFETY: COM is held by `run` on this thread, which keeps the meter.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            Ok(devices
                .GetDefaultAudioEndpoint(eRender, eConsole)?
                .Activate(CLSCTX_ALL, None)?)
        }
    }

    /// A quiet 480 Hz tone from one second of samples that repeats without a seam.
    struct Tone {
        out: HWAVEOUT,
        header: Box<WAVEHDR>,
        _samples: Vec<i16>,
    }
    impl Tone {
        fn start() -> Result<Self> {
            let mut samples: Vec<i16> = (0..RATE)
                .flat_map(|at| {
                    let turn = f64::from(at) * 480. / f64::from(RATE);
                    let level = (0.05 * (std::f64::consts::TAU * turn).sin() * 32767.) as i16;
                    [level; 2]
                })
                .collect();
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 2,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * 4,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut header = Box::new(WAVEHDR {
                lpData: windows::core::PSTR(samples.as_mut_ptr().cast()),
                dwBufferLength: (samples.len() * 2) as u32,
                dwLoops: u32::MAX,
                ..Default::default()
            });
            let size = size_of::<WAVEHDR>() as u32;
            let mut out = HWAVEOUT::default();
            // SAFETY: the header and its samples stay in place until `Drop` has reset the output.
            unsafe {
                let opened = waveOutOpen(
                    Some(&mut out),
                    WAVE_MAPPER,
                    &format,
                    None,
                    None,
                    CALLBACK_NULL,
                );
                if opened != 0 {
                    bail!("no speakers for the tone ({opened})");
                }
                let prepared = waveOutPrepareHeader(out, &mut *header, size);
                header.dwFlags |= WHDR_BEGINLOOP | WHDR_ENDLOOP;
                let written = waveOutWrite(out, &mut *header, size);
                let tone = Self {
                    out,
                    header,
                    _samples: samples,
                };
                if prepared != 0 || written != 0 {
                    bail!("the tone did not start ({prepared}, {written})");
                }
                Ok(tone)
            }
        }
    }
    impl Drop for Tone {
        fn drop(&mut self) {
            // SAFETY: the output is open, and the reset gives the header back first.
            unsafe {
                waveOutReset(self.out);
                waveOutUnprepareHeader(self.out, &mut *self.header, size_of::<WAVEHDR>() as u32);
                waveOutClose(self.out);
            }
        }
    }

    unsafe extern "system" fn window(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                KEYS.fetch_add(1, Ordering::Relaxed);
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                CLICKS.fetch_add(1, Ordering::Relaxed);
            }
            WM_PAINT => {
                paint(hwnd);
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_DESTROY => {
                // SAFETY: ends this thread's own message loop.
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            _ => {}
        }
        // SAFETY: Windows' own arguments go on to its default handler.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Eight bright and dark columns that wander, so each picture differs and has contrast.
    fn paint(hwnd: HWND) {
        let frame = FRAME.load(Ordering::Relaxed);
        // SAFETY: the brushes and the paint handle are released before the function ends.
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            let mut area = RECT::default();
            let _ = GetClientRect(hwnd, &mut area);
            let column = (area.right / 8).max(1);
            for index in 0..9 {
                let left = (index * column) - (frame as i32 * 4) % (2 * column).max(1) + column;
                let colour = if index % 2 == 0 {
                    0x00f0_c040
                } else {
                    0x0020_1008
                };
                let brush = CreateSolidBrush(COLORREF(colour));
                let from = if index == 0 { 0 } else { left };
                let stripe = RECT {
                    left: from,
                    right: if index == 8 {
                        area.right
                    } else {
                        left + column
                    },
                    ..area
                };
                FillRect(dc, &stripe, brush);
                let _ = DeleteObject(brush.into());
            }
            let _ = EndPaint(hwnd, &paint);
        }
    }

    fn open() -> Result<HWND> {
        // SAFETY: the class and its procedure live as long as the program.
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(window),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: w!("RubylightGameProbe"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                bail!("the window class was refused");
            }
            Ok(CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class.lpszClassName,
                w!("Rubylight game probe"),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                1280,
                720,
                None,
                None,
                Some(instance),
                None,
            )?)
        }
    }

    /// Everything both forms watch. The game's `window` is `None` for the listener.
    fn watch(report: &mut Report, window: Option<HWND>, lasts: Duration) -> Result<()> {
        let meter = meter().inspect_err(|error| eprintln!("no speakers to watch: {error:#}"));
        let started = Instant::now();
        let mut seen = None;
        let mut front = None;
        let mut input = (0, 0);
        let mut rumbling = false;
        let mut loudest = 0f32;
        let mut second = Instant::now();
        while started.elapsed() < lasts {
            let mut message = MSG::default();
            // SAFETY: this thread's own queue, and a message that outlives the calls.
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                if message.message == WM_QUIT {
                    return Ok(());
                }
                // SAFETY: as above.
                unsafe { DispatchMessageW(&message) };
            }
            let now = pads();
            if let Some(window) = window {
                let held = now.iter().find(|pad| pad.buttons & A != 0);
                if held.is_some() != rumbling {
                    rumbling = held.is_some();
                    now.iter().for_each(|pad| rumble(pad.player, rumbling));
                }
                FRAME.fetch_add(1, Ordering::Relaxed);
                // SAFETY: the window belongs to this thread.
                let in_front = unsafe {
                    let _ = InvalidateRect(Some(window), None, false);
                    GetForegroundWindow() == window
                };
                if front.replace(in_front) != Some(in_front) {
                    report.line(json!({ "event": "front", "front": in_front }))?;
                }
            }
            if let Some(line) = changed(&mut seen, now) {
                report.line(line)?;
            }
            let came = (KEYS.load(Ordering::Relaxed), CLICKS.load(Ordering::Relaxed));
            if came != input {
                input = came;
                report.line(json!({ "event": "input", "keys": came.0, "clicks": came.1 }))?;
            }
            if let Ok(meter) = &meter {
                // SAFETY: the meter stays on the thread that opened it.
                loudest = loudest.max(unsafe { meter.GetPeakValue() }.unwrap_or(0.));
            }
            if second.elapsed() >= Duration::from_secs(1) {
                second = Instant::now();
                let level = meter.is_ok().then_some(loudest);
                report.line(json!({ "event": "sound", "loudest": level }))?;
                loudest = 0.;
            }
            std::thread::sleep(TURN);
        }
        Ok(())
    }

    pub fn run() -> Result<()> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        enable_dpi_awareness();
        let _com = ComGuard::acquire()?;
        match args.first().map(String::as_str) {
            None => {
                let mut report = Report::open(None)?;
                let window = open()?;
                let tone = Tone::start();
                if let Err(error) = &tone {
                    report.line(json!({ "event": "no_tone", "why": format!("{error:#}") }))?;
                }
                watch(&mut report, Some(window), LONGEST)?;
                report.line(json!({ "event": "end" }))
            }
            Some("watch") => {
                let seconds: u64 = args.get(1).context("watch SECONDS [FILE]")?.parse()?;
                let lasts = Duration::from_secs(seconds).min(LONGEST);
                let mut report = Report::open(args.get(2).map(PathBuf::from))?;
                watch(&mut report, None, lasts)?;
                report.line(json!({ "event": "end" }))
            }
            Some(other) => bail!("unknown option {other}: nothing, or watch SECONDS [FILE]"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_has_a_line_for_each_change_and_none_for_a_resting_pad() {
        let mut before = None;
        // The first look counts: "nobody there" is a finding too.
        let none = changed(&mut before, Vec::new()).unwrap();
        assert_eq!(none, serde_json::json!({ "event": "pads", "players": [] }));
        assert_eq!(changed(&mut before, Vec::new()), None);
        let pad = Pad {
            player: 1,
            buttons: 0x1000,
            triggers: [200, 0],
            left: [16_000, -8_000],
        };
        assert_eq!(
            changed(&mut before, vec![pad]).unwrap()["players"][0],
            serde_json::json!({
                "player": 1, "buttons": 4096, "triggers": [200, 0], "left": [16000, -8000]
            })
        );
        assert_eq!(changed(&mut before, vec![pad]), None);
        assert!(changed(&mut before, Vec::new()).is_some());
    }
}
