use super::*;

pub(crate) const SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    width: 2560,
    height: 1440,
};

/// A desktop that is only data: tests change it between passes.
#[derive(Default)]
pub(crate) struct Fake {
    pub processes: Vec<Process>,
    pub paths: BTreeMap<u32, String>,
    pub windows: Vec<Window>,
    pub placed: Vec<(u64, Rect)>,
    /// The windows whose frames were taken away, in order.
    pub unframed: Vec<u64>,
    /// The windows made layered, in order.
    pub layered: Vec<u64>,
    /// Windows that don't take a change, as those of a game that hangs.
    pub hung: BTreeSet<u64>,
    /// Frames come back as soon as they are taken away, as a game that
    /// sets its own window style does.
    pub keep_frames: bool,
    pub unthrottled: BTreeSet<u32>,
    pub labels: Vec<(u32, String, u64)>,
    pub buttons: Vec<(u32, String, u64)>,
    pub clicks: Vec<u64>,
    pub covered: bool,
    /// Message boxes and the process showing each; [`CSRSS`]'s are those
    /// Windows shows for any program.
    pub boxes: Vec<(u32, MessageBox)>,
    /// Listing message boxes fails.
    pub unlisted: bool,
    /// Forms that disable their owner, and the process showing each.
    pub forms: Vec<(u32, MessageBox)>,
    pub closed: Vec<u64>,
    /// Whether Windows forces Mandatory ASLR on each process; one not
    /// listed can't be read.
    pub aslr: BTreeMap<u32, bool>,
    /// Placing a window moves it there, as a cooperative game does.
    pub obey: bool,
    /// The windows brought to the front, in order.
    pub fronted: Vec<u64>,
    pub foreground: Option<(u64, u32)>,
    pub focus_attempts: usize,
    pub refuse_focus: bool,
    /// Someone uses the PC: no window is brought to the front.
    pub pc_busy: bool,
}
impl Desktop for Fake {
    fn processes(&mut self) -> Result<Vec<Process>> {
        Ok(self.processes.clone())
    }
    fn image_path(&mut self, pid: u32) -> Option<String> {
        self.paths.get(&pid).cloned()
    }
    fn windows(&mut self) -> Result<Vec<Window>> {
        Ok(self.windows.clone())
    }
    fn monitors(&mut self) -> Result<Vec<Rect>> {
        Ok(vec![SCREEN])
    }
    fn virtual_screen(&mut self) -> Rect {
        SCREEN
    }
    fn place(&mut self, window: u64, to: Rect) -> Result<()> {
        self.placed.push((window, to));
        if self.obey
            && let Some(w) = self.windows.iter_mut().find(|w| w.id == window)
        {
            w.rect = to;
            w.visible |= w.minimized;
            w.minimized = false;
        }
        Ok(())
    }
    fn unframe(&mut self, window: u64) -> Result<()> {
        self.unframed.push(window);
        if !self.keep_frames
            && let Some(w) = self.windows.iter_mut().find(|w| w.id == window)
        {
            w.framed = false;
        }
        Ok(())
    }
    fn layer(&mut self, window: u64) -> Result<()> {
        anyhow::ensure!(!self.hung.contains(&window), "not responding");
        self.layered.push(window);
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == window) {
            w.layered = true;
        }
        Ok(())
    }
    fn unthrottle(&mut self, processes: &BTreeSet<u32>) {
        self.unthrottled = processes.clone();
    }
    fn label(&mut self, processes: &BTreeSet<u32>, text: &str) -> Result<Option<u64>> {
        let mut found = self
            .labels
            .iter()
            .filter(|(pid, t, _)| processes.contains(pid) && t == text);
        let first = found.next().map(|(_, _, id)| *id);
        anyhow::ensure!(found.next().is_none(), "two labels");
        Ok(first)
    }
    fn button(&mut self, processes: &BTreeSet<u32>, name: &str) -> Result<Option<u64>> {
        Ok(self
            .buttons
            .iter()
            .find(|(pid, n, _)| processes.contains(pid) && n == name)
            .map(|(_, _, id)| *id))
    }
    fn click(&mut self, label: u64) -> Result<()> {
        anyhow::ensure!(!self.covered, "covered");
        self.clicks.push(label);
        Ok(())
    }
    fn foreground(&mut self) -> Option<(u64, u32)> {
        self.foreground
    }
    fn return_focus(&mut self, game: (u64, u32), previous: Option<(u64, u32)>) {
        assert_eq!(self.foreground, Some(game));
        self.focus_attempts += 1;
        if !self.refuse_focus {
            self.foreground = previous;
        }
    }
    fn to_front(&mut self, window: u64) -> bool {
        self.fronted.push(window);
        true
    }
    fn pc_idle(&mut self) -> bool {
        !self.pc_busy
    }
    fn message_boxes(&mut self, processes: &BTreeSet<u32>) -> Result<Vec<MessageBox>> {
        anyhow::ensure!(!self.unlisted, "access denied");
        Ok(self
            .boxes
            .iter()
            .filter(|(pid, _)| processes.contains(pid) || *pid == CSRSS)
            .map(|(_, shown)| shown.clone())
            .collect())
    }
    fn close_forms(&mut self, processes: &BTreeSet<u32>) -> Result<Vec<MessageBox>> {
        let (closed, kept) = std::mem::take(&mut self.forms)
            .into_iter()
            .partition::<Vec<_>, _>(|(pid, _)| processes.contains(pid));
        self.forms = kept;
        let closed: Vec<MessageBox> = closed.into_iter().map(|(_, form)| form).collect();
        self.closed.extend(closed.iter().map(|form| form.window));
        Ok(closed)
    }
    fn owner(&mut self, window: u64) -> Result<u32> {
        let (pid, _) = self
            .boxes
            .iter()
            .find(|(_, shown)| shown.window == window)
            .ok_or_else(|| anyhow::anyhow!("no such window"))?;
        Ok(*pid)
    }
    fn forced_aslr(&mut self, pid: u32) -> Result<bool> {
        let forced = self.aslr.get(&pid).copied();
        forced.ok_or_else(|| anyhow::anyhow!("access denied"))
    }
}

