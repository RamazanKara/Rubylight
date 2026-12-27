//! Text as key presses, on the keyboard layout the desktop uses.
use super::{uinput, wayland};
use crate::keylayout::{Keymap, Source};
use anyhow::{Context, Result};
use rubylight_linux_desktop as desktop;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use zbus::zvariant::OwnedValue;

pub(super) const LEFT_SHIFT: u16 = 42;
const LEFT_CTRL: u16 = 29;
const RIGHT_ALT: u16 = 100;
const SPACE: u16 = 57;
/// The keys whose hold changes what others type, in the order of the bits of `held`.
pub(super) const LEVEL_KEYS: [u16; 3] = [LEFT_SHIFT, 54, RIGHT_ALT];
const ISO_LEVEL3_SHIFT: u32 = 0xfe03;

/// How long the desktop's answer about its layout counts.
const ASK: Duration = Duration::from_secs(1);
/// The kernel keeps 64 events for a program that reads a device, and throws them all away once
/// one more comes. Longer text gives the desktop this long to read what it has.
const UNREAD: usize = 60;
const BREATH: Duration = Duration::from_millis(4);
/// How often text that no key types is reported.
const WARNING: Duration = Duration::from_secs(10);

/// X11's dead keys, which put an accent on the next character: keysym, combining accent, and what
/// they type before a space.
const DEAD: [(u32, char, Option<char>); 13] = [
    (0xfe50, '\u{300}', Some('`')),
    (0xfe51, '\u{301}', Some('\'')),
    (0xfe52, '\u{302}', Some('^')),
    (0xfe53, '\u{303}', Some('~')),
    (0xfe54, '\u{304}', None),
    (0xfe55, '\u{306}', None),
    (0xfe56, '\u{307}', None),
    (0xfe57, '\u{308}', Some('"')),
    (0xfe58, '\u{30a}', None),
    (0xfe59, '\u{30b}', None),
    (0xfe5a, '\u{30c}', None),
    (0xfe5b, '\u{327}', None),
    (0xfe5c, '\u{328}', None),
];

/// The US key and shift state that types an ASCII character.
fn ascii_key(c: char) -> Option<(u16, bool)> {
    const ROWS: [(&str, &str, u16); 4] = [
        ("`", "~", 41),
        ("1234567890-=", "!@#$%^&*()_+", 2),
        ("qwertyuiop[]", "QWERTYUIOP{}", 16),
        ("asdfghjkl;'", "ASDFGHJKL:\"", 30),
    ];
    let find = |(plain, shifted, first): (&str, &str, u16)| {
        plain
            .find(c)
            .map(|at| (first + at as u16, false))
            .or_else(|| shifted.find(c).map(|at| (first + at as u16, true)))
    };
    match c {
        '\n' | '\r' => Some((28, false)),
        '\t' => Some((15, false)),
        ' ' => Some((57, false)),
        '\\' => Some((43, false)),
        '|' => Some((43, true)),
        _ => ROWS
            .into_iter()
            .find_map(find)
            .or_else(|| find(("zxcvbnm,./", "ZXCVBNM<>?", 44))),
    }
}

/// A key and what is held with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Stroke {
    key: u16,
    shift: bool,
    alt_gr: bool,
    ctrl: bool,
}
type Strokes = smallvec::SmallVec<[Stroke; 8]>;
pub(super) type Events = smallvec::SmallVec<[(u16, bool); 32]>;

