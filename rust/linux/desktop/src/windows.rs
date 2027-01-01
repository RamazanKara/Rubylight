//! The windows on the desktop. Wayland tells programs nothing of each other's windows, so each
//! compositor is asked in its own way: sway, i3 and Hyprland over their sockets, X11 through the
//! window manager's properties. KWin's scripts report to the host's own D-Bus object (`kwin`).
mod gnome;

use crate::RECT;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// Reserved internal source while an app is starting or replacing its window. It has no
/// desktop input coordinates and must never be opened as an output.
pub const WAITING: &str = "rubylight:waiting-for-window";

/// The compositor gives a capture client this identifier, independent of title or stacking.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Foreign(String),
    Kwin(String),
    /// A window token issued by one instance of the optional GNOME Shell extension.
    Mutter(u64),
}

impl Source {
    /// The host's tracker has a fixed-width window handle. Keep the full token for capture.
    pub fn id(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        self.hash(&mut hash);
        hash.finish()
    }
}

/// A window that is on some output now, or minimized.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    /// XID on X11, otherwise the identifier of the Wayland capture source. Zero if unknown.
    pub id: u64,
    pub source: Option<Source>,
    pub pid: u32,
    /// The Wayland app id or X11 class.
    pub app_id: String,
    pub title: String,
    /// In the desktop's logical coordinates.
    pub rect: RECT,
    pub focused: bool,
    pub fullscreen: bool,
    pub minimized: bool,
}

/// How long a compositor may take to answer.
const PATIENCE: Duration = Duration::from_millis(500);
/// Several callers ask within one frame; the compositor is asked once.
const FRESH: Duration = Duration::from_millis(50);
/// A failed query is neither a list of zero windows nor evidence that a game closed.
const RETRY: Duration = Duration::from_millis(250);

pub type Snapshot = Arc<[Window]>;
type Pushed = Box<dyn Fn() -> Option<Snapshot> + Send>;
static PUSHED: Mutex<Option<Pushed>> = Mutex::new(None);
/// Sets where windows come from on a compositor that must be told to report them.
pub fn set_source(source: impl Fn() -> Option<Snapshot> + Send + 'static) {
    *PUSHED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(source));
}

fn snapshot() -> Result<Snapshot> {
    static CACHE: Mutex<Option<(Instant, Option<Snapshot>)>> = Mutex::new(None);
    if let Some(source) = &*PUSHED.lock().unwrap_or_else(PoisonError::into_inner) {
        return source().context("the compositor has not reported its windows");
    }
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, windows)) = &*cache
        && at.elapsed() < if windows.is_some() { FRESH } else { RETRY }
    {
        return windows
            .clone()
            .context("window list temporarily unavailable");
    }
    let read = read().map(Snapshot::from);
    if let Err(error) = &read {
        tracing::debug!(%error, "the desktop does not tell its windows");
    }
    *cache = Some((Instant::now(), read.as_ref().ok().cloned()));
    read
}

/// Optional metadata for focus, placement and audio callers.
pub fn windows() -> Vec<Window> {
    snapshot().map(|list| list.to_vec()).unwrap_or_default()
}

/// Only a successful snapshot may be used as evidence that a window no longer exists.
/// On native X11 the server verifies owners, even if i3 supplied the ordinary metadata.
pub fn capture_windows() -> Result<Snapshot> {
    if !crate::is_wayland() {
        return x11(X11::windows).map(Snapshot::from);
    }
    let list = snapshot()?;
    ensure!(
        list.iter()
            .all(|w| w.id != 0 && (1..=i32::MAX as u32).contains(&w.pid) && w.source.is_some()),
        "the compositor did not identify every application window and owner"
    );
    Ok(list)
}

/// GNOME's opt-in extension intentionally lists only the active workspace.
pub fn all_workspaces() -> bool {
    crate::x11::native()
        || i3_socket().is_some()
        || PUSHED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
}