/// The process that shows the boxes Windows raises for a program.
pub(crate) const CSRSS: u32 = 600;

#[test]
fn a_message_box_is_quoted_on_one_short_line() {
    let shown = |caption: &str, text: &str| MessageBox {
        window: 1,
        caption: caption.into(),
        text: text.into(),
    };
    assert_eq!(
        shown(
            "OneDrive must be disabled",
            "Your Documents folder\r\n  is in OneDrive."
        )
        .summary(),
        "OneDrive must be disabled: Your Documents folder is in OneDrive."
    );
    assert_eq!(shown("", "Text only").summary(), "Text only");
    assert_eq!(shown("Caption only", " ").summary(), "Caption only");
    let long = shown("Error", &"é".repeat(400)).summary();
    assert_eq!(long.chars().count(), 303);
    assert!(long.ends_with("é..."), "{long}");
}

pub(crate) fn fake(processes: Vec<Process>, windows: Vec<Window>) -> Fake {
    Fake {
        processes,
        windows,
        ..Default::default()
    }
}
pub(crate) fn process(pid: u32, parent: u32, started: u64, name: &str) -> Process {
    Process {
        pid,
        parent,
        started,
        name: name.into(),
    }
}
pub(crate) fn window(id: u64, pid: u32, rect: Rect) -> Window {
    Window {
        id,
        pid,
        rect,
        visible: true,
        minimized: false,
        owned: false,
        tool: false,
        framed: false,
        layered: false,
    }
}
pub(crate) const ON_SCREEN: Rect = Rect {
    x: 100,
    y: 100,
    width: 1280,
    height: 720,
};
/// One game with one window on the PC's monitor.
fn one_game() -> Fake {
    fake(
        vec![process(20, 10, 110, "Game.exe")],
        vec![window(2, 20, ON_SCREEN)],
    )
}
fn root(pid: u32, started: u64) -> Option<Identity> {
    Some(Identity { pid, started })
}
const SIZES: [(u32, u32); 2] = [(1920, 1080), (1280, 720)];

fn keeper(players: usize) -> Keeper {
    Keeper::new(players, &["Game.exe".into()], r"C:\Nucleus\content", 100)
}