/// The keys of one layout, by what they type and Caps Lock.
struct Keys {
    characters: HashMap<(char, bool), Stroke>,
    accents: HashMap<(char, bool), Stroke>,
    /// The key for the third level, on a layout that has one.
    alt_gr: Option<u16>,
}
impl Keys {
    fn us() -> Self {
        let mut characters = HashMap::new();
        for c in (' '..='~').chain(['\r', '\t']) {
            let Some((key, shift)) = ascii_key(c) else {
                continue;
            };
            for caps in [false, true] {
                let shift = shift != (caps && c.is_ascii_alphabetic());
                let stroke = Stroke {
                    key,
                    shift,
                    ..Default::default()
                };
                characters.insert((c, caps), stroke);
            }
        }
        Self {
            characters,
            accents: HashMap::new(),
            alt_gr: None,
        }
    }
    fn of(source: &Source) -> Result<Self> {
        let map = Keymap::open(source)?;
        // Right Alt on most layouts; options can move it.
        let mut third = None;
        map.typed(
            false,
            &[],
            // evdev keycode 92 (84 before XKB's offset) is the virtual <LVL3>,
            // not a key that can be pressed on the physical keyboard.
            (1..=127).rev().filter(|&key| key != 84).chain([RIGHT_ALT]),
            |key, keysym, _| {
                if keysym == ISO_LEVEL3_SHIFT {
                    third = Some(key);
                }
            },
        )?;
        let mut keys = Self {
            characters: HashMap::new(),
            accents: HashMap::new(),
            alt_gr: third,
        };
        for caps in [false, true] {
            // The fewest held keys first: a character keeps the first stroke found for it.
            for (shift, alt_gr) in [(false, false), (true, false), (false, true), (true, true)] {
                if alt_gr && third.is_none() {
                    continue;
                }
                let mut held = vec![];
                held.extend(shift.then_some(LEFT_SHIFT));
                held.extend(third.filter(|_| alt_gr));
                // Without the number pad, whose keys depend on Num Lock.
                let main = (2..=89).filter(|key| !matches!(key, 55 | 69..=83));
                map.typed(caps, &held, main.chain([124]), |key, keysym, typed| {
                    let stroke = Stroke {
                        key,
                        shift,
                        alt_gr,
                        ctrl: false,
                    };
                    let dead = DEAD.iter().find(|dead| dead.0 == keysym);
                    if let Some(&(_, accent, _)) = dead {
                        keys.accents.entry((accent, caps)).or_insert(stroke);
                    } else if let Some(c) = char::from_u32(typed)
                        && (!c.is_control() || matches!(c, '\r' | '\t'))
                    {
                        keys.characters.entry((c, caps)).or_insert(stroke);
                    }
                })?;
            }
        }
        Ok(keys)
    }
    /// The keys that type `c`: its own, or a dead key and the letter below the accent.
    fn strokes(&self, c: char, caps: bool) -> Option<Strokes> {
        let c = if c == '\n' { '\r' } else { c };
        if let Some(&stroke) = self.characters.get(&(c, caps)) {
            return Some(Strokes::from_slice(&[stroke]));
        }
        let mut parts = smallvec::SmallVec::<[char; 4]>::new();
        if let Some(&(_, accent, _)) = DEAD.iter().find(|dead| dead.2 == Some(c)) {
            parts.extend([' ', accent]);
        } else {
            unicode_normalization::char::decompose_canonical(c, |part| parts.push(part));
        }
        let &[letter, accent] = &parts[..] else {
            return None;
        };
        Some(Strokes::from_slice(&[
            *self.accents.get(&(accent, caps))?,
            *self.characters.get(&(letter, caps))?,
        ]))
    }
    /// Ctrl+Shift+U and the character's number, as IBus takes any character from a keyboard.
    fn number(&self, c: char, caps: bool) -> Option<Strokes> {
        let own = |c| self.characters.get(&(c, caps)).copied();
        let mut strokes = Strokes::from_slice(&[Stroke {
            key: own('u')?.key,
            shift: true,
            alt_gr: false,
            ctrl: true,
        }]);
        for digit in format!("{:x}", u32::from(c)).chars() {
            strokes.push(own(digit)?);
        }
        strokes.push(Stroke {
            key: SPACE,
            ..Default::default()
        });
        Some(strokes)
    }
    /// The presses and releases of `strokes` while the client holds the level keys of `held`,
    /// which are down again afterwards.
    fn events(&self, strokes: &[Stroke], held: u8) -> Events {
        let down = |(bit, _): &(usize, &u16)| (held >> bit) & 1 != 0;
        let held = LEVEL_KEYS.iter().enumerate().filter(down);
        let (thirds, mut shifts): (Vec<u16>, Vec<u16>) = held
            .map(|(_, &key)| key)
            .partition(|&key| Some(key) == self.alt_gr);
        shifts.retain(|&key| key != RIGHT_ALT);
        let mut events = Events::new();
        for stroke in strokes {
            let mut around = smallvec::SmallVec::<[(u16, bool); 4]>::new();
            if stroke.ctrl {
                around.push((LEFT_CTRL, true));
            }
            let mut level = |wanted: bool, press: u16, held: &[u16]| {
                if wanted && held.is_empty() {
                    around.push((press, true));
                } else if !wanted {
                    around.extend(held.iter().map(|&key| (key, false)));
                }
            };
            level(stroke.shift, LEFT_SHIFT, &shifts);
            if let Some(key) = self.alt_gr {
                level(stroke.alt_gr, key, &thirds);
            }
            events.extend(around.iter().copied());
            events.extend([(stroke.key, true), (stroke.key, false)]);
            events.extend(around.iter().rev().map(|&(key, down)| (key, !down)));
        }
        events
    }
}

