//! Stable control tile identities used by existing Artemis/Moonlight clients.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Control {
    Resume,
    DisconnectMonitor,
    DisconnectInput,
    Terminate,
    Monitor,
    Input,
    RunningGame,
}
pub fn identify(id: u32, uuid: &str) -> Option<Control> {
    for (offset, control) in [
        (1, Control::Resume),
        (2, Control::DisconnectMonitor),
        (3, Control::DisconnectInput),
        (4, Control::Terminate),
        (5, Control::Monitor),
        (6, Control::Input),
        (7, Control::RunningGame),
    ] {
        if id == 2147483500 + offset
            || id == 2147483600 + offset
            || (matches!(offset, 1 | 4 | 5 | 6) && id == 2147483510 + offset)
            || uuid == format!("9a1c5a25-58fe-40e0-b9aa-7d3f0000000{offset}")
        {
            return Some(control);
        }
    }
    None
}

pub fn running_game_id(app: u32) -> u32 {
    let source = app & 0x7fff_ffff;
    let mut candidate = source ^ 0x4000_0000;
    while candidate == 0 || candidate == source || identify(candidate, "").is_some() {
        candidate = if candidate == 0x7fff_ffff {
            1
        } else {
            candidate + 1
        };
    }
    candidate
}

#[derive(Clone, Default)]
pub struct Entry {
    pub id: u32,
    pub uuid: String,
    pub title: String,
    pub index: usize,
    pub art_version: String,
    /// The app starts nothing: a stream of it shows the PC's desktop, and there is no game to quit.
    pub desktop: bool,
}
#[derive(Clone)]
pub struct Game {
    pub app: Entry,
    pub owner: String,
    pub generation: String,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    None,
    Monitor,
    Input,
}
pub struct Projection {
    pub current_game: u32,
    pub entries: Vec<Entry>,
}
fn synthetic(control: Control, secondary: bool) -> Entry {
    let offset = match control {
        Control::Resume => 1,
        Control::DisconnectMonitor => 2,
        Control::DisconnectInput => 3,
        Control::Terminate => 4,
        Control::Monitor => 5,
        Control::Input => 6,
        Control::RunningGame => 7,
    };
    let title = match control {
        Control::Resume => "Resume",
        Control::DisconnectMonitor => "Disconnect Monitor",
        Control::DisconnectInput => "Disconnect Input",
        Control::Terminate => "Terminate",
        Control::Monitor => "Remote Monitor",
        Control::Input => "Remote Input",
        Control::RunningGame => "",
    };
    let rank = if secondary {
        match control {
            Control::Monitor => "    ",
            Control::Input => "   ",
            Control::Resume => "  ",
            Control::Terminate => " ",
            _ => "",
        }
    } else {
        ""
    };
    Entry {
        id: 2147483500 + offset + if secondary { 10 } else { 0 },
        uuid: format!("9a1c5a25-58fe-40e0-b9aa-7d3f0000000{offset}"),
        title: format!("{rank}{title}"),
        art_version: "remote-session-v6".into(),
        ..Default::default()
    }
}

/// Ordinary app lists reserve these names. An invited guest joins the running game by its own name.
pub fn reserved_title(title: &str) -> bool {
    let title = title.trim();
    [
        "Remote Input",
        "Remote Monitor",
        "Virtual Display",
        "Terminate",
    ]
    .iter()
    .any(|name| title.eq_ignore_ascii_case(name))
}

pub fn project(
    client: &str,
    owner: Owner,
    game: Option<&Game>,
    input_enabled: bool,
    monitor_enabled: bool,
    configured: Vec<Entry>,
) -> Projection {
    let mut entries = configured
        .into_iter()
        .filter(|entry| {
            !matches!(
                identify(entry.id, &entry.uuid),
                Some(Control::Monitor | Control::Input)
            ) && !reserved_title(&entry.title)
        })
        .collect::<Vec<_>>();
    if owner == Owner::Monitor {
        return Projection {
            current_game: 0,
            entries: vec![
                synthetic(Control::Resume, false),
                synthetic(Control::DisconnectMonitor, false),
            ],
        };
    }
    let owns_game = game.is_some_and(|game| game.owner == client);
    let secondary = game.is_some() && !owns_game;
    if let Some(game) = game.filter(|_| secondary) {
        let mut active = game.app.clone();
        active.id = running_game_id(game.app.id);
        active.uuid = "9a1c5a25-58fe-40e0-b9aa-7d3f00000007".into();
        active.title = format!("     {}", game.app.title);
        let mut prefix = vec![
            active,
            synthetic(Control::Resume, true),
            synthetic(Control::Terminate, true),
        ];
        prefix.append(&mut entries);
        entries = prefix;
    }
    if input_enabled && owner != Owner::Input {
        entries.push(synthetic(Control::Input, secondary));
    }
    if monitor_enabled {
        entries.push(synthetic(Control::Monitor, secondary));
    }
    Projection {
        current_game: game.filter(|_| owns_game).map_or(0, |game| game.app.id),
        entries,
    }
}

