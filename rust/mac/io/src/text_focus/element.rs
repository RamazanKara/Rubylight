//! What the Accessibility API says about the focused element, and the text around its cursor.
use super::{
    Read, Window,
    program::{self, Asked, Process},
};
use anyhow::Result;
use butterpollo_input_policy::text_input::{
    self, Focused, FocusedElement, Surrounding, control_type,
};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFBundle, CFDictionary, CFGetTypeID, CFHash, CFNumber, CFRange, CFRetained,
    CFString, CFType, CFURL, CGPoint, CGSize,
};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowLayer,
    kCGWindowOwnerPID,
};
use std::{ffi::c_void, path::Path, ptr::NonNull, time::Instant};

/// How long a program has to answer before it counts as busy, in seconds.
const TIMEOUT: f32 = 0.3;

const SUCCESS: i32 = 0;
const CANNOT_COMPLETE: i32 = -25204;
/// The element has no such attribute, or nothing in it. Every other error leaves open what is.
const ABSENT: [i32; 2] = [-25205, -25212];

const VALUE_POINT: u32 = 1;
const VALUE_SIZE: u32 = 2;
const VALUE_RANGE: u32 = 4;
const VALUE_ERROR: u32 = 5;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementCreateSystemWide() -> *mut CFType;
    fn AXUIElementCreateApplication(pid: i32) -> *mut CFType;
    fn AXUIElementSetMessagingTimeout(element: &CFType, seconds: f32) -> i32;
    fn AXUIElementGetPid(element: &CFType, pid: *mut i32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: &CFType,
        attribute: &CFString,
        value: *mut *mut CFType,
    ) -> i32;
    fn AXUIElementCopyMultipleAttributeValues(
        element: &CFType,
        attributes: &CFArray,
        options: u32,
        values: *mut *mut CFArray,
    ) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: &CFType,
        attribute: &CFString,
        parameter: &CFType,
        value: *mut *mut CFType,
    ) -> i32;
    fn AXUIElementIsAttributeSettable(
        element: &CFType,
        attribute: &CFString,
        settable: *mut u8,
    ) -> i32;
    fn AXUIElementSetAttributeValue(element: &CFType, attribute: &CFString, value: &CFType) -> i32;
    fn AXValueCreate(kind: u32, value: *const c_void) -> *mut CFType;
    fn AXValueGetValue(value: &CFType, kind: u32, into: *mut c_void) -> u8;
    fn AXValueGetTypeID() -> usize;
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

/// The answer to where the focus is.
pub(super) enum Found {
    /// The text field that has it, with its window for a `touch` device, or none.
    Focus(Option<Focused>, Window),
    /// It stays where it was: the program is busy, or it is a window of the host's own.
    Unchanged,
}

/// Has a program describe its pages.
const PAGES: &str = "AXEnhancedUserInterface";

/// Read together, in one question to the program.
const ATTRIBUTES: [&str; 13] = [
    "AXRole",
    "AXSubrole",
    "AXEnabled",
    "AXTitle",
    "AXDescription",
    "AXPlaceholderValue",
    "AXIdentifier",
    "AXDOMIdentifier",
    "AXPosition",
    "AXSize",
    "AXSelectedTextRange",
    "AXNumberOfCharacters",
    "AXWindow",
];

/// What [`ATTRIBUTES`] say, before it is judged.
#[derive(Clone, Debug, Default, PartialEq)]
struct Described {
    role: String,
    /// `None` if it could not be read: it may be a password field's.
    subrole: Option<String>,
    enabled: bool,
    /// Its title, description and placeholder.
    name: String,
    identifier: String,
    /// The value can be changed.
    editable: bool,
    /// All that tells a password field could be read, by its kind or by its name.
    certain: bool,
}

impl Described {
    /// From the answer for each of [`ATTRIBUTES`].
    fn from<'a>(value: impl Fn(&str) -> Option<&'a CFType>, editable: bool) -> Self {
        let mut certain = true;
        let mut text = |name: &str| {
            let text = text(value(name));
            certain &= text.is_some();
            text
        };
        let subrole = text("AXSubrole");
        let mut joined = |names: &[&str]| {
            let texts = names.iter().map(|name| text(name).unwrap_or_default());
            texts.collect::<Vec<_>>().join(" ")
        };
        let name = joined(&["AXTitle", "AXDescription", "AXPlaceholderValue"]);
        let identifier = joined(&["AXIdentifier", "AXDOMIdentifier"]);
        Self {
            role: self::text(value("AXRole")).unwrap_or_default(),
            subrole,
            enabled: value("AXEnabled")
                .and_then(|value| value.downcast_ref::<CFBoolean>())
                .is_none_or(CFBoolean::as_bool),
            name,
            identifier,
            editable,
            certain,
        }
    }
}