/// GNOME's layout in use: the first of its recently used `sources` that is still one of them.
fn gnome_source(
    sources: &[(String, String)],
    recent: &[(String, String)],
    options: &[String],
) -> Option<Source> {
    let mut used = recent.iter().filter(|source| sources.contains(source));
    let (kind, name) = used.next().or(sources.first())?;
    // An input method types on a layout of its own.
    if kind != "xkb" {
        return None;
    }
    let (layout, variant) = name.split_once('+').unwrap_or((name, ""));
    Some(Source::Names {
        layouts: layout.into(),
        variants: variant.into(),
        options: options.join(","),
        group: 0,
    })
}
fn gnome() -> Result<Source> {
    const INPUT: &str = "org.gnome.desktop.input-sources";
    let answer = crate::dbus::session()?.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.Settings"),
        "ReadAll",
        &(&[INPUT][..],),
    )?;
    let mut all: HashMap<String, HashMap<String, OwnedValue>> = answer.body().deserialize()?;
    let mut settings = all.remove(INPUT).context("GNOME tells no input sources")?;
    let mut sources = |key| -> Vec<(String, String)> {
        let value = settings.remove(key);
        value
            .and_then(|value| value.try_into().ok())
            .unwrap_or_default()
    };
    let (sources, recent) = (sources("sources"), sources("mru-sources"));
    let options: Vec<String> = settings
        .remove("xkb-options")
        .and_then(|value| value.try_into().ok())
        .unwrap_or_default();
    gnome_source(&sources, &recent, &options).context("GNOME uses no layout of its own")
}
/// The X server's layouts, as `setxkbmap` and the desktops leave them, and the one in use.
fn x11() -> Result<Source> {
    use x11rb::protocol::{
        xkb::{ConnectionExt as _, ID},
        xproto::{AtomEnum, ConnectionExt as _},
    };
    let (server, root) = desktop::x11::root_connection()?;
    let names = server
        .intern_atom(false, b"_XKB_RULES_NAMES")?
        .reply()?
        .atom;
    let names = server.get_property(false, root, names, AtomEnum::STRING, 0, 1024)?;
    let names = names.reply()?.value;
    let mut names = names.split(|&byte| byte == 0).skip(2);
    let mut next = || String::from_utf8_lossy(names.next().unwrap_or_default()).into_owned();
    let (layouts, variants, options) = (next(), next(), next());
    anyhow::ensure!(!layouts.is_empty(), "the X server names no keyboard layout");
    server.xkb_use_extension(1, 0)?.reply()?;
    let state = server.xkb_get_state(ID::USE_CORE_KBD.into())?.reply()?;
    Ok(Source::Names {
        layouts,
        variants,
        options,
        group: u8::from(state.group).into(),
    })
}
/// The layout in use, asked where each desktop tells it: a compositor tells its number only to
/// the program with the focus.
fn in_use() -> Result<Source> {
    if !desktop::is_wayland() {
        return x11();
    }
    let names = desktop::desktop_names();
    if names.iter().any(|name| name == "gnome") {
        return gnome();
    }
    let mut group = 0;
    if names.iter().any(|name| name == "kde") {
        let answer = crate::dbus::session()?.call_method(
            Some("org.kde.keyboard"),
            "/Layouts",
            Some("org.kde.KeyboardLayouts"),
            "getLayout",
            &(),
        );
        // An older Plasma says nothing while there is only one.
        group = answer.map_or(Ok(0), |answer| answer.body().deserialize())?;
    }
    let keymap = wayland::keymap()?;
    Ok(Source::Text { keymap, group })
}

