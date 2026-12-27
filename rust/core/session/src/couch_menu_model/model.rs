//! The menu's pages and focus (`docs/couch-menu-design.md` section 4.1). The
//! host fills a [`Snapshot`] (readings, values, availability) and runs the
//! [`Action`]s; the model only turns [`Nav`] into focus changes and actions,
//! so it holds no feature logic.
use std::time::{Duration, Instant};

use butterpollo_input_policy::couch_menu::{Layout, Nav, font};
use rubylight_native_api::radeon::{self, Change, ControlState, Kind, Value};

use super::panel::{Hit, Panel};

mod view;
pub(crate) use view::{Hint, Line, Tint, View, Widget};

/// How long End session and Close game wait for the second press.
pub const CONFIRM: Duration = Duration::from_secs(5);

/// Keys of the extension rows (section 4.3). The host's registry implements
/// each one with that feature's own getter and setter; an item's label is
/// the catalogue string at [`items::label_path`].
pub mod items {
    pub const AUDIO_NIGHT_MODE: &str = "audio_night_mode";
    pub const AUDIO_HEADPHONE_SURROUND: &str = "audio_headphone_surround";
    pub const PRIVACY_CURTAIN: &str = "privacy_curtain";
    pub const SAVE_CLIP: &str = "save_clip";
    /// Built from `native_api::stream_settings::read` with
    /// [`super::Setting::from_radeon`]; its change goes to
    /// `stream_settings::write`.
    pub const ENCODER_FOCUS: &str = "encoder_focus";
    pub const SLEEP_AFTER_IDLE_MINUTES: &str = "sleep_after_idle_minutes";
    pub const ALL: [&str; 6] = [
        AUDIO_NIGHT_MODE,
        AUDIO_HEADPHONE_SURROUND,
        PRIVACY_CURTAIN,
        SAVE_CLIP,
        ENCODER_FOCUS,
        SLEEP_AFTER_IDLE_MINUTES,
    ];

    /// The catalogue path of an item's label.
    pub fn label_path(key: &str) -> String {
        format!("couch_menu/items/{key}")
    }
}

