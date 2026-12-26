//! US scancode table and the scan codes of other keyboard layouts, from the XKB layout a Windows
//! layout id names.

pub use butterpollo_input_policy::keyboard_layout::SCANCODES;

/// The scan code of each virtual key on one Windows keyboard layout: letters and digits from the
/// XKB layout of the same language, the rest where the US layout has them. Nothing is loaded
/// into the desktop; the user's layout switcher shows nothing new during a stream.
#[derive(Clone, PartialEq, Eq)]
pub struct Layout {
    klid: u32,
    scancodes: [u8; 256],
}

impl std::fmt::Debug for Layout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Layout({:08X})", self.klid)
    }
}

/// The XKB layout and variant for the Windows layouts clients report.
fn xkb_name(klid: u32) -> Option<(&'static str, &'static str)> {
    // Layouts whose id's high word picks a variant.
    Some(match klid {
        0x0001_0409 => ("us", "dvorak"),
        0x0003_0409 => ("us", "dvorak-l"),
        0x0004_0409 => ("us", "dvorak-r"),
        0x0002_0409 => ("us", "intl"),
        0x0001_0407 => ("de", "T3"),
        0x0001_040c | 0x0000_080c | 0x0001_080c => ("be", ""),
        0x0001_0415 => ("pl", "qwertz"),
        0x0001_0405 => ("cz", "qwerty"),
        0x0001_041f => ("tr", "f"),
        0x0001_0408 | 0x0000_0408 => ("gr", ""),
        0x0001_040e | 0x0000_040e => ("hu", ""),
        0x0000_100c => ("ch", "fr"),
        0x0000_0807 => ("ch", ""),
        0x0000_0c0c | 0x0000_1009 | 0x0001_1009 => ("ca", ""),
        0x0000_0809 | 0x0000_0452 => ("gb", ""),
        0x0000_1809 => ("ie", ""),
        0x0000_080a => ("latam", ""),
        0x0000_0416 | 0x0001_0416 => ("br", ""),
        0x0000_0816 => ("pt", ""),
        0x0000_0813 => ("be", ""),
        // An unknown high word names an unsupported keyboard variant. Using its
        // base language would silently send keys to the wrong physical positions.
        _ if klid >> 16 != 0 => return None,
        _ => match klid & 0x3ff {
            0x01 => ("ara", ""),
            0x02 => ("bg", ""),
            0x05 => ("cz", ""),
            0x06 => ("dk", ""),
            0x07 => ("de", ""),
            0x08 => ("gr", ""),
            0x09 => ("us", ""),
            0x0a => ("es", ""),
            0x0b => ("fi", ""),
            0x0c => ("fr", ""),
            0x0d => ("il", ""),
            0x0e => ("hu", ""),
            0x0f => ("is", ""),
            0x10 => ("it", ""),
            0x11 => ("jp", ""),
            0x12 => ("kr", ""),
            0x13 => ("nl", ""),
            0x14 => ("no", ""),
            0x15 => ("pl", ""),
            0x16 => ("br", ""),
            0x18 => ("ro", ""),
            0x19 => ("ru", ""),
            0x1a => ("hr", ""),
            0x1b => ("sk", ""),
            0x1c => ("al", ""),
            0x1d => ("se", ""),
            0x1e => ("th", ""),
            0x1f => ("tr", ""),
            0x22 => ("ua", ""),
            0x23 => ("by", ""),
            0x24 => ("si", ""),
            0x25 => ("ee", ""),
            0x26 => ("lv", ""),
            0x27 => ("lt", ""),
            0x2a => ("vn", ""),
            0x2f => ("mk", ""),
            0x37 => ("ge", ""),
            0x3f => ("kz", ""),
            0x04 => ("cn", ""),
            _ => return None,
        },
    })
}