struct Discovery {
    ibus: bool,
    layout: Result<Option<(Source, Keys)>>,
}

/// How this host types text.
pub(super) struct Text {
    keys: Keys,
    source: Option<Source>,
    asked: Option<Instant>,
    pending: Option<std::sync::mpsc::Receiver<Discovery>>,
    /// IBus is there to take a character by its number.
    ibus: bool,
    pub(super) caps: bool,
    /// The first half of a surrogate pair.
    surrogate: Option<u16>,
    unread: usize,
    written: Instant,
    warned: Option<Instant>,
}
impl Default for Text {
    fn default() -> Self {
        Self {
            keys: Keys::us(),
            source: None,
            asked: None,
            pending: None,
            ibus: false,
            caps: false,
            surrogate: None,
            unread: 0,
            written: Instant::now(),
            warned: None,
        }
    }
}
impl Text {
    /// The character that `unit` completes.
    pub(super) fn character(&mut self, unit: u16) -> Option<char> {
        if (0xd800..0xdc00).contains(&unit) {
            self.surrogate = Some(unit);
            return None;
        }
        let units = [self.surrogate.take().unwrap_or(unit), unit];
        let units = if units[0] == unit {
            &units[1..]
        } else {
            &units[..]
        };
        char::decode_utf16(units.iter().copied()).flatten().next()
    }
    // A desktop may stop answering with its socket still open. Keep at most
    // one query outstanding and never put that socket on the input thread.
    pub(super) fn discover(&mut self, desktop_keys: bool) {
        if self.pending.is_some() || self.asked.is_some_and(|at| at.elapsed() < ASK) {
            return;
        }
        let previous = self.source.clone();
        let (send, receive) = std::sync::mpsc::channel();
        self.asked = Some(Instant::now());
        self.pending = Some(receive);
        let _ = std::thread::Builder::new()
            .name("keyboard layout".into())
            .spawn(move || {
                let layout = if desktop_keys {
                    in_use().and_then(|source| {
                        if previous.as_ref() == Some(&source) {
                            return Ok(None);
                        }
                        let keys = Keys::of(&source)?;
                        Ok(Some((source, keys)))
                    })
                } else {
                    Ok(None)
                };
                let ibus = crate::dbus::session()
                    .is_ok_and(|bus| crate::dbus::running(&bus, "org.freedesktop.IBus"));
                let _ = send.send(Discovery { ibus, layout });
            });
    }