#[test]
fn instance_folders_name_their_player() {
    assert_eq!(
        instance_number(r"C:\Nucleus\content\BL2\Instance1\Binaries\Game.exe"),
        Some(1)
    );
    assert_eq!(
        instance_number(r"c:/n/content/x/instance12/game.exe"),
        Some(12)
    );
    assert_eq!(instance_number(r"D:\Games\BL2\Game.exe"), None);
    assert_eq!(instance_number(r"D:\Instances\Game.exe"), None);
    assert_eq!(instance_number(r"D:\x\Instance2.exe"), None);
}

#[test]
fn instances_take_their_folders_slot_and_keep_their_children() {
    let mut keeper = keeper(2);
    // Nucleus (10) started instance 1 first, then instance 0; each game
    // started a helper of the same name (a crash reporter), and the PC
    // user's own copy of the game (5, older than Nucleus) runs too.
    let mut desktop = Fake {
        processes: vec![
            process(5, 1, 50, "Game.exe"),
            process(10, 1, 100, "NucleusCoop.exe"),
            process(20, 10, 110, "Game.exe"),
            process(21, 20, 111, "Game.exe"),
            process(30, 10, 120, "game.exe"),
        ],
        paths: BTreeMap::from([
            (5, r"D:\Games\Game.exe".into()),
            (20, r"C:\Nucleus\content\G\Instance1\Game.exe".into()),
            (21, r"C:\Nucleus\content\G\Instance1\Game.exe".into()),
            (30, r"C:\Nucleus\content\G\Instance0\Game.exe".into()),
        ]),
        windows: vec![
            window(1, 5, ON_SCREEN),
            window(2, 21, ON_SCREEN),
            window(3, 30, ON_SCREEN),
        ],
        ..Default::default()
    };
    let job = BTreeSet::from([10, 20, 21, 30]);
    let pass = keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(pass.windows, [Some(3), Some(2)]);
    assert_eq!(pass.roots, [root(30, 120), root(20, 110)]);
    assert_eq!(desktop.unthrottled, BTreeSet::from([20, 21, 30]));
    // The session stops these, never the PC user's own copy.
    assert_eq!(
        keeper.processes(),
        BTreeMap::from([(20, 110), (21, 111), (30, 120)])
    );
    // Parked beside the desktop at each player's stream size; the PC
    // user's window is left alone.
    assert_eq!(
        desktop.placed,
        [
            (
                3,
                Rect {
                    x: 2624,
                    y: 0,
                    width: 1920,
                    height: 1080
                }
            ),
            (
                2,
                Rect {
                    x: 2560 + 64 + 1920 + 64,
                    y: 0,
                    width: 1280,
                    height: 720
                }
            )
        ]
    );
}

#[test]
fn without_instance_folders_instances_fill_slots_in_start_order() {
    let mut keeper = keeper(2);
    let mut desktop = fake(
        vec![
            process(10, 1, 100, "NucleusCoop.exe"),
            process(31, 10, 130, "Game.exe"),
            process(30, 10, 120, "Game.exe"),
        ],
        vec![window(4, 31, ON_SCREEN), window(3, 30, ON_SCREEN)],
    );
    let job = BTreeSet::from([10, 30, 31]);
    let pass = keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(pass.windows, [Some(3), Some(4)]);
    // Outside the job and not below Nucleus' content folder: not an instance.
    let mut keeper = self::keeper(1);
    desktop.processes = vec![process(40, 1, 140, "Game.exe")];
    desktop.windows = vec![window(5, 40, ON_SCREEN)];
    let pass = keeper.pass(&mut desktop, &BTreeSet::new(), &SIZES).unwrap();
    assert_eq!(pass.windows, [None]);
}

#[test]
fn a_closed_window_is_replaced_and_an_exited_instance_reported() {
    let mut keeper = keeper(1);
    let mut desktop = Fake {
        obey: true,
        ..one_game()
    };
    let job = BTreeSet::from([20]);
    assert_eq!(
        keeper.pass(&mut desktop, &job, &SIZES).unwrap().windows,
        [Some(2)]
    );
    // The game recreates its window (a mode change): the new one is followed and parked.
    desktop.windows = vec![window(7, 20, ON_SCREEN)];
    assert_eq!(
        keeper.pass(&mut desktop, &job, &SIZES).unwrap().windows,
        [Some(7)]
    );
    assert_eq!(desktop.placed.last().unwrap().0, 7);
    // No window for a while (loading) is not an exit.
    desktop.windows.clear();
    let pass = keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!((pass.windows, pass.gone), (vec![None], vec![]));
    desktop.processes.clear();
    let pass = keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(pass.gone, [0]);
    assert_eq!(pass.windows, [None]);
    // Reported once.
    assert!(
        keeper
            .pass(&mut desktop, &job, &SIZES)
            .unwrap()
            .gone
            .is_empty()
    );
}