/// The window with the keyboard focus.
pub fn focused() -> Option<Window> {
    windows().into_iter().find(|window| window.focused)
}
/// Gives a process' window the focus. False when it has none or the desktop does not allow it.
pub fn activate(pid: u32) -> bool {
    let done = if let Some(path) = i3_socket() {
        i3(&path, 0, &format!("[pid={pid}] focus")).is_ok_and(|reply| {
            reply
                .as_array()
                .is_some_and(|r| r.iter().any(|r| r["success"] == true))
        })
    } else if let Some(path) = hyprland_socket() {
        let ask = |command: &str| {
            let reply = hyprland(&path, command)?;
            ensure!(reply.trim() == "ok", "{reply}");
            Ok(())
        };
        let window = format!("pid:{pid}");
        hyprland_focus(ask, "window", &window).is_ok()
    } else if !crate::is_wayland() {
        x11(|x| x.activate(pid)).unwrap_or(false)
    } else {
        false
    };
    if done {
        tracing::debug!(pid, "focused the window");
    }
    done
}
fn read() -> Result<Vec<Window>> {
    if let Some(path) = i3_socket() {
        let tree = i3(&path, 4, "")?;
        ensure!(
            tree["type"] == "root" && tree["nodes"].is_array(),
            "invalid workspace tree"
        );
        return Ok(i3_windows(&tree));
    }
    if let Some(path) = hyprland_socket() {
        let ask = |what| -> Result<Value> { Ok(serde_json::from_str(&hyprland(&path, what)?)?) };
        let (clients, monitors) = (ask("j/clients")?, ask("j/monitors")?);
        ensure!(
            clients.is_array() && monitors.is_array(),
            "invalid Hyprland snapshot"
        );
        return Ok(hyprland_windows(&clients, &monitors));
    }
    if crate::is_wayland() && crate::desktop_names().iter().any(|name| name == "gnome") {
        return gnome::read();
    }
    // XWayland knows only some of the windows, and would call one of them the focused one.
    ensure!(
        !crate::is_wayland(),
        "no way to ask this Wayland compositor"
    );
    x11(X11::windows)
}