    pub(super) fn follow(&mut self, keyboard: Option<&uinput::Device>) {
        while let Some(event) = keyboard.and_then(uinput::Device::read) {
            if (event.type_, event.code) == (uinput::EV_LED, uinput::LED_CAPSL) {
                self.caps = event.value != 0;
            }
        }
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok(answer) => {
                    self.ibus = answer.ibus;
                    match answer.layout {
                        Ok(Some((source, keys))) => {
                            self.keys = keys;
                            self.source = Some(source);
                        }
                        Err(error) if self.source.is_none() => {
                            tracing::debug!(error = %format!("{error:#}"), "the desktop's keyboard layout is unknown; text is typed as on a US one");
                        }
                        _ => {}
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
            self.pending = None;
        }
        self.discover(keyboard.is_some());
    }
    /// The key presses that type `c`, `None` when there are none.
    pub(super) fn events(&mut self, c: char, held: u8) -> Option<Events> {
        let caps = self.caps;
        let mut strokes = self.keys.strokes(c, caps);
        if strokes.is_none() && self.ibus {
            strokes = self.keys.number(c, caps);
        }
        if strokes.is_none() && self.warned.is_none_or(|at| at.elapsed() >= WARNING) {
            self.warned = Some(Instant::now());
            // Not which character: it may be of a password.
            tracing::warn!(
                "text was left out: the PC's keyboard layout has no key for one of its characters"
            );
        }
        Some(self.keys.events(&strokes?, held))
    }
    /// Waits until the kernel has room for `events` more.
    pub(super) fn make_room(&mut self, events: usize) {
        if self.written.elapsed() >= BREATH {
            self.unread = 0;
        } else if self.unread + events > UNREAD {
            std::thread::sleep(BREATH);
            self.unread = 0;
        }
        self.unread += events;
        self.written = Instant::now();
    }
}

#[cfg(test)]
impl Text {
    pub(super) fn stall_discovery(&mut self) -> impl Sized + use<> {
        let (send, receive) = std::sync::mpsc::channel();
        self.pending = Some(receive);
        send
    }