#[test]
fn a_launcher_that_exits_leaves_the_game_as_the_instance() {
    let mut keeper = Keeper::new(
        1,
        &["Launcher.exe".into(), "Game.exe".into()],
        r"C:\N\content",
        100,
    );
    let mut desktop = fake(
        vec![
            process(20, 10, 110, "Launcher.exe"),
            process(21, 20, 111, "Game.exe"),
        ],
        vec![window(2, 21, ON_SCREEN)],
    );
    let job = BTreeSet::from([20, 21]);
    let pass = keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(pass.roots, [root(20, 110)]);
    desktop.processes.remove(0);
    let pass = keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert!(pass.gone.is_empty());
    assert_eq!(pass.roots, [root(21, 111)]);
    assert_eq!(pass.windows, [Some(2)]);
}

#[test]
fn a_reused_pid_is_not_the_instance() {
    // The instance exited and Windows gave its pid to an unrelated process.
    let other = vec![process(20, 3, 500, "Other.exe")];
    let pass = after_the_root_exits(keeper(1), "Game.exe", other, Vec::new());
    assert_eq!(pass.gone, [0]);
}

/// One pass with process 20 as the instance, then one with `processes` and `windows` instead.
fn after_the_root_exits(
    mut keeper: Keeper,
    name: &str,
    processes: Vec<Process>,
    windows: Vec<Window>,
) -> Pass {
    let mut desktop = fake(vec![process(20, 10, 110, name)], Vec::new());
    let job = BTreeSet::from([20]);
    let pass = keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(pass.roots, [root(20, 110)]);
    desktop.processes = processes;
    desktop.windows = windows;
    keeper.pass(&mut desktop, &job, &SIZES).unwrap()
}

#[test]
fn a_root_that_spawns_children_and_exits_within_one_pass_promotes_its_descendant() {
    let names: [String; 2] = ["Stub.exe".into(), "Game.exe".into()];
    for (processes, windows, heir, shown) in [
        // The stub starts a child and exits before the next pass (< 250ms).
        (
            vec![process(21, 20, 111, "Helper.exe")],
            vec![window(7, 21, ON_SCREEN)],
            root(21, 111),
            7,
        ),
        // The stub starts a launcher, the launcher the game, and only the stub exits.
        (
            vec![
                process(21, 20, 111, "Launcher.exe"),
                process(22, 21, 112, "Game.exe"),
            ],
            vec![window(9, 22, ON_SCREEN)],
            root(22, 112),
            9,
        ),
    ] {
        let keeper = Keeper::new(1, &names, r"C:\N\content", 100);
        let pass = after_the_root_exits(keeper, "Stub.exe", processes, windows);
        assert!(pass.gone.is_empty());
        assert_eq!(pass.roots, [heir]);
        assert_eq!(pass.windows, [Some(shown)]);
    }
    for processes in [
        // An unrelated process older than the root, whose parent's pid happened to be 20.
        vec![process(50, 20, 90, "UnrelatedOlder.exe")],
        // A newer process with the pid 20 and a child of its own.
        vec![
            process(20, 3, 200, "Other.exe"),
            process(60, 20, 201, "OtherChild.exe"),
        ],
    ] {
        let pass = after_the_root_exits(keeper(1), "Game.exe", processes, Vec::new());
        assert_eq!(pass.gone, [0]);
    }
}