mod xkb {
    use std::ffi::{c_char, c_int, c_void};
    #[repr(C)]
    pub struct RuleNames {
        pub rules: *const c_char,
        pub model: *const c_char,
        pub layout: *const c_char,
        pub variant: *const c_char,
        pub options: *const c_char,
    }
    pub type Ptr = *mut c_void;
    pub type ContextNew = unsafe extern "C" fn(c_int) -> Ptr;
    pub type Unref = unsafe extern "C" fn(Ptr);
    pub type KeymapNew = unsafe extern "C" fn(Ptr, *const RuleNames, c_int) -> Ptr;
    pub type KeymapText = unsafe extern "C" fn(Ptr, *const c_char, c_int, c_int) -> Ptr;
    pub type Syms = unsafe extern "C" fn(Ptr, u32, u32, u32, *mut *const u32) -> c_int;
    pub type StateNew = unsafe extern "C" fn(Ptr) -> Ptr;
    pub type StateMask = unsafe extern "C" fn(Ptr, u32, u32, u32, u32, u32, u32) -> c_int;
    pub type StateKey = unsafe extern "C" fn(Ptr, u32, c_int) -> c_int;
    pub type StateSym = unsafe extern "C" fn(Ptr, u32) -> u32;
}

/// XKB numbers keys eight above evdev.
const XKB_OFFSET: u32 = 8;

/// A desktop's keymap, and which of its layouts is in use.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Source {
    /// As a compositor hands it to its programs.
    Text { keymap: Vec<u8>, group: u32 },
    /// Lists with commas of the same length, as the desktop's settings have them.
    Names {
        layouts: String,
        variants: String,
        options: String,
        group: u32,
    },
}