    /// Types on `layout`, which stays as it is for the test.
    pub(super) fn on(layout: &str, options: &str) -> Option<Self> {
        let (layout, variant) = layout.split_once('+').unwrap_or((layout, ""));
        let source = Source::Names {
            layouts: layout.into(),
            variants: variant.into(),
            options: options.into(),
            group: 0,
        };
        let keys = Keys::of(&source)
            .inspect_err(|error| eprintln!("skipped: {error:#}"))
            .ok()?;
        Some(Self {
            keys,
            source: Some(source),
            asked: Some(Instant::now() + Duration::from_secs(3600)),
            ..Self::default()
        })
    }
    /// What a program shows for these key presses, and which keys are down at the end.
    pub(super) fn shown(&self, events: &[(u16, bool)], mut held: Vec<u16>) -> (String, Vec<u16>) {
        let map = Keymap::open(self.source.as_ref().unwrap()).unwrap();
        let (mut text, mut dead) = (String::new(), None);
        for &(key, down) in events {
            held.retain(|other| *other != key);
            if !down {
                continue;
            }
            map.typed(self.caps, &held, [key].into_iter(), |_, keysym, typed| {
                if let Some(accent) = DEAD.iter().find(|accent| accent.0 == keysym) {
                    dead = Some(accent);
                } else if let Some(c) = char::from_u32(typed).filter(|c| *c != '\0') {
                    match dead.take() {
                        Some(accent) if c == ' ' => text.extend(accent.2),
                        Some(accent) => {
                            text.extend(unicode_normalization::char::compose(c, accent.1));
                        }
                        None => text.push(c),
                    }
                }
            })
            .unwrap();
            held.push(key);
        }
        (text, held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &mut Text, what: &str, held: &[u16]) -> String {
        let bits = |key: &u16| 1 << LEVEL_KEYS.iter().position(|k| k == key).unwrap();
        let bits = held.iter().map(bits).sum();
        let events: Vec<_> = what
            .chars()
            .filter_map(|c| text.events(c, bits))
            .flatten()
            .collect();
        let (shown, mut left) = text.shown(&events, held.to_vec());
        left.sort_unstable();
        assert_eq!(left, held, "the keys the client holds, and no other");
        shown
    }

    #[test]
    fn text_arrives_as_written_on_every_layout() {
        const ASCII: &str =
            "The quick brown fox: yzAZ 0123456789 @#$%^&*()_+-=[]{}\\|;'\"<>,./?`~!";
        for (layout, own) in [
            ("us", ""),
            ("gb", "£"),
            ("de", "äöüÄÖÜß€éèêáà§°"),
            ("fr", "éèêëàâùûîïôçÉÀ€"),
            ("es", "ñÑáéíóúü¿¡ç"),
            ("br", "ãõáéâêçÇ"),
            ("us+intl", "éüñç"),
        ] {
            let Some(mut text) = Text::on(layout, "") else {
                continue;
            };
            for caps in [false, true] {
                text.caps = caps;
                // Whatever the client holds at the moment.
                for held in [&[][..], &[42], &[54], &[42, 100]] {
                    // Caps Lock takes some of a layout's own letters away.
                    let samples = [ASCII, own];
                    for what in if caps { &samples[..1] } else { &samples[..] } {
                        assert_eq!(
                            typed(&mut text, what, held),
                            *what,
                            "{layout} {caps} {held:?}"
                        );
                    }
                }
            }
            assert_eq!(typed(&mut text, "a\tb\n", &[]), "a\tb\r", "{layout}");
        }
    }

    #[test]
    fn a_character_without_a_key_is_left_out_and_never_another_one() {
        for (layout, what, shown) in [
            ("us", "h\u{e9}\u{2713}\u{1f600}!", "h!"),
            ("de", "a\u{2713}b", "ab"),
            // No Latin letters there.
            ("ru", "a\u{436}1\u{427}", "\u{436}1\u{427}"),
        ] {
            let Some(mut text) = Text::on(layout, "") else {
                continue;
            };
            assert_eq!(typed(&mut text, what, &[]), shown, "{layout}");
        }
        // With IBus it goes by its number, in keys of the layout.
        for (layout, digits) in [("us", "1f600"), ("fr", "1f600"), ("de", "1f600")] {
            let Some(mut text) = Text::on(layout, "") else {
                continue;
            };
            text.ibus = true;
            let events = text.events('\u{1f600}', 0).unwrap();
            assert_eq!(events[..2], [(LEFT_CTRL, true), (LEFT_SHIFT, true)]);
            let (shown, held) = text.shown(&events[6..], vec![]);
            assert_eq!((shown, held), (format!("{digits} "), vec![]), "{layout}");
        }
    }

    #[test]
    fn a_moved_third_level_key_is_found() {
        let Some(text) = Text::on("de", "lv3:ralt_alt,lv3:rwin_switch") else {
            return;
        };
        assert_eq!(text.keys.alt_gr, Some(126));
        let (shown, _) = text.shown(
            &text.keys.events(&text.keys.strokes('@', false).unwrap(), 0),
            vec![],
        );
        assert_eq!(shown, "@");
    }

    #[test]
    fn gnome_types_on_the_layout_used_last() {
        let source = |kind: &str, name: &str| (kind.to_owned(), name.to_owned());
        let (us, german) = (source("xkb", "us"), source("xkb", "de+nodeadkeys"));
        let sources = [us.clone(), german.clone(), source("ibus", "mozc-jp")];
        let named = |recent: &[(String, String)]| match gnome_source(&sources, recent, &[])? {
            Source::Names {
                layouts, variants, ..
            } => Some((layouts, variants)),
            Source::Text { .. } => None,
        };
        assert_eq!(named(&[]), Some(source("us", "")));
        assert_eq!(named(&[german, us]), Some(source("de", "nodeadkeys")));
        // One that was taken out of the settings, and an input method.
        assert_eq!(named(&[source("xkb", "fr")]), Some(source("us", "")));
        assert_eq!(named(&[source("ibus", "mozc-jp")]), None);
    }

    #[test]
    fn ascii_has_us_keys() {
        assert_eq!(ascii_key('a'), Some((30, false)));
        assert_eq!(ascii_key('A'), Some((30, true)));
        assert_eq!(ascii_key('?'), Some((53, true)));
        assert_eq!(ascii_key('='), Some((13, false)));
        assert_eq!(ascii_key('é'), None);
        for c in ' '..='~' {
            assert!(ascii_key(c).is_some(), "{c:?} has no key");
        }
    }
}