/// #56: a borderless fullscreen game kept returning to the PC's monitor,
/// and was left there with the PC's keyboard and mouse after 20 tries.
#[test]
fn a_window_that_keeps_returning_to_a_monitor_is_put_back_less_often_never_left() {
    let mut keeper = keeper(1);
    let mut desktop = one_game();
    let job = BTreeSet::from([20]);
    let mut stuck = Vec::new();
    for _ in 0..TRIES + 2 * BACKOFF {
        stuck.extend(keeper.pass(&mut desktop, &job, &SIZES).unwrap().stuck);
    }
    assert!(stuck.is_empty(), "{stuck:?}");
    assert_eq!(desktop.placed.len(), (TRIES + 2) as usize);

    // One that keeps its own size beside the desktop, off the monitors
    // (Sekiro), is left there: it is out of the PC's reach.
    let mut keeper = self::keeper(1);
    let parked = window::parking(SCREEN, 0, SIZES[0]).unwrap();
    desktop.windows = vec![window(
        2,
        20,
        Rect {
            width: 1940,
            ..parked
        },
    )];
    desktop.placed.clear();
    for _ in 0..TRIES + 2 * BACKOFF {
        stuck.extend(keeper.pass(&mut desktop, &job, &SIZES).unwrap().stuck);
    }
    assert_eq!(stuck, [0]);
    assert_eq!(desktop.placed.len(), TRIES as usize);
    // Until it reaches a monitor again.
    desktop.windows = vec![window(2, 20, ON_SCREEN)];
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.placed.len(), TRIES as usize + 1);

    // A window that stays where it was parked is moved once.
    let mut keeper = self::keeper(1);
    desktop.obey = true;
    desktop.placed.clear();
    for _ in 0..3 {
        keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    }
    assert_eq!(desktop.placed.len(), 1);
}

/// #56: a fullscreen game minimised itself when it lost the focus, and
/// the stream lost its window.
#[test]
fn a_window_that_minimises_itself_is_kept_and_restored() {
    let mut keeper = keeper(1);
    let mut desktop = Fake {
        obey: true,
        ..one_game()
    };
    let job = BTreeSet::from([20]);
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    let parked = desktop.windows[0].rect;
    assert_eq!(desktop.placed.len(), 1);
    desktop.windows[0] = Window {
        visible: false,
        minimized: true,
        ..window(
            2,
            20,
            Rect {
                x: -32000,
                y: -32000,
                width: 160,
                height: 28,
            },
        )
    };
    let pass = keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(pass.windows, [Some(2)]);
    assert_eq!(desktop.placed.last(), Some(&(2, parked)));
    assert!(desktop.windows[0].visible && !desktop.windows[0].minimized);
    // Minimised again, but in place: still restored.
    desktop.windows[0].visible = false;
    desktop.windows[0].minimized = true;
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.placed.len(), 3);
    // Minimised beside another window of the instance (a launcher that
    // minimised itself when the game opened): the other is the window.
    desktop.windows[0].visible = false;
    desktop.windows[0].minimized = true;
    desktop.windows.push(window(3, 20, ON_SCREEN));
    assert_eq!(
        keeper.pass(&mut desktop, &job, &SIZES).unwrap().windows,
        [Some(3)]
    );
    assert_eq!(desktop.placed.last().unwrap().0, 3);
    // A minimised window it never followed is no instance's window yet.
    let mut keeper = self::keeper(1);
    desktop.windows.truncate(1);
    assert_eq!(
        keeper.pass(&mut desktop, &job, &SIZES).unwrap().windows,
        [None]
    );
}

/// #56: Split Fiction started in a window with a title bar, which its
/// stream showed above the game.
#[test]
fn a_framed_window_loses_its_frame_then_takes_its_place() {
    let mut keeper = keeper(1);
    let parked = window::parking(SCREEN, 0, SIZES[0]).unwrap();
    let mut desktop = Fake {
        obey: true,
        ..fake(
            vec![process(20, 10, 110, "Game.exe")],
            vec![Window {
                framed: true,
                ..window(2, 20, ON_SCREEN)
            }],
        )
    };
    let job = BTreeSet::from([20]);
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.unframed, [2]);
    assert_eq!(desktop.placed, [(2, parked)]);
    assert!(!desktop.windows[0].framed);
    // Settled: left alone.
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!((desktop.unframed.len(), desktop.placed.len()), (1, 1));
    // Already in its place, a frame alone is taken away too.
    desktop.windows[0].framed = true;
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.unframed, [2, 2]);
    // A game that puts its frame back each time is left framed beside
    // the desktop after its tries, out of the PC's reach.
    let mut keeper = self::keeper(1);
    desktop.keep_frames = true;
    desktop.windows[0].framed = true;
    desktop.unframed.clear();
    let mut stuck = Vec::new();
    for _ in 0..TRIES + 2 * BACKOFF {
        stuck.extend(keeper.pass(&mut desktop, &job, &SIZES).unwrap().stuck);
    }
    assert_eq!(stuck, [0]);
    assert_eq!(desktop.unframed.len(), TRIES as usize);
}