macro_rules! strings {
    ($($(#[$doc:meta])* $field:ident,)*) => {
        /// The menu's own text, from the host catalogue (`couch_menu/<key>`).
        /// Labels of settings and items come with the [`Snapshot`].
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct Strings {
            $($(#[$doc])* pub $field: String,)*
        }

        impl Strings {
            pub const KEYS: &[&str] = &[$(stringify!($field)),*];

            /// Reads every key from `lookup(path)`. A missing string, or one
            /// the font cannot draw, falls back to its English text: one
            /// bad translation must not refuse the whole menu.
            pub fn from_lookup(
                mut lookup: impl FnMut(&str) -> Option<String>,
            ) -> Result<Self, String> {
                Ok(Self {
                    $($field: checked(&mut lookup, stringify!($field))?,)*
                })
            }
        }
    };
}

strings! {
    /// "Host menu"
    title,
    /// "Back to game"
    back_to_game,
    /// "Radeon settings", the main-page row and the page title.
    radeon,
    /// "Restore Radeon settings"
    restore_radeon,
    /// "Back", the first row of the Radeon page.
    back,
    /// "Profile: ", before an active `radeon_profile`.
    profile,
    /// "Disconnect (game keeps running)"
    disconnect,
    /// "End session"
    end_session,
    /// "Quit game"
    close_game,
    /// "Run", the value column of a PC command row.
    run,
    /// "Applies from the next stream"
    next_stream,
    /// "Applies at the next game start"
    next_game_start,
    /// "Press again within 5 s to confirm"
    confirm,
    /// "Working..."
    working,
    /// "Failed: ", before the English failure message.
    failed,
    /// "Needs host control"
    needs_host_control,
    /// "On"
    on,
    /// "Off"
    off,
    /// "A: select  B: back": the keys, a colon and what they do.
    hint,
    /// "close", after the keys of [`Snapshot::close`].
    close,
    /// "Confirm expired - press again"
    confirm_expired,
    /// "Not paired - re-pair in console"
    fail_not_paired,
    /// "That row is not in this menu"
    fail_no_row,
    /// "PC commands off for this device"
    fail_command_permission,
    /// "Command changed - reopen menu"
    fail_command_changed,
    /// "Command did not start - retry"
    fail_command_start,
    /// "Graphics settings not in menu"
    fail_graphics_unavailable,
}

/// The English text a string falls back to when the catalogue has none the
/// font can draw: one bad translation must not refuse the whole menu.
fn fallback_for(key: &str) -> &'static str {
    match key {
        "title" => "Host menu",
        "back_to_game" => "Back to game",
        "radeon" => "Radeon settings",
        "restore_radeon" => "Restore Radeon settings",
        "back" => "Back",
        "profile" => "Profile: ",
        "disconnect" => "Disconnect (game keeps running)",
        "end_session" => "End session",
        "close_game" => "Quit game",
        "run" => "Run",
        "next_stream" => "Applies from the next stream",
        "next_game_start" => "Applies at the next game start",
        "confirm" => "Press again within 5 s to confirm",
        "working" => "Working...",
        "failed" => "Failed: ",
        "needs_host_control" => "Needs host control",
        "on" => "On",
        "off" => "Off",
        "hint" => "A: select  B: back",
        "close" => "close",
        "confirm_expired" => "Confirm expired - press again",
        "fail_not_paired" => "Not paired - re-pair in console",
        "fail_no_row" => "That row is not in this menu",
        "fail_command_permission" => "PC commands off for this device",
        "fail_command_changed" => "Command changed - reopen menu",
        "fail_command_start" => "Command did not start - retry",
        "fail_graphics_unavailable" => "Graphics settings not in menu",
        _ => "Unavailable",
    }
}

fn checked(lookup: &mut impl FnMut(&str) -> Option<String>, key: &str) -> Result<String, String> {
    let path = format!("couch_menu/{key}");
    let fallback = || fallback_for(key).to_owned();
    let Some(text) = lookup(&path) else {
        return Ok(fallback());
    };
    if let Some(c) = font::uncovered(&text) {
        tracing::warn!(path, char = ?c, "couch menu: string the font cannot draw; using the English text");
        return Ok(fallback());
    }
    Ok(text)
}

/// Whether a row shows, and why it cannot change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    Ready,
    /// Shown in grey; the reason shows when the row has focus.
    Locked(String),
    /// Not shown.
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applies {
    Live,
    /// The row carries an "Applies from the next stream" note.
    NextStream,
    /// The row carries an "Applies at the next game start" note.
    NextGameStart,
}

/// What a value row shows and how Left, Right and Accept change it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    Toggle(bool),
    Choice {
        index: usize,
        options: Vec<radeon::Choice>,
    },
    Integer {
        value: i64,
        range: radeon::Range,
        unit: Option<String>,
    },
    /// One-shot action row: Accept (or a tap) triggers it with `Value::Bool(true)`,
    /// while Left and Right do nothing. The string is optional right-aligned status text.
    Action(String),
    /// Shown, never changed: a value of a shape this version does not know.
    Text(String),
}

/// A value row: a Radeon setting, the stream preset or an extension item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    /// The id its [`Change`] carries: the Radeon or stream setting id, or
    /// the item key.
    pub id: String,
    pub label: String,
    pub control: Control,
    pub availability: Availability,
    pub applies: Applies,
    /// Locked with [`Strings::needs_host_control`] unless the caller has it.
    pub needs_host_control: bool,
}

impl Setting {
    /// A row for a native-API setting (`/radeon/settings` or a
    /// `stream_settings` entry), rendered generically by `kind`. Any state
    /// but `configurable` locks it with the host's reason.
    pub fn from_radeon(setting: &radeon::Setting, label: String) -> Self {
        let control = match (setting.kind, &setting.value, setting.range) {
            (Kind::Toggle, Some(Value::Bool(on)), _) => Control::Toggle(*on),
            (Kind::Integer, Some(Value::Integer(value)), Some(range)) => Control::Integer {
                value: *value,
                range,
                unit: setting.unit.clone(),
            },
            (Kind::Choice, Some(Value::Choice(value)), _) => {
                match setting.options.iter().position(|o| &o.value == value) {
                    Some(index) => Control::Choice {
                        index,
                        options: setting.options.clone(),
                    },
                    None => Control::Text(value.clone()),
                }
            }
            (_, Some(Value::Bool(on)), _) => Control::Text(on.to_string()),
            (_, Some(Value::Integer(value)), _) => Control::Text(value.to_string()),
            (_, Some(Value::Choice(value)), _) => Control::Text(value.clone()),
            (_, None, _) => Control::Text(String::new()),
        };
        let availability = match setting.state {
            ControlState::Configurable => Availability::Ready,
            state => Availability::Locked(
                setting
                    .reason
                    .clone()
                    .or_else(|| setting.message.clone())
                    .unwrap_or_else(|| format!("{state:?}")),
            ),
        };
        Self {
            id: setting.id.clone(),
            label,
            control,
            availability,
            applies: Applies::Live,
            needs_host_control: true,
        }
    }
}

/// The Radeon page's content (`current_view`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RadeonPage {
    pub gpu: i32,
    pub name: String,
    /// The active `radeon_profile`, named on the page.
    pub profile: Option<String>,
    pub settings: Vec<Setting>,
}