fn i3_socket() -> Option<PathBuf> {
    ["SWAYSOCK", "I3SOCK"]
        .iter()
        .find_map(std::env::var_os)
        .map(PathBuf::from)
}
fn i3(path: &Path, kind: u32, body: &str) -> Result<Value> {
    const MAGIC: &[u8] = b"i3-ipc";
    let mut socket = crate::compositor_ipc(path, PATIENCE)?;
    let mut message = MAGIC.to_vec();
    message.extend((body.len() as u32).to_ne_bytes());
    message.extend(kind.to_ne_bytes());
    message.extend(body.as_bytes());
    socket.write_all(&message)?;
    let mut header = [0; 14];
    socket.read_exact(&mut header)?;
    ensure!(
        header.starts_with(MAGIC) && header[10..] == kind.to_ne_bytes(),
        "invalid i3 reply"
    );
    let length = u32::from_ne_bytes(header[6..10].try_into().expect("four bytes"));
    ensure!(length < 64 << 20, "an answer of {length} bytes");
    let mut reply = vec![0; length as usize];
    socket.read_exact(&mut reply)?;
    Ok(serde_json::from_slice(&reply)?)
}
fn number(value: &Value) -> i32 {
    value.as_f64().unwrap_or(0.) as i32
}
fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}
fn i3_windows(tree: &Value) -> Vec<Window> {
    fn visit(node: &Value, shown: bool, found: &mut Vec<Window>) {
        // A scratchpad or a hidden workspace still owns its windows. Borrow the
        // tree in place instead of cloning each subtree at every depth.
        let shown = shown && !(node["type"] == "output" && node["name"] == "__i3");
        let children = |name: &str| node[name].as_array().map(Vec::as_slice).unwrap_or_default();
        let pid = node["pid"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        // Keep incomplete identities so capture_windows can reject the snapshot.
        let is_window = (pid != 0 || node["foreign_toplevel_identifier"].is_string())
            && children("nodes").is_empty()
            && matches!(node["type"].as_str(), Some("con" | "floating_con"));
        if is_window {
            let rect = &node["rect"];
            let (left, top) = (number(&rect["x"]), number(&rect["y"]));
            let visible = shown && node["visible"].as_bool().unwrap_or(true);
            let source = node["foreign_toplevel_identifier"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(|id| Source::Foreign(id.to_owned()));
            found.push(Window {
                id: source.as_ref().map_or(0, Source::id),
                source,
                pid,
                app_id: match node["app_id"].as_str() {
                    Some(id) => id.to_owned(),
                    None => text(&node["window_properties"]["class"]),
                },
                title: text(&node["name"]),
                rect: RECT {
                    left,
                    top,
                    right: left.saturating_add(number(&rect["width"])),
                    bottom: top.saturating_add(number(&rect["height"])),
                },
                focused: visible && node["focused"] == true,
                fullscreen: node["fullscreen_mode"].as_i64().unwrap_or(0) > 0,
                minimized: !visible,
            });
            return;
        }
        for child in children("floating_nodes")
            .iter()
            .rev()
            .chain(children("nodes"))
        {
            visit(child, shown, found);
        }
    }
    let mut found = vec![];
    visit(tree, true, &mut found);
    // A stable sort: what is on top of the rest first.
    found.sort_by_key(|window| (window.minimized, !window.focused, !window.fullscreen));
    found
}

fn hyprland_socket() -> Option<PathBuf> {
    let instance = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(
        PathBuf::from(runtime)
            .join("hypr")
            .join(instance)
            .join(".socket.sock"),
    )
}
/// Hyprland takes a command in the language of its configuration: its own, or Lua since 0.55. Each
/// refuses the other's, so the second is asked when the first is refused. `what` is `monitor` or
/// `window`.
pub fn hyprland_focus(ask: impl Fn(&str) -> Result<()>, what: &str, which: &str) -> Result<()> {
    ask(&format!("dispatch focus{what} {which}")).or_else(|own| {
        ask(&format!("dispatch hl.dsp.focus({{ {what} = {which:?} }})"))
            .map_err(|lua| anyhow::anyhow!("{own:#}; {lua:#}"))
    })
}
/// Has Hyprland draw a frame on every display, where nothing changes: it takes away the oldest 0 of
/// its notifications and then draws. Without the number it would take them all.
pub(crate) fn hyprland_draw() -> Result<()> {
    let path = hyprland_socket().context("Hyprland's socket is not known")?;
    let reply = hyprland(&path, "dismissnotify 0")?;
    ensure!(reply.trim() == "ok", "{reply}");
    Ok(())
}
/// The displays that are on and mirror another one, and that one.
pub(crate) fn hyprland_mirrors() -> Result<Vec<(String, String)>> {
    let path = hyprland_socket().context("Hyprland's socket is not known")?;
    let monitors: Value = serde_json::from_str(&hyprland(&path, "j/monitors all")?)?;
    Ok(mirrors(
        monitors.as_array().context("invalid list of displays")?,
    ))
}
fn mirrors(monitors: &[Value]) -> Vec<(String, String)> {
    let name = |monitor: &Value| Some(monitor["name"].as_str()?.to_owned());
    let shown = |monitor: &Value| {
        // The number of the other one, or "none".
        let id: i64 = monitor["mirrorOf"].as_str()?.parse().ok()?;
        name(monitors.iter().find(|other| other["id"] == id)?)
    };
    let pair = |monitor| Some((name(monitor)?, shown(monitor)?));
    // One that is off may still tell what it mirrored.
    let on = monitors
        .iter()
        .filter(|monitor| monitor["disabled"] != true);
    on.filter_map(pair).collect()
}
fn hyprland(path: &Path, command: &str) -> Result<String> {
    let mut socket = crate::compositor_ipc(path, PATIENCE)?;
    socket.write_all(command.as_bytes())?;
    let mut reply = String::new();
    socket.read_to_string(&mut reply)?;
    Ok(reply)
}
fn hyprland_windows(clients: &Value, monitors: &Value) -> Vec<Window> {
    let shown: Vec<i64> = monitors
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|m| [&m["activeWorkspace"]["id"], &m["specialWorkspace"]["id"]])
        .filter_map(Value::as_i64)
        .filter(|id| *id != 0)
        .collect();
    let mut found: Vec<(i64, Window)> = clients
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["mapped"] != false && c["hidden"] != true)
        .filter(|c| {
            c["pinned"] == true
                || c["workspace"]["id"]
                    .as_i64()
                    .is_some_and(|id| shown.contains(&id))
        })
        .map(|c| {
            let (left, top) = (number(&c["at"][0]), number(&c["at"][1]));
            // 0 is the focused one, the others follow in the order they had the focus.
            let order = c["focusHistoryID"].as_i64().unwrap_or(i64::MAX);
            // 1 is maximized; older versions say only yes or no.
            let fullscreen = c["fullscreen"]
                .as_i64()
                .map_or(c["fullscreen"] == true, |m| m & 2 != 0);
            (
                order,
                Window {
                    id: 0,
                    source: None,
                    pid: c["pid"].as_u64().unwrap_or(0) as u32,
                    app_id: text(&c["class"]),
                    title: text(&c["title"]),
                    rect: RECT {
                        left,
                        top,
                        right: left + number(&c["size"][0]),
                        bottom: top + number(&c["size"][1]),
                    },
                    focused: order == 0,
                    fullscreen,
                    minimized: false,
                },
            )
        })
        .collect();
    found.sort_by_key(|(order, window)| (*order, !window.fullscreen));
    found.into_iter().map(|(_, window)| window).collect()
}

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST_STACKING,
        _NET_CLIENT_LIST,
        _NET_WM_NAME,
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_DESKTOP,
        _NET_CURRENT_DESKTOP,
    }
}
/// Only the X server knows which local client owns an XID. A window's PID property is writable
/// by any client. A zero XID in this request would ask for *all* clients.
pub fn x11_owner(connection: &impl x11rb::connection::Connection, window: u32) -> Result<u32> {
    use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt};
    ensure!(window != 0, "missing X11 window");
    let mask = ClientIdMask::LOCAL_CLIENT_PID;
    let reply = connection
        .res_query_client_ids(&[ClientIdSpec {
            client: window,
            mask,
        }])?
        .reply()
        .context("window capture requires X-Resource 1.2")?;
    let [id] = reply.ids.as_slice() else {
        bail!("X11 window has no local owner");
    };
    ensure!(
        id.spec.mask == mask && id.value.len() == 1,
        "invalid X11 owner"
    );
    let pid = id.value[0];
    ensure!(pid > 0 && pid <= i32::MAX as u32, "invalid X11 owner PID");
    Ok(pid)
}