#[test]
fn a_layered_movie_reframing_every_two_seconds_does_not_keep_resetting() {
    let mut keeper = keeper(2);
    let mut desktop = one_game();
    desktop.obey = true;
    desktop.processes.push(process(21, 10, 111, "Game.exe"));
    desktop.windows.push(window(3, 21, ON_SCREEN));
    let job = BTreeSet::from([20, 21]);
    let parked = window::parking(SCREEN, 0, SIZES[0]).unwrap();
    let movie = Rect {
        width: 1926,
        height: 1109,
        ..parked
    };
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    keeper.still(0);
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    desktop.placed.clear();
    for _ in 0..5 {
        desktop.windows[0].framed = true;
        desktop.windows[0].rect = movie;
        for _ in 0..8 {
            keeper.pass(&mut desktop, &job, &SIZES).unwrap();
        }
    }
    assert_eq!(desktop.unframed, [2]);
    assert_eq!(desktop.placed, [(2, parked)]);
    // A window that reaches the next player, a monitor, or a new request
    // still gets its proper size.
    desktop.windows[0].rect.width += 200;
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    desktop.windows[0].rect = ON_SCREEN;
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    desktop.windows[0].rect = movie;
    desktop.windows[0].framed = true;
    keeper.pass(&mut desktop, &job, &[(1280, 720)]).unwrap();
    assert_eq!(desktop.placed[1..3], [(2, parked), (2, parked)]);
    assert_eq!(desktop.windows[0].rect.width, 1280);
}

/// #516: Windows doesn't draw an older game's window beside the desktop
/// unless it is layered, so its stream stayed black.
#[test]
fn a_window_without_new_pictures_is_made_layered_where_it_stands() {
    let job = BTreeSet::from([20]);
    let mut keeper = keeper(1);
    let mut desktop = Fake {
        obey: true,
        ..one_game()
    };
    // Said before the window shows, or of a slot there isn't: nothing.
    keeper.still(0);
    keeper.still(7);
    // A stream larger than the monitor is parked at its size all the same.
    let wide = [(3840, 1440)];
    let parked = window::parking(SCREEN, 0, wide[0]).unwrap();
    for _ in 0..3 {
        keeper.pass(&mut desktop, &job, &wide).unwrap();
    }
    assert!(desktop.layered.is_empty());
    keeper.still(0);
    for _ in 0..3 {
        keeper.pass(&mut desktop, &job, &wide).unwrap();
    }
    assert_eq!(desktop.layered, [2], "once");
    assert_eq!(desktop.windows[0].rect, parked);
    assert_eq!(desktop.placed.len(), 1, "never moved for it");
    // Its pictures stopped once more, as with the PC's screens: layered anew, once.
    keeper.still(0);
    for _ in 0..3 {
        keeper.pass(&mut desktop, &job, &wide).unwrap();
    }
    assert_eq!(desktop.layered, [2, 2]);
    // On a locked PC the list is the lock screen's. Once the window is back it is told, once.
    let windows = std::mem::take(&mut desktop.windows);
    keeper.pass(&mut desktop, &job, &wide).unwrap();
    keeper.still(0);
    keeper.pass(&mut desktop, &job, &wide).unwrap();
    desktop.windows = windows;
    for _ in 0..3 {
        keeper.pass(&mut desktop, &job, &wide).unwrap();
    }
    assert_eq!(desktop.layered, [2, 2, 2]);
    // So is one that is told only after that.
    desktop.layered.pop();
    keeper.still(0);
    keeper.pass(&mut desktop, &job, &wide).unwrap();
    assert_eq!(desktop.layered, [2, 2, 2]);
    desktop.layered.pop();
    // A game that sets its own style loses it: again, but not at every pass for ever.
    for _ in 0..TRIES + 2 * BACKOFF {
        desktop.windows[0].layered = false;
        keeper.pass(&mut desktop, &job, &wide).unwrap();
    }
    assert_eq!(desktop.layered.len() as u32, 2 + TRIES + 2);
    // Once it keeps it, every loss counts anew.
    desktop.windows[0].layered = true;
    keeper.pass(&mut desktop, &job, &wide).unwrap();
    desktop.windows[0].layered = false;
    keeper.pass(&mut desktop, &job, &wide).unwrap();
    assert!(desktop.windows[0].layered);
    // The window it replaces that one with may be drawn anyway.
    desktop.windows = vec![window(3, 20, ON_SCREEN)];
    keeper.pass(&mut desktop, &job, &wide).unwrap();
    assert!(!desktop.windows[0].layered);
    keeper.still(0);
    keeper.pass(&mut desktop, &job, &wide).unwrap();
    assert!(desktop.windows[0].layered);
}