/// An attribute's text, empty if the element has none, or `None` if it could not be read: an
/// error stands in its place then.
fn text(value: Option<&CFType>) -> Option<String> {
    let value = value?;
    if let Some(text) = value.downcast_ref::<CFString>() {
        return Some(text.to_string());
    }
    ABSENT
        .contains(&unpack(value, VALUE_ERROR, SUCCESS)?)
        .then(String::new)
}

/// Whether the text around the cursor may be read. `secure_entry`: a program has the keyboard to
/// itself, as for a password box that it draws itself and does not call one.
fn may_read(certain: bool, sensitive: bool, bundle: Option<&str>, secure_entry: bool) -> bool {
    certain && !sensitive && !secure_entry && program::readable(bundle)
}

fn describe(described: Described) -> FocusedElement {
    let role = described.role.as_str();
    let subrole = described.subrole.as_deref();
    FocusedElement {
        control_type: match role {
            "AXTextField" => control_type::EDIT,
            "AXTextArea" => control_type::DOCUMENT,
            "AXComboBox" => control_type::COMBO_BOX,
            "AXIncrementor" => control_type::SPINNER,
            _ => 0,
        },
        enabled: described.enabled,
        password: subrole.is_none_or(|subrole| subrole == "AXSecureTextField"),
        read_only: Some(!described.editable),
        text_pattern: false,
        aria_role: if subrole == Some("AXSearchField") {
            "searchbox".into()
        } else {
            String::new()
        },
        name: described.name,
        automation_id: described.identifier,
        ..Default::default()
    }
}

/// The part of a text of `length` UTF-16 units to read: `max` either side of the selection, all
/// within the field.
fn around((start, selected): (usize, usize), length: usize, max: usize) -> (usize, usize) {
    let start = start.min(length);
    let end = start.saturating_add(selected.min(max)).min(length);
    (
        start.saturating_sub(max),
        end.saturating_add(max).min(length),
    )
}

/// The programs that were asked to describe their pages, by all watchers.
static ASKED: Asked = Asked::new();

/// The program that has this process id now, or `None` if nobody may say, as for another user's.
fn running(pid: i32) -> Option<Process> {
    let record = crate::process::record(u32::try_from(pid).ok()?)?;
    Some(Process {
        pid,
        unique: record.unique,
        version: record.version,
    })
}

/// What the application in front is, read once each time another one comes there.
struct Front {
    process: Process,
    bundle: Option<String>,
    /// It describes its pages only once asked ([`Reader::ask_pages`]).
    browser: bool,
}

impl Front {
    fn new(process: Process) -> Self {
        let application = u32::try_from(process.pid)
            .ok()
            .and_then(crate::process::image_path)
            .and_then(|path| program::application(Path::new(&path)));
        let bundle = application.as_deref().and_then(bundle_id);
        let browser = bundle.as_deref().is_some_and(program::firefox)
            || application.as_deref().is_some_and(program::chromium);
        Self {
            process,
            bundle,
            browser,
        }
    }
}

fn bundle_id(application: &Path) -> Option<String> {
    let url = CFURL::from_directory_path(application)?;
    let info = CFBundle::info_dictionary_in_directory(Some(&url))?;
    // SAFETY: an Info.plist has string keys.
    let info = unsafe { info.cast_unchecked::<CFString, CFType>() };
    let id = info.get(&CFString::from_static_str("CFBundleIdentifier"))?;
    Some(id.downcast_ref::<CFString>()?.to_string())
}

pub(super) struct Reader {
    everywhere: Option<CFRetained<CFType>>,
    attributes: CFRetained<CFArray<CFString>>,
    front: Option<Front>,
    /// The programs this watcher joined in [`ASKED`].
    joined: Vec<Process>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        for process in self.joined.drain(..) {
            ASKED.leave(process, running, || {
                // SAFETY: a create function; the element is ours.
                if let Some(program) = unsafe { owned(AXUIElementCreateApplication(process.pid)) } {
                    set_pages(&program, false);
                }
            });
        }
    }
}