/// A keymap of libxkbcommon.
pub(crate) struct Keymap {
    library: libloading::Library,
    context: xkb::Ptr,
    keymap: xkb::Ptr,
    group: u32,
}
impl Keymap {
    pub(crate) fn open(source: &Source) -> anyhow::Result<Self> {
        use anyhow::{Context, ensure};
        use std::ffi::CString;
        // SAFETY: the symbols have the signatures xkbcommon.h gives them, the strings outlive the
        // calls, and `Keymap` unreferences each object once while the library is loaded.
        unsafe {
            let library = libloading::Library::new("libxkbcommon.so.0")
                .context("libxkbcommon.so.0 is needed for keyboard layouts")?;
            let context = library.get::<xkb::ContextNew>(b"xkb_context_new\0")?(0);
            ensure!(!context.is_null(), "libxkbcommon gave no context");
            let mut map = Self {
                library,
                context,
                keymap: std::ptr::null_mut(),
                group: 0,
            };
            match source {
                Source::Text { keymap, group } => {
                    let end = keymap.iter().position(|&byte| byte == 0);
                    let text = CString::new(&keymap[..end.unwrap_or(keymap.len())])?;
                    let new = map.get::<xkb::KeymapText>(b"xkb_keymap_new_from_string\0")?;
                    map.keymap = new(context, text.as_ptr(), 1, 0);
                    map.group = *group;
                    ensure!(!map.keymap.is_null(), "the desktop's keymap is unreadable");
                }
                Source::Names {
                    layouts,
                    variants,
                    options,
                    group,
                } => {
                    let layout = CString::new(layouts.as_str())?;
                    let variant = CString::new(variants.as_str())?;
                    let options = CString::new(options.as_str())?;
                    let names = xkb::RuleNames {
                        rules: c"evdev".as_ptr(),
                        model: c"pc105".as_ptr(),
                        layout: layout.as_ptr(),
                        variant: variant.as_ptr(),
                        options: options.as_ptr(),
                    };
                    let new = map.get::<xkb::KeymapNew>(b"xkb_keymap_new_from_names\0")?;
                    map.keymap = new(context, &names, 0);
                    map.group = *group;
                    ensure!(
                        !map.keymap.is_null(),
                        "the keyboard layout {layout:?} is not installed"
                    );
                }
            }
            Ok(map)
        }
    }
    /// # Safety
    /// `T` is the signature xkbcommon.h gives the symbol, which must not outlive `self`.
    unsafe fn get<T: Copy>(&self, name: &[u8]) -> anyhow::Result<T> {
        // SAFETY: as the caller promises.
        Ok(*unsafe { self.library.get::<T>(name) }?)
    }
    /// The unshifted keysym of each evdev key below 0x59.
    fn base_keysyms(&self) -> anyhow::Result<[u32; 0x59]> {
        let mut out = [0; 0x59];
        // SAFETY: the keysym array belongs to the keymap and is read before that goes.
        unsafe {
            let syms = self.get::<xkb::Syms>(b"xkb_keymap_key_get_syms_by_level\0")?;
            for (code, slot) in out.iter_mut().enumerate().skip(1) {
                let mut list = std::ptr::null();
                let key = code as u32 + XKB_OFFSET;
                if syms(self.keymap, key, self.group, 0, &mut list) > 0 && !list.is_null() {
                    *slot = *list;
                }
            }
        }
        Ok(out)
    }
    /// What each of `keys` types while `held` keys are down: its keysym and its character, 0 for
    /// none.
    pub(crate) fn typed(
        &self,
        caps: bool,
        held: &[u16],
        keys: impl Iterator<Item = u16>,
        mut each: impl FnMut(u16, u32, u32),
    ) -> anyhow::Result<()> {
        // SAFETY: the state holds its own reference to the keymap and is unreferenced once.
        unsafe {
            let unref = self.get::<xkb::Unref>(b"xkb_state_unref\0")?;
            let mask = self.get::<xkb::StateMask>(b"xkb_state_update_mask\0")?;
            let press = self.get::<xkb::StateKey>(b"xkb_state_update_key\0")?;
            let keysym = self.get::<xkb::StateSym>(b"xkb_state_key_get_one_sym\0")?;
            let character = self.get::<xkb::StateSym>(b"xkb_state_key_get_utf32\0")?;
            let state = self.get::<xkb::StateNew>(b"xkb_state_new\0")?(self.keymap);
            anyhow::ensure!(!state.is_null(), "libxkbcommon gave no keyboard state");
            // Lock is the second of the eight real modifiers of every keymap.
            mask(state, 0, 0, if caps { 2 } else { 0 }, 0, 0, self.group);
            for &key in held {
                press(state, u32::from(key) + XKB_OFFSET, 1);
            }
            for key in keys {
                let code = u32::from(key) + XKB_OFFSET;
                each(key, keysym(state, code), character(state, code));
            }
            unref(state);
        }
        Ok(())
    }
}
impl Drop for Keymap {
    fn drop(&mut self) {
        // SAFETY: both are this value's own references; a missing symbol only leaks them.
        unsafe {
            if let Ok(unref) = self.get::<xkb::Unref>(b"xkb_keymap_unref\0")
                && !self.keymap.is_null()
            {
                unref(self.keymap);
            }
            if let Ok(unref) = self.get::<xkb::Unref>(b"xkb_context_unref\0") {
                unref(self.context);
            }
        }
    }
}

impl Layout {
    /// The layout with this id (KLID).
    pub fn load(klid: u32) -> anyhow::Result<Self> {
        let (layout, variant) = xkb_name(klid)
            .ok_or_else(|| anyhow::anyhow!("keyboard layout {klid:08X} is unknown to this PC"))?;
        let keymap = Keymap::open(&Source::Names {
            layouts: layout.into(),
            variants: variant.into(),
            options: String::new(),
            group: 0,
        })?;
        Ok(Self::from_keysyms(klid, &keymap.base_keysyms()?))
    }