/// What the host knows when it draws a page; rebuilt on each change and once
/// a second while open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// The main page's read-only line: GPU readings and stream mode, or why
    /// readings are off.
    pub status: String,
    /// The caller has `host_control`.
    pub host_control: bool,
    /// The "Radeon settings" row and page, if `radeon.read` applies.
    pub radeon: Option<RadeonPage>,
    /// The stream preset row (always [`Applies::NextStream`]).
    pub preset: Option<Setting>,
    /// Extension rows, in registry order.
    pub items: Vec<Setting>,
    /// The keys that close the menu, held together, as caps in the footer
    /// (`OpenWith::close_keys`). Empty leaves that hint out.
    pub close: Vec<&'static str>,
    /// The PC commands the device may run, by name, in the index order the
    /// device's own stream menu uses (`/serverinfo` `ServerCommand`). Empty
    /// without the PC commands permission.
    pub commands: Vec<String>,
}

/// Where a change goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Radeon {
        gpu: i32,
    },
    /// The device's `stream_preset` override.
    Preset,
    /// The registry item whose key is the change's id.
    Item,
}

/// What the host should do. Every action but [`Action::Close`] keeps the menu
/// busy until [`Menu::finish`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Back to game: `Shared::close`.
    Close,
    Disconnect,
    EndSession,
    CloseGame,
    Change {
        target: Target,
        change: Change,
    },
    RestoreRadeon {
        gpu: i32,
    },
    /// Runs PC command `index`, which was named `name` when it was confirmed.
    RunCommand {
        index: usize,
        name: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Main,
    Radeon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RowId {
    BackToGame,
    Radeon,
    Preset,
    Item(String),
    Command(usize),
    Disconnect,
    End,
    CloseGame,
    BackToMain,
    RadeonSetting(String),
    Restore,
}

struct Row<'a> {
    id: RowId,
    label: &'a str,
    setting: Option<&'a Setting>,
    locked: Option<&'a str>,
}

/// The open menu: its strings and [`State`]. The menu worker owns it.
pub struct Menu {
    strings: Strings,
    state: State,
    /// How often the menu opened, so the first open can show its hint.
    opens: u32,
}

/// Page, focus, the pending confirm, the running action and the last failure.
#[derive(Debug, Default)]
struct State {
    page: Page,
    focus: Option<RowId>,
    confirm: Option<(RowId, Instant)>,
    /// A confirm window just expired: the message says to press again.
    confirm_expired: bool,
    /// The first open's hint footer, until the next navigation.
    first_hint: bool,
    /// The row under the mouse.
    hover: Option<RowId>,
    busy: Option<RowId>,
    error: Option<String>,
}