impl Reader {
    pub(super) fn new() -> Self {
        // SAFETY: a create function without arguments; the element is ours.
        let everywhere = unsafe { owned(AXUIElementCreateSystemWide()) };
        if let Some(everywhere) = &everywhere {
            // SAFETY: a live element. On this one it holds for every element of this process.
            unsafe { AXUIElementSetMessagingTimeout(everywhere, TIMEOUT) };
        }
        let names = ATTRIBUTES.map(CFString::from_static_str);
        Self {
            everywhere,
            attributes: CFArray::from_retained_objects(&names),
            front: None,
            joined: Vec::new(),
        }
    }

    /// Browsers describe their pages only once an assistive program asks, and Chrome takes about
    /// two seconds from then on. Only browsers and Electron programs that tell of no focus are
    /// asked: some programs move their windows differently afterwards. It is taken back once
    /// nobody watches.
    fn ask_pages(&mut self, program: &CFType, process: Process) {
        let joins = !self.joined.contains(&process);
        if joins {
            self.joined.push(process);
        }
        let is_on = || {
            copy(program, PAGES).is_ok_and(|value| {
                value
                    .downcast_ref::<CFBoolean>()
                    .is_some_and(CFBoolean::as_bool)
            })
        };
        ASKED.ask(process, joins, Instant::now(), is_on, || {
            set_pages(program, true);
        });
    }

    /// Reads what the program in front is, if that is another one now.
    fn comes_to_front(&mut self, pid: i32) {
        let process = running(pid);
        if self.front.as_ref().map(|front| front.process) != process {
            self.front = process.map(Front::new);
        }
    }

    /// The field with the focus in `program`, whether or not it is in front.
    fn focused_in(&mut self, program: &CFType, pid: i32, max_text: usize, touch: bool) -> Found {
        self.comes_to_front(pid);
        match copy(program, "AXFocusedUIElement") {
            Ok(element) => self.read(&element, pid, max_text, touch),
            Err(CANNOT_COMPLETE) => Found::Unchanged,
            Err(_) => {
                let browser = self.front.as_ref().filter(|front| touch && front.browser);
                if let Some(process) = browser.map(|front| front.process) {
                    self.ask_pages(program, process);
                }
                Found::Focus(None, None)
            }
        }
    }

    fn read(&self, element: &CFType, pid: i32, max_text: usize, touch: bool) -> Found {
        let mut values = std::ptr::null_mut();
        // SAFETY: live objects and a live local; the array is ours.
        let answer = unsafe {
            AXUIElementCopyMultipleAttributeValues(
                element,
                self.attributes.as_opaque(),
                0,
                &mut values,
            )
        };
        if answer == CANNOT_COMPLETE {
            return Found::Unchanged;
        }
        // SAFETY: the array of a successful copy is ours.
        let Some(values) = NonNull::new(values).filter(|_| answer == SUCCESS) else {
            return Found::Focus(None, None);
        };
        // SAFETY: as above.
        let values = unsafe { CFRetained::from_raw(values) };
        // One per attribute; what an element does not have is an error value in its place.
        let value = |name: &str| {
            let at = ATTRIBUTES.iter().position(|attribute| *attribute == name)?;
            if at >= values.len() {
                return None;
            }
            // SAFETY: within the array, which holds CF objects and outlives the use.
            unsafe { values.value_at_index(at as isize).cast::<CFType>().as_ref() }
        };
        let described = Described::from(value, settable(element, "AXValue"));
        let certain = described.certain;
        let Some(field) = text_input::classify(&describe(described)) else {
            return Found::Focus(None, None);
        };
        let bounds = touch
            .then(|| place(value("AXPosition")?, value("AXSize")?))
            .flatten();
        let window = touch
            .then(|| {
                // SAFETY: no arguments. In place of a missing window there is an error value.
                let element = unsafe { AXUIElementGetTypeID() };
                let window = value("AXWindow").filter(|it| CFGetTypeID(Some(it)) == element)?;
                let (at, size) = (
                    copy(window, "AXPosition").ok()?,
                    copy(window, "AXSize").ok()?,
                );
                Some((CFHash(Some(window)) as u64, place(&at, &size)?))
            })
            .flatten();
        let bundle = self
            .front
            .as_ref()
            .and_then(|front| front.bundle.as_deref());
        // SAFETY: no arguments; it only reads, and needs no permission.
        let secure_entry = unsafe { IsSecureEventInputEnabled() != 0 };
        let surrounding = (max_text > 0
            && may_read(certain, field.sensitive, bundle, secure_entry))
        .then(|| {
            let nothing = CFRange {
                location: 0,
                length: 0,
            };
            let range = unpack(value("AXSelectedTextRange")?, VALUE_RANGE, nothing)?;
            let length = value("AXNumberOfCharacters")?
                .downcast_ref::<CFNumber>()?
                .as_i64()?;
            surrounding(element, range, usize::try_from(length).ok()?, max_text)
        })
        .flatten();
        let hash = CFHash(Some(element)) as u64;
        let focused = Focused {
            field,
            element: text_input::element_id(&[pid, hash as i32, (hash >> 32) as i32]),
            surrounding,
            bounds,
            rect: None,
        };
        Found::Focus(Some(focused), window)
    }