/// Fresh server-verified picker results, including when i3 supplies the usual desktop list.
pub fn x11_windows() -> Vec<Window> {
    x11(X11::windows).unwrap_or_default()
}

/// The current top-level window without describing every other client on the desktop.
pub fn x11_focused() -> Option<u64> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    x11(|x| {
        let active = x
            .connection
            .get_property(
                false,
                x.root,
                x.atoms._NET_ACTIVE_WINDOW,
                AtomEnum::WINDOW,
                0,
                1,
            )?
            .reply()?;
        let id = match active.value32().and_then(|mut ids| ids.next()) {
            Some(id) => id,
            None => x.connection.get_input_focus()?.reply()?.focus,
        };
        Ok(
            (id > 1 && id != x.root && x11_owner(&x.connection, id).is_ok())
                .then_some(u64::from(id)),
        )
    })
    .ok()
    .flatten()
}

pub fn x11_window(id: u64, pid: u32) -> Option<Window> {
    let window = u32::try_from(id).ok()?;
    x11(|x| x.lookup(Some(window)))
        .ok()?
        .pop()
        .filter(|w| w.pid == pid)
}

struct X11 {
    connection: x11rb::rust_connection::RustConnection,
    root: u32,
    atoms: Atoms,
}
/// Runs `ask` on a connection kept for the process, and drops it when it fails.
fn x11<T>(ask: impl FnOnce(&X11) -> Result<T>) -> Result<T> {
    static X: Mutex<Option<X11>> = Mutex::new(None);
    let mut slot = X.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_none() {
        let (connection, root) = crate::x11::root_connection()?;
        let atoms = Atoms::new(&connection)?.reply()?;
        *slot = Some(X11 {
            connection,
            root,
            atoms,
        });
    }
    let Some(x) = slot.as_ref() else {
        bail!("no X connection")
    };
    let result = ask(x);
    if result.is_err() {
        *slot = None;
    }
    result
}
impl X11 {
    fn clients(&self) -> Result<Vec<u32>> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
        for name in [
            self.atoms._NET_CLIENT_LIST_STACKING,
            self.atoms._NET_CLIENT_LIST,
        ] {
            let list = self
                .connection
                .get_property(false, self.root, name, AtomEnum::WINDOW, 0, 4096)?
                .reply()?;
            if list.type_ == u32::from(AtomEnum::NONE) {
                continue;
            }
            ensure!(
                list.bytes_after == 0 && list.type_ == u32::from(AtomEnum::WINDOW),
                "truncated or invalid X11 window list"
            );
            return Ok(list
                .value32()
                .context("invalid X11 window list format")?
                .collect());
        }
        // Bare X servers without an EWMH window manager still expose the root's children.
        Ok(self.connection.query_tree(self.root)?.reply()?.children)
    }
    fn windows(&self) -> Result<Vec<Window>> {
        self.lookup(None)
    }
    fn lookup(&self, wanted: Option<u32>) -> Result<Vec<Window>> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
        let root = |name| {
            self.connection
                .get_property(false, self.root, name, AtomEnum::ANY, 0, 1)
        };
        let active = root(self.atoms._NET_ACTIVE_WINDOW)?;
        let desktop = root(self.atoms._NET_CURRENT_DESKTOP)?;
        let windows = self.clients()?;
        let active = active.reply()?.value32().and_then(|mut v| v.next());
        let desktop = desktop.reply()?.value32().and_then(|mut v| v.next());
        let mut found = vec![];
        for window in windows.into_iter().rev() {
            ensure!(
                window != 0 && window != self.root,
                "invalid top-level X11 window"
            );
            if wanted.is_some_and(|id| id != window) {
                continue;
            }
            // Even a client disappearing mid-query makes this snapshot inconclusive.
            // A fresh list can confirm the closure on the next pass.
            if let Some(info) = self.describe(window, desktop, active)? {
                found.push(info);
            }
            if wanted.is_some() {
                break;
            }
        }
        Ok(found)
    }
    fn describe(
        &self,
        window: u32,
        desktop: Option<u32>,
        active: Option<u32>,
    ) -> Result<Option<Window>> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, MapState, WindowClass};
        let atoms = &self.atoms;
        let c = &self.connection;
        // Submit all requests before the first reply. A tracked window costs one round trip
        // for its metadata and server credentials, independent of the number of properties.
        let read = |key| c.get_property(false, window, key, AtomEnum::ANY, 0, 1024);
        let geometry = c.get_geometry(window)?;
        let place = c.translate_coordinates(window, self.root, 0, 0)?;
        let attrs = c.get_window_attributes(window)?;
        let on = read(atoms._NET_WM_DESKTOP)?;
        let state = read(atoms._NET_WM_STATE)?;
        let class = read(AtomEnum::WM_CLASS.into())?;
        let title = read(atoms._NET_WM_NAME)?;
        let legacy = read(AtomEnum::WM_NAME.into())?;
        let pid = x11_owner(c, window);
        let attrs = attrs.reply()?;
        let on = on.reply()?.value32().and_then(|mut v| v.next());
        let state = state.reply()?;
        let has = |atom| state.value32().is_some_and(|mut v| v.any(|a| a == atom));
        if attrs.class != WindowClass::INPUT_OUTPUT || attrs.override_redirect {
            return Ok(None);
        }
        let minimized = has(atoms._NET_WM_STATE_HIDDEN)
            || on.is_some_and(|on| on != u32::MAX && Some(on) != desktop)
            || attrs.map_state != MapState::VIEWABLE;
        let pid = pid?;
        let geometry = geometry.reply()?;
        let place = place.reply()?;
        let (left, top) = (i32::from(place.dst_x), i32::from(place.dst_y));
        // Two texts, each ended by a zero: the instance and the class.
        let class = class.reply()?.value;
        let class = class.split(|b| *b == 0).nth(1).unwrap_or_default();
        let mut title = title.reply()?.value;
        if title.is_empty() {
            title = legacy.reply()?.value;
        }
        Ok(Some(Window {
            id: u64::from(window),
            source: None,
            pid,
            app_id: String::from_utf8_lossy(class).into_owned(),
            title: String::from_utf8_lossy(&title).into_owned(),
            rect: RECT {
                left,
                top,
                right: left + i32::from(geometry.width),
                bottom: top + i32::from(geometry.height),
            },
            focused: !minimized && Some(window) == active,
            fullscreen: has(atoms._NET_WM_STATE_FULLSCREEN),
            minimized,
        }))
    }
    fn activate(&self, pid: u32) -> Result<bool> {
        use x11rb::{
            connection::Connection,
            protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask},
        };
        for window in self.clients()?.into_iter().rev() {
            if x11_owner(&self.connection, window).ok() == Some(pid) {
                // 2: asked by a pager, which window managers obey.
                let event = ClientMessageEvent::new(
                    32,
                    window,
                    self.atoms._NET_ACTIVE_WINDOW,
                    [2, 0, 0, 0, 0],
                );
                self.connection.send_event(
                    false,
                    self.root,
                    EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                    event,
                )?;
                self.connection.flush()?;
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The answers are Hyprland's own, from `dispatchRequest` in its HyprCtl.cpp.
    #[test]
    fn hyprland_gets_the_focus_in_the_language_of_its_configuration() {
        let asked = std::cell::RefCell::new(vec![]);
        let hyprland = |lua: bool, known: bool| {
            let asked = &asked;
            move |command: &str| {
                asked.borrow_mut().push(command.to_owned());
                ensure!(command.contains('(') == lua, "Invalid dispatcher");
                ensure!(known, "monitor not found");
                Ok(())
            }
        };
        hyprland_focus(hyprland(false, true), "monitor", "HEADLESS-2").unwrap();
        hyprland_focus(hyprland(true, true), "window", "pid:7").unwrap();
        assert_eq!(
            asked.take(),
            [
                "dispatch focusmonitor HEADLESS-2",
                "dispatch focuswindow pid:7",
                "dispatch hl.dsp.focus({ window = \"pid:7\" })",
            ]
        );
        for lua in [false, true] {
            let error = hyprland_focus(hyprland(lua, false), "monitor", "DP-9").unwrap_err();
            assert!(error.to_string().contains("monitor not found"), "{error}");
        }
    }
    #[test]
    fn hyprland_tells_which_display_mirrors_another() {
        let all = json!([
            {"id": 0, "name": "DP-1", "mirrorOf": "none", "disabled": false},
            {"id": 2, "name": "HDMI-A-1", "mirrorOf": "0", "disabled": false},
            {"id": 3, "name": "DP-2", "mirrorOf": "7"},
            {"id": 4, "name": "DP-3"},
            {"id": 5, "name": "DP-4", "mirrorOf": "0", "disabled": true},
        ]);
        let pair = ("HDMI-A-1".to_owned(), "DP-1".to_owned());
        assert_eq!(mirrors(all.as_array().unwrap()), [pair]);
    }
    #[test]
    fn sway_keeps_hidden_windows_after_the_visible_ones() {
        let window = |pid: u32, focused: bool, visible: bool, fullscreen: u32| {
            json!({"type":"con","pid":pid,"name":format!("w{pid}"),"app_id":"app","focused":focused,
                "visible":visible,"fullscreen_mode":fullscreen,"nodes":[],"floating_nodes":[],
                "foreign_toplevel_identifier":format!("w{pid}"),
                "rect":{"x":10,"y":20,"width":300,"height":200}})
        };
        let tree = json!({"type":"root","name":"root","nodes":[
            {"type":"output","name":"__i3","nodes":[window(9, false, true, 0)]},
            {"type":"output","name":"DP-1","nodes":[{"type":"workspace","name":"1","nodes":[
                window(1, false, true, 0), window(2, false, false, 0), window(3, false, true, 1)],
                "floating_nodes":[window(4, true, true, 0)]}]}]});
        let found = i3_windows(&tree);
        assert_eq!(
            found.iter().map(|w| w.pid).collect::<Vec<_>>(),
            [4, 3, 1, 9, 2]
        );
        assert!(
            found[3..]
                .iter()
                .all(|w| w.minimized && !w.focused && w.id != 0)
        );
        assert!(found[0].focused && found[1].fullscreen);
        assert_eq!(
            found[2].rect,
            RECT {
                left: 10,
                top: 20,
                right: 310,
                bottom: 220
            }
        );
    }
    #[test]
    fn hyprlands_clients_are_those_of_the_shown_workspaces() {
        let client = |pid: u32, workspace: i64, order: i64, fullscreen: Value| {
            json!({"pid":pid,"class":"c","title":"t","at":[0,0],"size":[1920,1080],"mapped":true,
                "hidden":false,"workspace":{"id":workspace},"focusHistoryID":order,"fullscreen":fullscreen})
        };
        let clients = json!([
            client(1, 1, 2, json!(1)),
            client(2, 5, 1, json!(0)),
            client(3, 1, 0, json!(2))
        ]);
        let monitors = json!([{"activeWorkspace":{"id":1},"specialWorkspace":{"id":0}}]);
        let found = hyprland_windows(&clients, &monitors);
        assert_eq!(found.iter().map(|w| w.pid).collect::<Vec<_>>(), [3, 1]);
        assert!(found[0].focused && found[0].fullscreen && !found[1].fullscreen);
    }
}