impl Menu {
    pub fn new(strings: Strings) -> Self {
        Self {
            strings,
            state: State::default(),
            opens: 0,
        }
    }
    pub fn strings(&self) -> &Strings {
        &self.strings
    }
    /// Replace the strings (a locale change mid-stream), keeping the page.
    pub fn set_strings(&mut self, strings: Strings) {
        self.strings = strings;
    }
    /// Back to the main page with nothing pending, as on open and close.
    pub fn reset(&mut self) {
        self.state = State::default();
    }
    /// [`Menu::reset`] for an open: the first open shows the chord hint.
    pub fn reset_open(&mut self) {
        let first_hint = self.opens == 0;
        self.opens = self.opens.saturating_add(1);
        self.state = State {
            first_hint,
            ..State::default()
        };
    }
    /// A cheap digest of what a page would draw, so the worker can skip
    /// rendering a page that did not change.
    pub fn digest(&self, snap: &Snapshot, layout: &Layout) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        layout.target.hash(&mut hasher);
        layout.unit.to_bits().hash(&mut hasher);
        layout.scale.hash(&mut hasher);
        self.view(snap).hash(&mut hasher);
        hasher.finish()
    }
    /// An action is running.
    pub fn busy(&self) -> bool {
        self.state.busy.is_some()
    }
    /// Applies one navigation. `layout` maps taps and clicks to rows.
    pub fn nav(
        &mut self,
        nav: Nav,
        now: Instant,
        snap: &Snapshot,
        layout: &Layout,
    ) -> Option<Action> {
        self.tick(now);
        if matches!(nav, Nav::Opened) {
            let first_hint = self.opens == 0;
            self.opens = self.opens.saturating_add(1);
            self.state = State {
                first_hint,
                ..State::default()
            };
            return None;
        }
        if matches!(nav, Nav::Closed) {
            self.state = State::default();
            return None;
        }
        // While an action runs, navigation pressed after it started is
        // stale by the time it could run: drop it, Back included (a
        // running CloseGame cannot be cancelled). The chord close still
        // works: the filter closes the shared state directly.
        if self.state.busy.is_some() && !matches!(nav, Nav::Hover { .. }) {
            return None;
        }
        let state = &mut self.state;
        if !matches!(nav, Nav::Hover { .. }) {
            state.first_hint = false;
            state.hover = None;
        }
        if state.page == Page::Radeon && snap.radeon.is_none() {
            state.page = Page::Main;
            state.focus = Some(RowId::Radeon);
        }
        let rows = rows(&self.strings, state.page, snap);
        let focus = state.focus_index(&rows);
        let mut index = focus;
        let action = match nav {
            Nav::Opened | Nav::Closed => unreachable!("handled above"),
            Nav::Hover { x, y } => {
                // Only the row counts: moving inside one draws nothing.
                let view = view::view(&self.strings, state, snap, &rows);
                state.hover = match Panel::new(view, layout).hit([x, y]) {
                    Hit::Row(row) => Some(rows[row].id.clone()),
                    Hit::Panel | Hit::Outside => None,
                };
                None
            }
            Nav::Up => {
                index = (focus + rows.len() - 1) % rows.len();
                None
            }
            Nav::Down => {
                index = (focus + 1) % rows.len();
                None
            }
            Nav::PageUp => {
                index = focus.saturating_sub(Panel::rows_per_page(layout));
                None
            }
            Nav::PageDown => {
                index = (focus + Panel::rows_per_page(layout)).min(rows.len() - 1);
                None
            }
            Nav::Home => {
                index = 0;
                None
            }
            Nav::End => {
                index = rows.len() - 1;
                None
            }
            Nav::Left => state.step(&rows[focus], -1, snap),
            Nav::Right => state.step(&rows[focus], 1, snap),
            Nav::Accept => state.accept(&rows[focus], now, snap),
            Nav::Back => match state.page {
                Page::Main => Some(Action::Close),
                Page::Radeon => {
                    *state = State {
                        focus: Some(RowId::Radeon),
                        ..State::default()
                    };
                    return None;
                }
            },
            Nav::Point { x, y } => {
                let view = view::view(&self.strings, state, snap, &rows);
                match Panel::new(view, layout).hit([x, y]) {
                    Hit::Outside => Some(Action::Close),
                    Hit::Panel => None,
                    Hit::Row(row) => {
                        index = row;
                        if row != focus {
                            // A first tap on a row only focuses it; a
                            // tap on the focused row activates it.
                            state.confirm = None;
                            state.confirm_expired = false;
                            state.focus = Some(rows[row].id.clone());
                            None
                        } else {
                            state.accept(&rows[row], now, snap)
                        }
                    }
                }
            }
        };
        if index != focus && !matches!(nav, Nav::Point { .. }) {
            state.focus = Some(rows[index].id.clone());
            state.confirm = None;
            state.confirm_expired = false;
        }
        if let Some(action) = &action
            && *action != Action::Close
        {
            state.busy = Some(rows[index].id.clone());
            state.error = None;
            state.confirm = None;
        }
        action
    }
    /// The running action finished; a failure shows until the next action.
    pub fn finish(&mut self, result: Result<(), String>) {
        self.state.busy = None;
        self.state.error = result.err();
    }
    /// Expires a confirm that waited [`CONFIRM`], saying so on the page.
    /// `true` if the page changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        if let Some((_, armed)) = &self.state.confirm
            && now >= *armed + CONFIRM
        {
            self.state.confirm = None;
            self.state.confirm_expired = true;
            return true;
        }
        false
    }
    /// When [`Menu::tick`] has something to do.
    pub fn next_due(&self) -> Option<Instant> {
        self.state
            .confirm
            .as_ref()
            .map(|(_, armed)| *armed + CONFIRM)
    }
    /// What the page shows, before it is measured and laid out.
    pub(crate) fn view(&self, snap: &Snapshot) -> View {
        if self.state.page == Page::Radeon && snap.radeon.is_none() {
            let main = State {
                focus: Some(RowId::Radeon),
                ..State::default()
            };
            let rows = rows(&self.strings, Page::Main, snap);
            return view::view(&self.strings, &main, snap, &rows);
        }
        let rows = rows(&self.strings, self.state.page, snap);
        view::view(&self.strings, &self.state, snap, &rows)
    }
}