    fn look(&mut self, max_text: usize, touch: bool) -> Found {
        let Some(everywhere) = &self.everywhere else {
            return Found::Focus(None, None);
        };
        // macOS does not say it for every program: with Chrome in front it "cannot complete". The
        // front window's program is asked itself then.
        let program = copy(everywhere, "AXFocusedApplication").ok().or_else(|| {
            // SAFETY: a create function; the element is ours.
            front_program().and_then(|pid| unsafe { owned(AXUIElementCreateApplication(pid)) })
        });
        let Some(program) = program else {
            return Found::Focus(None, None);
        };
        let mut pid = 0;
        // SAFETY: a live element and a live local.
        if unsafe { AXUIElementGetPid(&program, &mut pid) } != SUCCESS {
            return Found::Focus(None, None);
        }
        if pid == std::process::id() as i32 {
            return Found::Unchanged;
        }
        self.focused_in(&program, pid, max_text, touch)
    }
}

/// `[left, top, right, bottom]` of an element's position and size.
fn place(at: &CFType, size: &CFType) -> Option<[i32; 4]> {
    let at: CGPoint = unpack(at, VALUE_POINT, CGPoint::ZERO)?;
    let size: CGSize = unpack(size, VALUE_SIZE, CGSize::ZERO)?;
    let rect = [
        at.x.round() as i32,
        at.y.round() as i32,
        (at.x + size.width).round() as i32,
        (at.y + size.height).round() as i32,
    ];
    (rect[2] > rect[0] && rect[3] > rect[1]).then_some(rect)
}

impl Read for Reader {
    fn permitted(&self) -> bool {
        // SAFETY: no arguments; it never shows a prompt.
        unsafe { AXIsProcessTrusted() != 0 }
    }

    fn locked(&self) -> Result<bool> {
        crate::process::session_locked()
    }

    fn focused(&mut self, max_text: usize, touch: bool) -> Found {
        // The thread has no pool of its own, and what the system leaves in one would stay.
        autoreleasepool(|_| self.look(max_text, touch))
    }
}

/// # Safety
/// `object` is null or a CF object that the caller owns.
unsafe fn owned(object: *mut CFType) -> Option<CFRetained<CFType>> {
    // SAFETY: the caller's promise.
    NonNull::new(object).map(|object| unsafe { CFRetained::from_raw(object) })
}

fn copy(element: &CFType, attribute: &'static str) -> Result<CFRetained<CFType>, i32> {
    let attribute = CFString::from_static_str(attribute);
    let mut value = std::ptr::null_mut();
    // SAFETY: live objects and a live local; a copied value is ours.
    unsafe {
        let answer = AXUIElementCopyAttributeValue(element, &attribute, &mut value);
        let value = owned(value);
        if answer == SUCCESS {
            value.ok_or(answer)
        } else {
            Err(answer)
        }
    }
}

