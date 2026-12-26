//! The desktop's screen-sharing portal. Validate the selected display on every grant,
//! including a restored one, before opening its restricted PipeWire connection.
use crate::{Capture, Cast, Error, Options, Way};
use async_io::{Timer, block_on};
use futures_lite::{StreamExt, future};
use rubylight_linux_desktop::{self as desktop, Output};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value},
};

const BUS: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const SCREEN_CAST: &str = "org.freedesktop.portal.ScreenCast";
/// How long the user has to answer the desktop's question.
const ANSWER: Duration = Duration::from_secs(60);
type Answer = HashMap<String, OwnedValue>;
type Streams = Vec<(u32, Answer)>;

struct Session {
    connection: Connection,
    path: OwnedObjectPath,
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = Proxy::new(
            &self.connection,
            BUS,
            self.path.as_ref(),
            "org.freedesktop.portal.Session",
        )
        .and_then(|session| session.call::<_, _, ()>("Close", &()));
    }
}
fn token() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "rubylight_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
/// Makes a request and waits for its answer, which comes as a signal of an object the caller
/// names beforehand.
fn request(
    connection: &Connection,
    timeout: Duration,
    call: impl FnOnce(&str) -> zbus::Result<()>,
) -> Result<Answer, Error> {
    let token = token();
    let sender = connection
        .unique_name()
        .map(|name| name.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    let path = format!("{DESKTOP}/request/{sender}/{token}");
    let request = Proxy::new(connection, BUS, path, "org.freedesktop.portal.Request")?;
    let mut answers = block_on(request.inner().receive_signal("Response"))?;
    call(&token)?;
    // A closed request never answers: whoever waits for it has to stop by itself.
    let answer = block_on(future::or(
        async {
            let message = answers.next().await;
            Some(message.and_then(|m| m.body().deserialize::<(u32, Answer)>().ok()))
        },
        async {
            Timer::after(timeout).await;
            None
        },
    ));
    match answer {
        Some(Some((0, answer))) => Ok(answer),
        Some(Some((1, _))) => Err(Error::Refused(
            "screen sharing was declined on the PC".into(),
        )),
        Some(_) => Err(Error::Refused(
            "the desktop's screen-sharing portal failed".into(),
        )),
        None => {
            let _ = request.call::<_, _, ()>("Close", &());
            Err(Error::Refused(
                "nobody answered the desktop's question to share the screen".into(),
            ))
        }
    }
}
const WRONG_DISPLAY: Error = Error::Selection(
    "The portal did not identify the requested display. Select that monitor, or use one active display.",
);

fn target<'a>(outputs: &'a [Output], requested: Option<&str>) -> Result<&'a Output, Error> {
    let mut candidates = outputs
        .iter()
        .filter(|o| requested.is_none_or(|name| o.name == name));
    let output = candidates.next().ok_or(WRONG_DISPLAY)?;
    if candidates.next().is_some() {
        return Err(WRONG_DISPLAY);
    }
    Ok(output)
}

fn property<T: TryFrom<OwnedValue>>(props: &mut Answer, key: &str) -> Result<Option<T>, Error> {
    props
        .remove(key)
        .map(|v| T::try_from(v).map_err(|_| WRONG_DISPLAY))
        .transpose()
}

fn selected(
    streams: Streams,
    target: &Output,
    outputs: &[Output],
) -> Result<(u32, Option<u64>), Error> {
    let [(node, mut props)]: [_; 1] = streams.try_into().map_err(|_| WRONG_DISPLAY)?;
    let source = property::<u32>(&mut props, "source_type")?;
    let serial = property::<u64>(&mut props, "pipewire-serial")?;
    let mapping = property::<String>(&mut props, "mapping_id")?;
    let position = property::<(i32, i32)>(&mut props, "position")?;
    let size = property::<(i32, i32)>(&mut props, "size")?;
    let origin = |o: &Output| (o.rect.left, o.rect.top);
    let rect = target.rect;
    let logical = (rect.right - rect.left, rect.bottom - rect.top);
    // mapping_id is often opaque. Only an exact connector name identifies a display
    // without a position. Equal resolutions and overlapping origins prove nothing.
    let mapped = mapping
        .as_deref()
        .filter(|name| !name.is_empty() && outputs.iter().any(|o| o.name == *name));
    let unique = position.is_some_and(|p| outputs.iter().filter(|o| origin(o) == p).count() == 1);
    if matches!(node, 0 | u32::MAX)
        || serial == Some(0)
        || source.is_some_and(|kind| kind != 1)
        || mapped.is_some_and(|name| name != target.name)
        || position.is_some_and(|p| p != origin(target))
        || size.is_some_and(|s| s != logical)
        || (outputs.len() > 1 && mapped.is_none() && !unique)
    {
        return Err(WRONG_DISPLAY);
    }
    Ok((node, serial))
}