impl State {
    fn focus_index(&self, rows: &[Row]) -> usize {
        self.focus
            .as_ref()
            .and_then(|id| rows.iter().position(|row| row.id == *id))
            .unwrap_or(0)
    }
    /// Left (-1) or Right (+1) on a value row; the ends stop.
    fn step(&mut self, row: &Row, by: i64, snap: &Snapshot) -> Option<Action> {
        if self.busy.is_some() || row.locked.is_some() {
            return None;
        }
        let setting = row.setting?;
        let value = match &setting.control {
            Control::Toggle(on) => (*on != (by > 0)).then_some(Value::Bool(by > 0))?,
            Control::Choice { index, options } => {
                let next = index.checked_add_signed(by as isize)?;
                Value::Choice(options.get(next)?.value.clone())
            }
            Control::Integer { value, range, .. } => {
                let next = value
                    .saturating_add(by * range.step.max(1))
                    .max(range.min)
                    .min(range.max);
                (next != *value).then_some(Value::Integer(next))?
            }
            Control::Action(_) | Control::Text(_) => return None,
        };
        change(row, setting, value, snap)
    }
    fn accept(&mut self, row: &Row, now: Instant, snap: &Snapshot) -> Option<Action> {
        if self.busy.is_some() || row.locked.is_some() {
            return None;
        }
        if let Some(setting) = row.setting {
            // Accept (and a tap) moves a value forward, wrapping, so touch
            // can change every row.
            let value = match &setting.control {
                Control::Toggle(on) => Value::Bool(!on),
                Control::Choice { index, options } => Value::Choice(
                    options
                        .get((index + 1) % options.len().max(1))?
                        .value
                        .clone(),
                ),
                // Accept saturates at the top, like Right: it never wraps
                // to the bottom and surprises with the minimum.
                Control::Integer { value, range, .. } if *value >= range.max => return None,
                Control::Integer { value, range, .. } => {
                    Value::Integer(value.saturating_add(range.step.max(1)).min(range.max))
                }
                Control::Action(_) => Value::Bool(true),
                Control::Text(_) => return None,
            };
            return change(row, setting, value, snap);
        }
        match row.id {
            RowId::BackToGame => Some(Action::Close),
            RowId::Radeon => {
                *self = State {
                    page: Page::Radeon,
                    ..State::default()
                };
                None
            }
            RowId::BackToMain => {
                *self = State {
                    focus: Some(RowId::Radeon),
                    ..State::default()
                };
                None
            }
            RowId::Disconnect
            | RowId::End
            | RowId::CloseGame
            | RowId::Command(_)
            | RowId::Restore => {
                if let Some((id, armed)) = &self.confirm
                    && *id == row.id
                    && now < *armed + CONFIRM
                {
                    return Some(match row.id {
                        RowId::Disconnect => Action::Disconnect,
                        RowId::End => Action::EndSession,
                        RowId::Restore => Action::RestoreRadeon {
                            gpu: snap.radeon.as_ref()?.gpu,
                        },
                        RowId::Command(index) => Action::RunCommand {
                            index,
                            name: row.label.to_owned(),
                        },
                        _ => Action::CloseGame,
                    });
                }
                self.confirm = Some((row.id.clone(), now));
                self.confirm_expired = false;
                None
            }
            RowId::Preset | RowId::Item(_) | RowId::RadeonSetting(_) => None,
        }
    }
}