/// The program of the frontmost ordinary window. Read from the window list, which unlike
/// `NSWorkspace` needs no run loop to be up to date.
fn front_program() -> Option<i32> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let windows = CGWindowListCopyWindowInfo(options, kCGNullWindowID)?;
    // SAFETY: documented as an array of dictionaries with string keys.
    let windows = unsafe { windows.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    let number = |window: &CFDictionary<CFString, CFType>, key: &CFString| {
        window.get(key)?.downcast_ref::<CFNumber>()?.as_i32()
    };
    // Front to back. Menus, panels and the pointer are on other layers.
    windows.iter().find_map(|window| {
        // SAFETY: the keys are constants of the framework.
        let (layer, owner) = unsafe { (kCGWindowLayer, kCGWindowOwnerPID) };
        (number(&window, layer)? == 0).then(|| number(&window, owner))?
    })
}

fn set_pages(program: &CFType, on: bool) {
    let name = CFString::from_static_str(PAGES);
    // SAFETY: live objects. Chrome does as told and still answers with an error.
    unsafe { AXUIElementSetAttributeValue(program, &name, CFBoolean::new(on).as_ref()) };
}

fn settable(element: &CFType, attribute: &'static str) -> bool {
    let attribute = CFString::from_static_str(attribute);
    let mut settable = 0;
    // SAFETY: live objects and a live local.
    unsafe {
        AXUIElementIsAttributeSettable(element, &attribute, &mut settable) == SUCCESS
            && settable != 0
    }
}

/// The struct in an `AXValue` of `kind`, whose type is `T`; `into` is overwritten.
fn unpack<T>(value: &CFType, kind: u32, mut into: T) -> Option<T> {
    // SAFETY: only for an AXValue, which checks its own kind; every caller pairs the kind with
    // the struct it holds.
    unsafe {
        (CFGetTypeID(Some(value)) == AXValueGetTypeID()
            && AXValueGetValue(value, kind, (&raw mut into).cast()) != 0)
            .then_some(into)
    }
}