/// Keep one single-use grant per exact connector in the running host's profile. Never
/// collapse punctuation to a shared filename or load a legacy, unverified grant.
fn permission(options: &Options, name: &str) -> Option<PathBuf> {
    let folder = options.permission.as_deref()?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return None;
    }
    Some(folder.join(format!(".portal-screen-{name}.token")))
}

fn restore(path: &Path) -> Option<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
        || meta.uid() != unsafe { libc::geteuid() }
    {
        return None;
    }
    let mut grant = String::new();
    file.take(4097).read_to_string(&mut grant).ok()?;
    (1..=4096).contains(&grant.len()).then_some(grant)
}

fn keep(path: &Path, grant: &str) {
    // Replace instead of truncating an existing file or following a link. If the profile
    // isn't writable the portal simply asks again next time.
    let temporary = path.with_extension(token());
    if let Ok(mut file) = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        && file
            .write_all(grant.as_bytes())
            .and_then(|_| fs::rename(&temporary, path))
            .is_err()
    {
        let _ = fs::remove_file(temporary);
    }
}

// The portal advertises a mask of modes. Ask for exactly one.
fn cursor_mode(options: &Options, modes: u32) -> u32 {
    if options.metadata() && modes & 4 != 0 {
        4
    } else if options.cursor && modes & 2 != 0 {
        2
    } else {
        1
    }
}

pub(crate) fn open(options: &Options) -> Result<Capture, Error> {
    let connection = Connection::session().map_err(|_| Error::Unsupported)?;
    let portal = Proxy::new(&connection, BUS, DESKTOP, SCREEN_CAST)?;
    let version: u32 = portal
        .get_property("version")
        .map_err(|_| Error::Unsupported)?;
    let layout = || desktop::outputs_generation().map_err(|_| WRONG_DISPLAY);
    let initial = layout()?;
    let output = target(&initial.0, options.output.as_deref())?;
    let answer = request(&connection, Duration::from_secs(10), |token| {
        let options = HashMap::from([
            ("handle_token", Value::from(token)),
            ("session_handle_token", Value::from(token)),
        ]);
        portal
            .call::<_, _, OwnedObjectPath>("CreateSession", &(options,))
            .map(drop)
    })?;
    let handle: String = answer
        .get("session_handle")
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| String::try_from(value).ok())
        .ok_or_else(|| Error::Refused("the portal opened no session".into()))?;
    let session = Session {
        path: OwnedObjectPath::try_from(handle).map_err(|e| Error::Refused(e.to_string()))?,
        connection: connection.clone(),
    };
    let known = permission(options, &output.name).filter(|_| version >= 4);
    let kept = known.as_deref().and_then(restore);
    let modes: u32 = portal.get_property("AvailableCursorModes").unwrap_or(1);
    let pointer = cursor_mode(options, modes);
    request(&connection, Duration::from_secs(10), |token| {
        let mut wanted = HashMap::from([
            ("handle_token", Value::from(token)),
            // Displays, not windows.
            ("types", Value::from(1u32)),
            ("multiple", Value::from(false)),
        ]);
        if modes & pointer != 0 {
            wanted.insert("cursor_mode", Value::from(pointer));
        }
        if known.is_some() {
            // Until the user takes it back.
            wanted.insert("persist_mode", Value::from(2u32));
            if let Some(kept) = kept.as_deref() {
                wanted.insert("restore_token", Value::from(kept));
            }
        }
        portal
            .call::<_, _, OwnedObjectPath>("SelectSources", &(&session.path, wanted))
            .map(drop)
    })?;
    let mut answer = request(&connection, ANSWER, |token| {
        let options = HashMap::from([("handle_token", Value::from(token))]);
        portal
            .call::<_, _, OwnedObjectPath>("Start", &(&session.path, "", options))
            .map(drop)
    })?;
    // A restore token is consumed by Start, even if the answer can no longer be trusted.
    if kept.is_some()
        && let Some(path) = &known
    {
        let _ = fs::remove_file(path);
    }
    let streams = property::<Streams>(&mut answer, "streams")?.ok_or(WRONG_DISPLAY)?;
    let (node, serial) = selected(streams, output, &initial.0)?;
    if layout()? != initial {
        return Err(WRONG_DISPLAY);
    }
    with_grant(known.as_deref(), &mut answer, || {
        let remote: OwnedFd = portal.call(
            "OpenPipeWireRemote",
            &(&session.path, HashMap::<&str, Value<'_>>::new()),
        )?;
        let capture = Capture::from_cast(
            Way::Portal,
            options,
            Cast {
                remote: Some((remote.into(), serial)),
                node,
                metadata: pointer == 4,
                size: None,
                _session: Box::new(session),
            },
        )?;
        if layout()? != initial {
            return Err(WRONG_DISPLAY);
        }
        Ok(capture)
    })
}