fn change(row: &Row, setting: &Setting, value: Value, snap: &Snapshot) -> Option<Action> {
    let target = match row.id {
        RowId::Preset => Target::Preset,
        RowId::Item(_) => Target::Item,
        RowId::RadeonSetting(_) => Target::Radeon {
            gpu: snap.radeon.as_ref()?.gpu,
        },
        _ => return None,
    };
    Some(Action::Change {
        target,
        change: Change {
            id: setting.id.clone(),
            value,
        },
    })
}

fn rows<'a>(s: &'a Strings, page: Page, snap: &'a Snapshot) -> Vec<Row<'a>> {
    let plain = |id, label| Row {
        id,
        label,
        setting: None,
        locked: None,
    };
    let setting = |id, setting: &'a Setting| Row {
        id,
        label: &setting.label,
        setting: Some(setting),
        locked: match &setting.availability {
            Availability::Locked(reason) => Some(reason),
            _ if setting.needs_host_control && !snap.host_control => Some(&s.needs_host_control),
            _ => None,
        },
    };
    let shown = |row: &&Setting| row.availability != Availability::Hidden;
    let host_control = (!snap.host_control).then_some(s.needs_host_control.as_str());
    let mut rows = Vec::new();
    match (page, &snap.radeon) {
        (Page::Radeon, Some(page)) => {
            rows.push(plain(RowId::BackToMain, &s.back));
            for row in page.settings.iter().filter(shown) {
                rows.push(setting(RowId::RadeonSetting(row.id.clone()), row));
            }
            rows.push(Row {
                locked: host_control,
                ..plain(RowId::Restore, &s.restore_radeon)
            });
        }
        _ => {
            rows.push(plain(RowId::BackToGame, &s.back_to_game));
            if snap.radeon.is_some() {
                rows.push(plain(RowId::Radeon, &s.radeon));
            }
            if let Some(preset) = snap.preset.as_ref().filter(shown) {
                rows.push(setting(RowId::Preset, preset));
            }
            for item in snap.items.iter().filter(shown) {
                rows.push(setting(RowId::Item(item.id.clone()), item));
            }
            for (index, name) in snap.commands.iter().enumerate() {
                rows.push(plain(RowId::Command(index), name));
            }
            rows.push(plain(RowId::Disconnect, &s.disconnect));
            rows.push(plain(RowId::End, &s.end_session));
            rows.push(Row {
                locked: host_control,
                ..plain(RowId::CloseGame, &s.close_game)
            });
        }
    }
    rows
}

#[cfg(test)]
pub(crate) mod tests;