    /// Letters go to the key whose unshifted keysym is that Latin letter. A layout that lacks
    /// some (Cyrillic, Greek) keeps the US place for those, as Windows' own tables do. Digits
    /// stay on the digit row whatever it types unshifted (AZERTY).
    fn from_keysyms(klid: u32, keysyms: &[u32; 0x59]) -> Self {
        let mut scancodes = [0; 256];
        for vk in (0x30..=0x39)
            .chain(0x41..=0x5a)
            .chain(0xba..=0xc0)
            .chain(0xdb..=0xdf)
            .chain([0xe2, 0x20, 0x08, 0x09, 0x0d, 0x1b, 0x14, 0x6a, 0x6b, 0x6d])
        {
            scancodes[vk] = SCANCODES[vk];
        }
        for (scan, &keysym) in keysyms.iter().enumerate().take(0x36).skip(0x10) {
            if let letter @ 0x61..=0x7a = keysym {
                scancodes[letter as usize - 0x20] = scan as u8;
            }
        }
        // What the letters displaced goes where the displaced key's own symbol is, when it is
        // one Windows' OEM keys stand for.
        for (vk, symbol) in [
            (0xba, 0x3bu32),
            (0xbf, 0x2f),
            (0xc0, 0x60),
            (0xdb, 0x5b),
            (0xdc, 0x5c),
            (0xdd, 0x5d),
            (0xde, 0x27),
            (0xbc, 0x2c),
            (0xbe, 0x2e),
            (0xbd, 0x2d),
        ] {
            if let Some(scan) = keysyms.iter().take(0x36).position(|&k| k == symbol) {
                scancodes[vk] = scan as u8;
            }
        }
        Self { klid, scancodes }
    }

    pub fn klid(&self) -> u32 {
        self.klid
    }

    /// The scan code of a virtual key, or None if the layout has no such key outside the
    /// E0 and E1 ones, which every layout puts in the same place.
    pub fn scancode(&self, vk: u16) -> Option<u8> {
        self.scancodes
            .get(usize::from(vk))
            .copied()
            .filter(|&scan| scan != 0)
    }
}

/// The evdev key of a virtual key with a fixed place outside the main block, where the US scan
/// code table alone would name the numpad's key, or a key that has no set-1 code.
pub(crate) fn extended_evdev(vk: u16) -> Option<u16> {
    Some(match vk {
        0x03 => 0x19b, // Break: KEY_BREAK
        0x13 => 119,   // Pause
        0x21 => 104,
        0x22 => 109,
        0x23 => 107,
        0x24 => 102,
        0x25 => 105,
        0x26 => 103,
        0x27 => 106,
        0x28 => 108,
        0x2c => 99,
        0x2d => 110,
        0x2e => 111,
        0x5b => 125,
        0x5c => 126,
        0x5d => 127,
        0x5f => 142,
        0x6f => 98,
        0x7c..=0x87 => 183 + vk - 0x7c,
        0xa3 => 97,
        0xa5 => 100,
        0xa6 => 158,
        0xa7 => 159,
        0xa8 => 173,
        0xa9 => 128,
        0xaa => 217,
        0xab => 156,
        0xac => 172,
        0xad => 113,
        0xae => 114,
        0xaf => 115,
        0xb0 => 163,
        0xb1 => 165,
        0xb2 => 166,
        0xb3 => 164,
        0xb4 => 155,
        0xb5 => 226,
        0xb6 => 148,
        0xb7 => 149,
        0x15 => 122, // Hangul
        0x19 => 123, // Hanja
        0x1c => 92,  // Henkan
        0x1d => 94,  // Muhenkan
        0xf2 => 93,  // Katakana/Hiragana
        0xc1 => 89,  // Ro
        0xc2 => 121, // numpad comma
        _ => return None,
    })
}

/// The evdev key code of a virtual key on the US layout or `layout`.
pub(crate) fn evdev_of_vk(vk: u16, layout: Option<&Layout>) -> Option<u16> {
    if let Some(code) = extended_evdev(vk) {
        return Some(code);
    }
    // Numpad Enter reaches here as VK_RETURN with the extended flag, which the caller handles.
    if let Some(scan) = layout.and_then(|layout| layout.scancode(vk)) {
        return Some(u16::from(scan));
    }
    match SCANCODES.get(usize::from(vk)).copied() {
        // Set-1 codes and evdev codes agree up to F12.
        Some(scan @ 1..=0x58) => Some(u16::from(scan)),
        _ => None,
    }
}