/// The app list of a device that only ever joins the running `game`: that game, under the id every
/// device knows it by, and no control tiles. Empty while no game runs.
pub fn joinable(game: Option<&Game>, configured: Vec<Entry>) -> Vec<Entry> {
    let Some(game) = game else {
        return Vec::new();
    };
    let listed = configured.into_iter().find(|app| app.id == game.app.id);
    vec![Entry {
        index: 0,
        ..listed.unwrap_or_else(|| game.app.clone())
    }]
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confirmation {
    Terminate,
    Replace,
}
#[derive(Default)]
pub struct Confirmations {
    pending: std::collections::BTreeMap<(String, Confirmation), (String, u32, std::time::Instant)>,
}
impl Confirmations {
    pub fn confirm(
        &mut self,
        client: &str,
        action: Confirmation,
        generation: &str,
        app: u32,
        now: std::time::Instant,
    ) -> bool {
        self.pending.retain(|_, (_, _, until)| *until > now);
        let key = (client.into(), action);
        if let Some((saved_generation, saved_app, _)) = self.pending.remove(&key)
            && saved_generation == generation
            && saved_app == app
        {
            return true;
        }
        if self.pending.len() < 1024 {
            self.pending.insert(
                key,
                (
                    generation.into(),
                    app,
                    now + std::time::Duration::from_secs(60),
                ),
            );
        }
        false
    }
    /// Asks `client` to confirm `action` within 60 seconds, as a refused
    /// [`Self::confirm`] does, without redeeming an earlier prompt.
    pub fn ask(
        &mut self,
        client: &str,
        action: Confirmation,
        generation: &str,
        app: u32,
        now: std::time::Instant,
    ) {
        self.pending.remove(&(client.into(), action));
        let redeemed = self.confirm(client, action, generation, app, now);
        debug_assert!(!redeemed);
    }
    /// Redeems the prompt `client` was shown for `action` with the user's
    /// explicit answer: true only within the prompt's 60 seconds and for its
    /// `generation` and `app`, so a confirmation never closes a game that
    /// started after the prompt. Never asks; the caller asks again.
    pub fn answer(
        &mut self,
        client: &str,
        action: Confirmation,
        generation: &str,
        app: u32,
        now: std::time::Instant,
    ) -> bool {
        self.pending.remove(&(client.into(), action)).is_some_and(
            |(saved_generation, saved_app, until)| {
                until > now && saved_generation == generation && saved_app == app
            },
        )
    }
    pub fn clear(&mut self, client: &str, action: Confirmation) {
        self.pending.remove(&(client.into(), action));
    }
    pub fn active(&self, client: &str, action: Confirmation, generation: &str) -> bool {
        self.pending
            .get(&(client.into(), action))
            .is_some_and(|(saved, _, until)| {
                saved == generation && *until > std::time::Instant::now()
            })
    }
}

pub fn tiles() -> [(u32, &'static str); 6] {
    [
        (2147483501, "Resume"),
        (2147483502, "Disconnect Monitor"),
        (2147483503, "Disconnect Input"),
        (2147483504, "Terminate"),
        (2147483505, "Remote Monitor"),
        (2147483506, "Remote Input"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previous_catalogue_transitions_preserve_game_monitor_and_secondary_controls() {
        let entry = Entry {
            id: 73,
            title: "Game".into(),
            ..Default::default()
        };
        let game = Game {
            app: entry.clone(),
            owner: "owner".into(),
            generation: "1".into(),
        };
        let entries = vec![entry];
        let primary = project(
            "owner",
            Owner::None,
            Some(&game),
            true,
            true,
            entries.clone(),
        );
        assert_eq!(primary.current_game, 73);
        assert_eq!(
            primary.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [73, 2147483506, 2147483505]
        );
        let secondary = project(
            "other",
            Owner::None,
            Some(&game),
            true,
            true,
            entries.clone(),
        );
        assert_eq!(secondary.current_game, 0);
        assert_eq!(
            secondary.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [
                running_game_id(73),
                2147483511,
                2147483514,
                73,
                2147483516,
                2147483515
            ]
        );
        let monitor = project(
            "other",
            Owner::Monitor,
            Some(&game),
            true,
            true,
            entries.clone(),
        );
        assert_eq!(
            monitor.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [2147483501, 2147483502]
        );
        let input = project("other", Owner::Input, None, true, true, entries);
        assert_eq!(
            input.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [73, 2147483505]
        );
    }
    #[test]
    fn remote_monitor_turned_off_leaves_the_list_but_not_a_device_that_has_one() {
        let desktop = Entry {
            id: 72,
            title: "Desktop".into(),
            ..Default::default()
        };
        let game = Game {
            app: desktop.clone(),
            owner: "owner".into(),
            generation: "1".into(),
        };
        let ids = |client, owner, game, input| {
            project(client, owner, game, input, false, vec![desktop.clone()])
                .entries
                .iter()
                .map(|e| e.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("tv", Owner::None, None, false), [72]);
        // Remote Input keeps its own switch.
        assert_eq!(ids("tv", Owner::None, None, true), [72, 2147483506]);
        assert_eq!(
            ids("other", Owner::None, Some(&game), false),
            [running_game_id(72), 2147483511, 2147483514, 72]
        );
        // The monitor a device still has stays its to resume and disconnect.
        assert_eq!(
            ids("tv", Owner::Monitor, None, false),
            [2147483501, 2147483502]
        );
    }
    #[test]
    fn a_device_that_only_joins_sees_the_running_game_under_its_usual_id() {
        let app = |id: u32, title: &str, index: usize| Entry {
            id,
            title: title.into(),
            index,
            ..Default::default()
        };
        let apps = vec![app(72, "Desktop", 0), app(73, "Game", 1)];
        assert!(joinable(None, apps.clone()).is_empty());
        let running = |id: u32| Game {
            app: app(id, "Running", 0),
            owner: "owner".into(),
            generation: "1".into(),
        };
        let listed = joinable(Some(&running(73)), apps.clone());
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (listed[0].id, listed[0].title.as_str(), listed[0].index),
            (73, "Game", 0)
        );
        // Its app was removed from the list while it runs: it can still be joined.
        let removed = joinable(Some(&running(99)), apps);
        assert_eq!((removed[0].id, removed[0].title.as_str()), (99, "Running"));
    }
    #[test]
    fn confirmations_are_scoped_to_client_action_generation_target_and_expiry() {
        use std::time::{Duration, Instant};
        let mut book = Confirmations::default();
        let now = Instant::now();
        assert!(!book.confirm("secondary", Confirmation::Replace, "game-1", 2, now));
        assert!(!book.confirm("other", Confirmation::Replace, "game-1", 2, now));
        assert!(!book.confirm("secondary", Confirmation::Terminate, "game-1", 2, now));
        assert!(book.confirm(
            "secondary",
            Confirmation::Replace,
            "game-1",
            2,
            now + Duration::from_secs(59)
        ));
        assert!(!book.confirm("secondary", Confirmation::Replace, "game-2", 2, now));
        assert!(!book.confirm("secondary", Confirmation::Replace, "game-3", 2, now));
        assert!(!book.confirm("secondary", Confirmation::Replace, "game-3", 3, now));
        assert!(!book.confirm(
            "secondary",
            Confirmation::Replace,
            "game-3",
            3,
            now + Duration::from_secs(60)
        ));
        book.clear("secondary", Confirmation::Replace);
        assert!(!book.confirm(
            "secondary",
            Confirmation::Replace,
            "game-3",
            3,
            now + Duration::from_secs(61)
        ));
    }
    #[test]
    fn asking_again_never_redeems_the_earlier_prompt() {
        use std::time::Instant;
        let now = Instant::now();
        let mut book = Confirmations::default();
        book.ask("client", Confirmation::Replace, "game-1", 3, now);
        assert!(book.active("client", Confirmation::Replace, "game-1"));
        book.ask("client", Confirmation::Replace, "game-1", 3, now);
        assert!(book.active("client", Confirmation::Replace, "game-1"));
        // A legacy repeat still confirms the prompt that stands.
        assert!(book.confirm("client", Confirmation::Replace, "game-1", 3, now));
        assert!(!book.active("client", Confirmation::Replace, "game-1"));
    }
    #[test]
    fn an_answer_redeems_only_the_prompt_it_answers() {
        use std::time::Instant;
        let now = Instant::now();
        let mut book = Confirmations::default();
        // No prompt shown: nothing to answer.
        assert!(!book.answer("client", Confirmation::Replace, "game-1", 3, now));
        // The game the prompt named ended and another one started.
        book.ask("client", Confirmation::Replace, "game-1", 3, now);
        assert!(!book.answer("client", Confirmation::Replace, "game-2", 3, now));
        // Another app than the one the prompt was for, or another client.
        book.ask("client", Confirmation::Replace, "game-1", 3, now);
        assert!(!book.answer("client", Confirmation::Replace, "game-1", 4, now));
        book.ask("client", Confirmation::Replace, "game-1", 3, now);
        assert!(!book.answer("other", Confirmation::Replace, "game-1", 3, now));
        assert!(book.answer("client", Confirmation::Replace, "game-1", 3, now));
        // Once only.
        assert!(!book.answer("client", Confirmation::Replace, "game-1", 3, now));
        // Within the prompt's 60 seconds only, whether or not another
        // client's confirmation pruned it meanwhile.
        let later = now + std::time::Duration::from_secs(59);
        book.ask("client", Confirmation::Replace, "game-1", 3, now);
        assert!(book.answer("client", Confirmation::Replace, "game-1", 3, later));
        book.ask("client", Confirmation::Replace, "game-1", 3, now);
        let late = now + std::time::Duration::from_secs(60);
        assert!(!book.answer("client", Confirmation::Replace, "game-1", 3, late));
    }
    #[test]
    fn active_game_projection_has_a_distinct_stable_resumable_identity() {
        for app in [1, 73, 2147483501, 0x4000_0000, 0x7fff_ffff] {
            let projected = running_game_id(app);
            assert_ne!(projected, app);
            assert_ne!(projected, 0);
            assert!(identify(projected, "").is_none());
        }
        assert_eq!(identify(2147483507, ""), Some(Control::RunningGame));
    }
}