/// A game that hangs as its window should change costs the other player
/// nothing, and itself nothing for good.
#[test]
fn a_hung_game_keeps_no_other_window_from_being_layered() {
    let mut keeper = keeper(2);
    let mut desktop = Fake {
        obey: true,
        hung: BTreeSet::from([2]),
        ..fake(
            vec![
                process(20, 10, 110, "Game.exe"),
                process(30, 10, 120, "Game.exe"),
            ],
            vec![window(2, 20, ON_SCREEN), window(3, 30, ON_SCREEN)],
        )
    };
    let job = BTreeSet::from([20, 30]);
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    keeper.still(0);
    keeper.still(1);
    for _ in 0..2 * TRIES {
        keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    }
    assert_eq!(desktop.layered, [3]);
    desktop.hung.clear();
    for _ in 0..BACKOFF {
        keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    }
    assert_eq!(desktop.layered, [3, 2]);
}

#[test]
fn a_stream_too_large_to_park_is_an_error() {
    let mut keeper = keeper(1);
    let mut desktop = one_game();
    let error = keeper
        .pass(&mut desktop, &BTreeSet::from([20]), &[(40000, 1080)])
        .unwrap_err()
        .to_string();
    assert!(error.contains("does not fit"), "{error}");
}

#[test]
fn assigning_one_restarted_instance_preserves_surviving_siblings_processes() {
    let mut keeper = keeper(2);
    let mut desktop = Fake {
        processes: vec![
            process(10, 1, 100, "NucleusCoop.exe"),
            process(20, 10, 110, "Game.exe"),
            process(30, 10, 120, "Game.exe"),
            process(31, 30, 121, "Game.exe"),
            process(32, 30, 122, "Helper.exe"),
        ],
        paths: BTreeMap::from([
            (20, r"C:\Nucleus\content\G\Instance1\Game.exe".into()),
            (30, r"C:\Nucleus\content\G\Instance0\Game.exe".into()),
            (31, r"C:\Nucleus\content\G\Instance0\Game.exe".into()),
            (32, r"C:\Nucleus\content\G\Instance0\Helper.exe".into()),
        ]),
        windows: vec![window(2, 20, ON_SCREEN), window(3, 31, ON_SCREEN)],
        ..Default::default()
    };
    let job = BTreeSet::from([10, 20, 30, 31, 32]);
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(
        keeper.processes(),
        BTreeMap::from([(20, 110), (30, 120), (31, 121), (32, 122)])
    );

    // Parent process 30 exits leaving its two sibling children 31 (heir) and 32 running;
    // both 31 and its sibling 32 must stay tracked alongside Instance 1 (20).
    desktop.processes = vec![
        process(10, 1, 100, "NucleusCoop.exe"),
        process(20, 10, 110, "Game.exe"),
        process(31, 30, 121, "Game.exe"),
        process(32, 30, 122, "Helper.exe"),
    ];
    desktop.paths = BTreeMap::from([
        (20, r"C:\Nucleus\content\G\Instance1\Game.exe".into()),
        (31, r"C:\Nucleus\content\G\Instance0\Game.exe".into()),
        (32, r"C:\Nucleus\content\G\Instance0\Helper.exe".into()),
    ]);
    let job = BTreeSet::from([10, 20, 31, 32]);
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(
        keeper.processes(),
        BTreeMap::from([(20, 110), (31, 121), (32, 122)])
    );
}