/// The virtual key of an evdev key code on the US layout.
pub(crate) fn vk_of_evdev(code: u16) -> Option<u16> {
    static TABLE: std::sync::LazyLock<std::collections::HashMap<u16, u16>> =
        std::sync::LazyLock::new(|| {
            let mut map = std::collections::HashMap::new();
            // Side-specific modifiers win over the generic ones, as in Windows' raw input.
            for vk in (0xa0..=0xa5).chain(0x08..=0xfe) {
                if matches!(vk, 0x10..=0x12) {
                    continue;
                }
                if let Some(code) = evdev_of_vk(vk, None) {
                    map.entry(code).or_insert(vk);
                }
            }
            map.insert(96, 0x0d);
            map
        });
    TABLE.get(&code).copied()
}

/// The most layout ids one [`Layouts`] reads.
pub const MAX_LAYOUTS: usize = 16;

/// The layouts read for one peer by id, read or failed: each id's file is loaded at most
/// once however often a device reports it, and at most [`MAX_LAYOUTS`] ids are.
pub struct Layouts {
    load: fn(u32) -> anyhow::Result<Layout>,
    read: std::collections::HashMap<u32, Result<Layout, String>>,
    refused: bool,
}

impl Default for Layouts {
    fn default() -> Self {
        Self::with_loader(Layout::load)
    }
}

impl Layouts {
    /// Reads layouts with `load` instead of [`Layout::load`], for tests.
    pub fn with_loader(load: fn(u32) -> anyhow::Result<Layout>) -> Self {
        Self {
            load,
            read: Default::default(),
            refused: false,
        }
    }

    /// The layout with this id, or why it cannot be read, and whether that is new: the
    /// first time this id was asked for, or the first refusal past [`MAX_LAYOUTS`].
    pub fn get(&mut self, klid: u32) -> (Result<Layout, String>, bool) {
        if let Some(read) = self.read.get(&klid) {
            return (read.clone(), false);
        }
        if self.read.len() >= MAX_LAYOUTS {
            let first = !std::mem::replace(&mut self.refused, true);
            return (
                Err(format!(
                    "keyboard layout {klid:08X} is one more than the {MAX_LAYOUTS} this stream reads"
                )),
                first,
            );
        }
        let read = (self.load)(klid).map_err(|error| format!("{error:#}"));
        self.read.insert(klid, read.clone());
        (read, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_follow_the_layout_and_digits_stay() {
        let Ok(french) = Layout::load(0x0000_040c) else {
            eprintln!("skipped: no libxkbcommon or no fr layout here");
            return;
        };
        // AZERTY: A where US has Q, Q where US has A, W where US has Z, M where US has ;.
        assert_eq!(french.scancode(0x41), Some(16));
        assert_eq!(french.scancode(0x51), Some(30));
        assert_eq!(french.scancode(0x57), Some(44));
        assert_eq!(french.scancode(0x4d), Some(39));
        assert_eq!(french.scancode(0x31), Some(2));
        let german = Layout::load(0x0000_0407).unwrap();
        assert_eq!(german.scancode(0x59), Some(44));
        assert_eq!(german.scancode(0x5a), Some(21));
        // Cyrillic layouts keep the Latin letters' US places.
        let russian = Layout::load(0x0000_0419).unwrap();
        assert_eq!(russian.scancode(0x41), Some(30));
    }
    #[test]
    fn keys_outside_the_main_block_do_not_become_numpad_keys() {
        assert_eq!(evdev_of_vk(0x25, None), Some(105));
        assert_eq!(evdev_of_vk(0x64, None), Some(75));
        assert_eq!(evdev_of_vk(0x0d, None), Some(28));
        assert_eq!(evdev_of_vk(0xa3, None), Some(97));
        assert_eq!(vk_of_evdev(105), Some(0x25));
        assert_eq!(vk_of_evdev(30), Some(0x41));
        assert_eq!(vk_of_evdev(42), Some(0xa0));
    }
    #[test]
    fn unknown_ids_are_refused_once_reported() {
        let mut layouts = Layouts::default();
        assert!(layouts.get(0x3ff).0.is_err());
        assert!(!layouts.get(0x3ff).1);
    }
}