fn surrounding(
    element: &CFType,
    selected: CFRange,
    length: usize,
    max_text: usize,
) -> Option<Surrounding> {
    let selection = (
        usize::try_from(selected.location).ok()?,
        usize::try_from(selected.length).ok()?,
    );
    let (from, to) = around(selection, length, max_text);
    let text = if from == to {
        String::new()
    } else {
        let range = CFRange {
            location: from as isize,
            length: (to - from) as isize,
        };
        let attribute = CFString::from_static_str("AXStringForRange");
        let mut value = std::ptr::null_mut();
        // SAFETY: the range is a live CFRange as its kind says, all objects are live, and both
        // the created and the copied one are ours.
        let value = unsafe {
            let range = owned(AXValueCreate(VALUE_RANGE, (&raw const range).cast()))?;
            let answer =
                AXUIElementCopyParameterizedAttributeValue(element, &attribute, &range, &mut value);
            owned(value).filter(|_| answer == SUCCESS)?
        };
        value.downcast_ref::<CFString>()?.to_string()
    };
    let start = selection.0.min(length) - from;
    Some(Surrounding {
        selection: Some((start, (start + selection.1).min(to - from))),
        text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use butterpollo_input_policy::text_input::InputType;

    fn field(role: &str, subrole: &str, name: &str) -> Described {
        Described {
            role: role.into(),
            subrole: Some(subrole.into()),
            enabled: true,
            name: name.into(),
            editable: true,
            ..Default::default()
        }
    }

    fn kind(described: Described) -> Option<InputType> {
        text_input::classify(&describe(described)).map(|field| field.input_type)
    }

    #[test]
    fn text_fields_are_told_from_everything_else() {
        assert_eq!(kind(field("AXTextField", "", "")), Some(InputType::Text));
        assert_eq!(
            kind(field("AXTextField", "AXSearchField", "")),
            Some(InputType::Search)
        );
        assert_eq!(
            kind(field("AXTextArea", "", "")),
            Some(InputType::Multiline)
        );
        assert_eq!(kind(field("AXComboBox", "", "")), Some(InputType::Text));
        assert_eq!(
            kind(field("AXTextField", "", "Address and search bar")),
            Some(InputType::Url)
        );
        for role in ["AXButton", "AXWebArea", "AXPopUpButton", "AXStaticText", ""] {
            assert_eq!(kind(field(role, "", "")), None, "{role}");
        }
    }

    #[test]
    fn a_password_field_is_never_read() {
        let secure =
            text_input::classify(&describe(field("AXTextField", "AXSecureTextField", ""))).unwrap();
        assert_eq!(secure.input_type, InputType::Password);
        assert!(secure.sensitive);
    }

    /// A text field as a program answers, `error` in the place of the attribute `at`.
    fn answered(at: &str, error: i32) -> Described {
        // SAFETY: a live number of the kind named; the value is ours.
        let error = unsafe { owned(AXValueCreate(VALUE_ERROR, (&raw const error).cast())) };
        let (role, title) = (
            CFString::from_static_str("AXTextField"),
            CFString::from_static_str("Name"),
        );
        Described::from(
            |name| match name {
                name if name == at => error.as_deref(),
                "AXRole" => Some(role.as_ref()),
                _ => Some(title.as_ref()),
            },
            true,
        )
    }

    #[test]
    fn what_could_not_be_read_may_be_a_password() {
        const FAILURE: i32 = -25200;
        for name in [
            "AXSubrole",
            "AXTitle",
            "AXDescription",
            "AXPlaceholderValue",
        ] {
            for error in ABSENT {
                assert!(answered(name, error).certain, "{name} {error}");
            }
            for error in [CANNOT_COMPLETE, FAILURE] {
                assert!(!answered(name, error).certain, "{name} {error}");
            }
        }
        assert_eq!(
            kind(answered("AXSubrole", ABSENT[1])),
            Some(InputType::Text)
        );
        assert_eq!(
            kind(answered("AXSubrole", CANNOT_COMPLETE)),
            Some(InputType::Password)
        );
    }

    #[test]
    fn text_is_read_only_where_nothing_speaks_against_it() {
        let notes = Some("com.apple.Notes");
        assert!(may_read(true, false, notes, false));
        assert!(!may_read(false, false, notes, false), "an unread attribute");
        assert!(!may_read(true, true, notes, false), "a password");
        assert!(!may_read(true, false, notes, true), "secure keyboard entry");
        assert!(!may_read(true, false, Some("com.apple.Terminal"), false));
    }

    #[test]
    fn another_program_with_the_same_process_id_is_looked_at_afresh() {
        let pid = std::process::id() as i32;
        let now = running(pid).unwrap();
        let notes = |process| {
            Some(Front {
                process,
                bundle: Some("com.apple.Notes".into()),
                browser: true,
            })
        };
        let mut reader = Reader::new();
        reader.front = notes(now);
        reader.comes_to_front(pid);
        assert!(reader.front.as_ref().unwrap().bundle.is_some(), "the same");
        for before in [
            Process {
                unique: now.unique - 1,
                ..now
            },
            Process {
                version: now.version.wrapping_sub(1),
                ..now
            },
        ] {
            reader.front = notes(before);
            reader.comes_to_front(pid);
            let front = reader.front.as_ref().unwrap();
            assert_eq!((front.process, front.bundle.as_deref()), (now, None));
            assert!(!front.browser);
        }
        reader.comes_to_front(-1);
        assert!(reader.front.is_none(), "nobody may say");
    }

    #[test]
    fn a_program_is_known_by_its_bundle() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("Some.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        assert_eq!(bundle_id(&app), None);
        std::fs::write(
            app.join("Contents/Info.plist"),
            "<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>org.some</string></dict></plist>",
        )
        .unwrap();
        assert_eq!(bundle_id(&app).as_deref(), Some("org.some"));
    }

    #[test]
    fn what_cannot_be_changed_is_no_field() {
        for change in [
            |it: &mut Described| it.editable = false,
            |it: &mut Described| it.enabled = false,
        ] {
            let mut it = field("AXTextArea", "", "");
            change(&mut it);
            assert_eq!(kind(it), None);
        }
    }

    #[test]
    fn only_the_text_near_the_cursor_is_read_and_none_past_the_field() {
        assert_eq!(around((0, 0), 0, 64), (0, 0));
        assert_eq!(around((5, 0), 10, 64), (0, 10));
        assert_eq!(around((500, 0), 1000, 64), (436, 564));
        assert_eq!(around((500, 10), 1000, 64), (436, 574));
        assert_eq!(around((100, 800), 1000, 64), (36, 228));
        assert_eq!(around((2000, 5), 1000, 64), (936, 1000));
    }
}