#[test]
fn coop_a_new_player_size_retries_a_stuck_window_once_per_change() {
    let mut keeper = keeper(1);
    let mut desktop = one_game();
    let job = BTreeSet::from([20]);
    let parked = window::parking(SCREEN, 0, SIZES[0]).unwrap();
    desktop.windows = vec![window(
        2,
        20,
        Rect {
            width: 1940,
            ..parked
        },
    )];
    for _ in 0..TRIES + 3 {
        keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    }
    assert_eq!(desktop.placed.len(), TRIES as usize);
    desktop.placed.clear();
    desktop.obey = true;
    let size = (1280, 800);
    for _ in 0..3 {
        keeper.pass(&mut desktop, &job, &[size]).unwrap();
    }
    assert_eq!(
        desktop.placed,
        [(2, window::parking(SCREEN, 0, size).unwrap())]
    );
}

#[test]
fn only_a_parked_game_gives_focus_back_to_the_pc() {
    let mut keeper = keeper(2);
    let mut desktop = one_game();
    desktop.obey = true;
    desktop.windows.extend([
        window(3, 40, ON_SCREEN),
        window(4, 41, ON_SCREEN),
        window(5, 10, ON_SCREEN),
    ]);
    let job = BTreeSet::from([10, 20]);
    desktop.foreground = Some((2, 20));
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    // A handler locking input keeps charge of the foreground.
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.foreground, Some((2, 20)));

    keeper.keep_pc_focus(Some((3, 40)));
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.foreground, Some((3, 40)));
    // The person switched apps. Neither that nor the helper coming to
    // the front should be interrupted or give the helper the next key.
    for front in [(4, 41), (5, 10)] {
        desktop.foreground = Some(front);
        keeper.pass(&mut desktop, &job, &SIZES).unwrap();
        assert_eq!(desktop.foreground, Some(front));
    }
    desktop.foreground = Some((2, 20));
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.foreground, Some((4, 41)));
    // The app closed. Do not activate a new window with its old handle.
    desktop.windows[2].pid = 42;
    desktop.foreground = Some((2, 20));
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.foreground, None);
}

#[test]
fn a_parked_game_gets_one_focus_request_per_activation_even_on_refusal() {
    let mut keeper = keeper(2);
    let mut desktop = one_game();
    desktop.obey = true;
    desktop.refuse_focus = true;
    desktop.windows.push(window(3, 40, ON_SCREEN));
    desktop.windows.push(window(4, 41, ON_SCREEN));
    let game = (2, 20);
    let app = (3, 40);
    let job = BTreeSet::from([10, 20]);
    keeper.keep_pc_focus(Some(app));
    desktop.foreground = Some(game);
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(
        desktop.focus_attempts, 1,
        "already parked on the first pass"
    );
    for _ in 0..50 {
        keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    }
    assert_eq!(desktop.focus_attempts, 1);
    desktop.refuse_focus = false;
    for _ in 0..2 {
        desktop.foreground = Some(app);
        keeper.pass(&mut desktop, &job, &SIZES).unwrap();
        desktop.foreground = Some(game);
        keeper.pass(&mut desktop, &job, &SIZES).unwrap();
        assert_eq!(desktop.foreground, Some(app));
    }
    desktop.foreground = Some(game);
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.foreground, Some(game));
    assert_eq!(desktop.focus_attempts, 3);
    desktop.foreground = Some((4, 41));
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    desktop.foreground = Some(game);
    keeper.pass(&mut desktop, &job, &SIZES).unwrap();
    assert_eq!(desktop.focus_attempts, 4);
    assert_eq!(desktop.foreground, Some((4, 41)));
}

#[test]
fn focus_returns_use_a_rolling_ten_seconds_then_wait_for_a_different_app() {
    let mut pc = PcFocus::default();
    let now = Instant::now();
    for second in [0, 5, 10, 11] {
        pc.on_pc((3, 40));
        assert!(pc.try_return((2, 20), now + Duration::from_secs(second)));
    }
    pc.on_pc((3, 40));
    assert!(!pc.try_return((2, 20), now + Duration::from_secs(90)));
    pc.on_pc((4, 41));
    assert!(pc.try_return((2, 20), now + Duration::from_secs(91)));
}
