//! What a page shows, in words: the title, every row with its value and
//! control, the message and the hint. `super::super::panel` measures and
//! places it.
use super::{Applies, Control, Page, Row, RowId, Snapshot, State, Strings};

/// A page's content, before layout.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct View {
    pub title: String,
    /// The stream's facts, joined with " · ", or what the page is about.
    pub info: String,
    /// Every row, also those that will be scrolled out.
    pub rows: Vec<Line>,
    pub focus: usize,
    /// The row under the mouse, unless it has the focus.
    pub hover: Option<usize>,
    pub message: Option<(Tint, String)>,
    /// The footer's key hints, in the order they are drawn.
    pub hints: Vec<Hint>,
}

/// Keys and what they do.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Hint {
    pub keys: Vec<String>,
    /// The keys are held at once, not one or the other. It is the hint that
    /// closes the menu, and the first to go when the footer is too narrow.
    pub together: bool,
    pub action: String,
}

/// `"Enter/A: select  Esc/B: back"` as hints; the languages put one or two
/// spaces between the parts. Text of another shape is shown as it is.
fn hints(raw: &str) -> Vec<Hint> {
    let mut out: Vec<Hint> = Vec::new();
    for word in raw.split_whitespace() {
        if let Some(keys) = word.strip_suffix(':').filter(|keys| !keys.is_empty()) {
            out.push(Hint {
                keys: keys.split('/').map(str::to_owned).collect(),
                together: false,
                action: String::new(),
            });
        } else if let Some(hint) = out.last_mut() {
            if !hint.action.is_empty() {
                hint.action.push(' ');
            }
            hint.action.push_str(word);
        } else {
            return vec![Hint {
                keys: Vec::new(),
                together: false,
                action: raw.to_owned(),
            }];
        }
    }
    out
}

/// One row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Line {
    pub label: String,
    /// The muted line under the label.
    pub note: Option<String>,
    pub value: String,
    pub widget: Widget,
    /// Why the row cannot change, shown while it has focus.
    pub locked: Option<String>,
    /// Ends the stream or the game.
    pub danger: bool,
    /// Rows of one group stand together; a new number starts a new one.
    pub group: u8,
}

/// What a message is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tint {
    /// A press to repeat.
    Confirm,
    Error,
    /// What does not fit into the focused row.
    Info,
}

/// What a row draws beside or in place of [`Line::value`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Widget {
    /// The value's text (also "Working..." and a PC command's "Run").
    #[default]
    Text,
    Switch(bool),
    /// A slider before the value's text.
    Slider {
        value: i64,
        min: i64,
        max: i64,
    },
    /// The value between chevrons, dim on a side it cannot step to.
    Choice {
        back: bool,
        forward: bool,
    },
    /// A page link: a chevron.
    Link,
}

impl Widget {
    fn of(control: &Control) -> Self {
        match control {
            Control::Toggle(on) => Self::Switch(*on),
            Control::Integer { value, range, .. } => Self::Slider {
                value: *value,
                min: range.min,
                max: range.max,
            },
            Control::Choice { index, options } => Self::Choice {
                back: *index > 0,
                forward: index + 1 < options.len(),
            },
            Control::Action(_) | Control::Text(_) => Self::Text,
        }
    }
}

fn shown(s: &Strings, control: &Control) -> String {
    match control {
        Control::Toggle(true) => s.on.clone(),
        Control::Toggle(false) => s.off.clone(),
        Control::Choice { index, options } => options
            .get(*index)
            .map_or_else(String::new, |o| o.label.clone()),
        Control::Integer { value, unit, .. } => match unit {
            Some(unit) => format!("{value} {unit}"),
            None => value.to_string(),
        },
        Control::Action(text) | Control::Text(text) => text.clone(),
    }
}

/// The group a row stands in: back, settings, PC commands, leaving, ending.
fn group(id: &RowId) -> u8 {
    match id {
        RowId::BackToGame | RowId::BackToMain => 0,
        RowId::Radeon | RowId::Preset | RowId::Item(_) | RowId::RadeonSetting(_) => 1,
        RowId::Command(_) => 2,
        RowId::Disconnect | RowId::Restore => 3,
        RowId::End | RowId::CloseGame => 4,
    }
}

fn line(s: &Strings, state: &State, row: &Row) -> Line {
    let (value, widget) = match row.setting {
        _ if state.busy.as_ref() == Some(&row.id) => (s.working.clone(), Widget::Text),
        Some(setting) => {
            let widget = match Widget::of(&setting.control) {
                // Nothing to step through while it is locked.
                Widget::Choice { .. } if row.locked.is_some() => Widget::Text,
                widget => widget,
            };
            (shown(s, &setting.control), widget)
        }
        None if row.id == RowId::Radeon => (String::new(), Widget::Link),
        None if matches!(row.id, RowId::Command(_)) => (s.run.clone(), Widget::Text),
        None => (String::new(), Widget::Text),
    };
    Line {
        label: row.label.to_owned(),
        note: row.setting.and_then(|setting| match setting.applies {
            Applies::Live => None,
            Applies::NextStream => Some(s.next_stream.clone()),
            Applies::NextGameStart => Some(s.next_game_start.clone()),
        }),
        value,
        widget,
        locked: row.locked.map(str::to_owned),
        danger: matches!(row.id, RowId::End | RowId::CloseGame),
        group: group(&row.id),
    }
}

pub(super) fn view(s: &Strings, state: &State, snap: &Snapshot, rows: &[Row]) -> View {
    let focus = state.focus_index(rows);
    let (title, info) = match (state.page, &snap.radeon) {
        (Page::Radeon, Some(page)) => (
            &s.radeon,
            match &page.profile {
                Some(profile) => format!("{}{profile}", s.profile),
                None => page.name.clone(),
            },
        ),
        _ => (&s.title, snap.status.clone()),
    };
    let armed = |(id, _): &(RowId, _)| *id == rows[focus].id;
    let message = if let Some(error) = &state.error {
        Some((Tint::Error, format!("{}{error}", s.failed)))
    } else if state.confirm.as_ref().is_some_and(armed) {
        Some((Tint::Confirm, s.confirm.clone()))
    } else if state.confirm_expired {
        Some((Tint::Confirm, s.confirm_expired.clone()))
    } else {
        None
    };
    let mut hints = hints(&s.hint);
    if !snap.close.is_empty() {
        let close = Hint {
            keys: snap.close.iter().map(|key| (*key).to_owned()).collect(),
            together: true,
            action: s.close.clone(),
        };
        // The first open says first how to leave.
        let at = if state.first_hint { 0 } else { hints.len() };
        hints.insert(at, close);
    }
    let hover = state
        .hover
        .as_ref()
        .and_then(|id| rows.iter().position(|row| row.id == *id))
        .filter(|row| *row != focus);
    View {
        title: title.clone(),
        info,
        rows: rows.iter().map(|row| line(s, state, row)).collect(),
        focus,
        hover,
        message,
        hints,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn couch_menu_view_reads_the_hints_of_every_language() {
        let hint = |keys: &[&str], action: &str| Hint {
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            together: false,
            action: action.to_owned(),
        };
        for raw in ["Enter/A: go on  Esc/B: back", "Enter/A: go on Esc/B: back"] {
            assert_eq!(
                hints(raw),
                [hint(&["Enter", "A"], "go on"), hint(&["Esc", "B"], "back")]
            );
        }
        assert_eq!(hints("press a key"), [hint(&[], "press a key")]);
        assert!(hints("").is_empty());
    }
}