// Start consumes the old token. Even a failed first open must leave the
// validated replacement for the retry without DMA-BUF.
fn with_grant<T>(
    known: Option<&Path>,
    answer: &mut Answer,
    open: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    if let Some(path) = known
        && let Some(grant) = property::<String>(answer, "restore_token")?
    {
        keep(path, &grant);
    }
    open()
}

#[test]
fn the_retry_can_use_the_new_grant_after_a_failed_open() {
    let path = std::env::temp_dir().join(token());
    let mut answer = Answer::from([(
        "restore_token".into(),
        Value::from("new").try_to_owned().unwrap(),
    )]);
    let failed = with_grant(Some(&path), &mut answer, || {
        Err::<(), _>(Error::Unsupported)
    });
    assert!(failed.is_err());
    let next = restore(&path);
    fs::remove_file(path).unwrap();
    assert_eq!(next.as_deref(), Some("new"));
}

#[test]
fn the_portal_only_gets_cursor_modes_both_ends_can_use() {
    let mut options = Options {
        cursor: true,
        cursor_metadata: true,
        ..Default::default()
    };
    assert_eq!(
        [7, 3, 1].map(|modes| cursor_mode(&options, modes)),
        [4, 2, 1]
    );
    options.cursor_metadata = false;
    assert_eq!(cursor_mode(&options, 7), 2);
    options.cursor = false;
    assert_eq!(cursor_mode(&options, 7), 1);
}

#[test]
fn a_picker_answer_must_identify_the_display_receiving_input() {
    let output = |name: &str, x| Output {
        name: name.into(),
        rect: desktop::RECT {
            left: x,
            right: x + 1920,
            top: 0,
            bottom: 1080,
        },
        ..Output::default()
    };
    let mut monitors = [output("A", 0), output("B", 1920)];
    let accepts = |outputs: &[Output], values: &[(&str, Value<'_>)]| {
        let props = values
            .iter()
            .map(|(key, value)| ((*key).into(), value.try_to_owned().unwrap()))
            .collect();
        selected(vec![(7, props)], &outputs[0], outputs).is_ok()
    };
    assert!(accepts(&monitors[..1], &[]));
    assert!(!accepts(&monitors, &[("size", (1920, 1080).into())]));
    assert!(!accepts(&monitors, &[("position", (1920, 0).into())]));
    assert!(accepts(&monitors, &[("position", (0, 0).into())]));
    assert!(!accepts(
        &monitors,
        &[("position", (0, 0).into()), ("mapping_id", "B".into())]
    ));
    monitors[1] = output("B", 0);
    assert!(!accepts(&monitors, &[("position", (0, 0).into())]));
    assert!(accepts(&monitors, &[("mapping_id", "A".into())]));
    assert!(!accepts(&monitors[..1], &[("source_type", 2u32.into())]));
}

/// The desktop's end of a connection, whose question nobody answers or `answer` does.
#[cfg(test)]
fn ask(answer: Option<u32>) -> (Result<Answer, Error>, zbus::Connection) {
    use std::os::unix::net::UnixStream;
    use zbus::connection::Builder;

    struct Question;
    #[zbus::interface(name = "org.freedesktop.portal.Request")]
    impl Question {
        fn close(&self) {}
    }
    let (host, desktop) = UnixStream::pair().unwrap();
    let guid = zbus::Guid::generate();
    let desktop = Builder::async_io_unix_stream(desktop).p2p();
    // It answers from the start: zbus asks it for the portal's owner.
    let desktop = desktop.serve_at("/", Question).unwrap();
    // Only the server side of the peer handshake keeps its assigned unique name.
    let host = Builder::async_io_unix_stream(host)
        .server(guid)
        .unwrap()
        .p2p()
        .unique_name(":1.7")
        .unwrap();
    let (host, desktop) = block_on(future::try_zip(host.build(), desktop.build())).unwrap();
    let result = request(&host.into(), Duration::from_millis(100), |token| {
        let path = format!("{DESKTOP}/request/1_7/{token}");
        block_on(desktop.object_server().at(path.as_str(), Question))?;
        let Some(code) = answer else { return Ok(()) };
        let request = "org.freedesktop.portal.Request";
        let body = (code, HashMap::from([("streams", Value::from(1u32))]));
        block_on(desktop.emit_signal(None::<&str>, path, request, "Response", &body))
    });
    (result, desktop)
}

#[test]
fn a_question_nobody_answers_lets_go_of_the_desktop() {
    assert!(ask(Some(0)).0.unwrap().contains_key("streams"));
    assert!(matches!(ask(Some(1)).0, Err(Error::Refused(_))));
    let (result, desktop) = ask(None);
    assert!(matches!(result, Err(Error::Refused(_))));
    // The host's end closes with its last user.
    let closed = future::or(
        async {
            desktop.closed().await;
            true
        },
        async {
            Timer::after(Duration::from_secs(5)).await;
            false
        },
    );
    assert!(block_on(closed), "somebody still waits for the answer");
}
