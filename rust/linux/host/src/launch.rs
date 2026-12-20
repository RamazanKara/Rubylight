//! `/launch`, `/resume` and `/cancel`: start an app and a session, come back to it, end it.
//!
//! Adapted on 2026-12-19 from `rust/host/stream/src/nvhttp/launch.rs` of Rubylight, by
//! RamazanKara <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only.

use crate::{
    Host, Shared,
    app::{self, App, Mode, SharedApp},
    audio::Speakers,
    frames::VIEWERS,
    lock,
    stream::{Session, State},
    tls::{Connection, peer_group},
    xml::{self, Status},
};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension,
    extract::{Query, State as Shares},
    response::Response,
};
use butterpollo_session::state::{Client, PLAY_DEVICE_PERMISSION};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, PoisonError},
};

type Fields = HashMap<String, String>;

/// What every session needs from the client.
#[derive(Debug)]
pub(crate) struct Keys {
    key: [u8; 16],
    key_id: u32,
}

#[derive(Debug)]
pub(crate) struct Launch {
    pub(crate) app: u32,
    pub(crate) mode: Mode,
    pub(crate) speakers: Speakers,
}

fn field<'a>(fields: &'a Fields, name: &'static str) -> Result<&'a str> {
    Ok(fields
        .get(name)
        .with_context(|| format!("{name} is missing"))?)
}

impl Keys {
    pub(crate) fn parse(fields: &Fields) -> Result<Self> {
        let mut key = [0; 16];
        hex::decode_to_slice(field(fields, "rikey")?, &mut key)
            .ok()
            .context("rikey is not a key")?;
        // Clients write the same 32 bits with or without a sign.
        let key_id: i64 = field(fields, "rikeyid")?.parse().context("rikeyid")?;
        let key_id = u32::try_from(key_id)
            .or_else(|_| i32::try_from(key_id).map(i32::cast_unsigned))
            .context("rikeyid")?;
        let version: u32 = fields.get("corever").map_or(Ok(0), |text| text.parse())?;
        ensure!(
            version >= 1,
            "this client can't encrypt its requests; update it"
        );
        Ok(Self { key, key_id })
    }
}

impl Launch {
    pub(crate) fn parse(fields: &Fields) -> Result<Self> {
        let mut mode = field(fields, "mode")?.split('x').map(str::parse::<u32>);
        let mut number = || mode.next().context("incomplete mode")?.context("mode");
        let (width, height, rate) = (number()?, number()?, number()?);
        // A rate that is not whole comes in thousandths.
        let fps = if rate >= 1000 {
            rate.saturating_add(500) / 1000
        } else {
            rate
        };
        ensure!(
            (320..=7680).contains(&width)
                && (200..=4320).contains(&height)
                && width.is_multiple_of(2)
                && height.is_multiple_of(2)
                && (1..=240).contains(&fps),
            "{width}x{height} at {fps} frames a second is not available"
        );
        let speakers = match fields.get("surroundAudioInfo") {
            Some(info) => info.parse::<u32>().context("surroundAudioInfo")? & 0xffff,
            None => 2,
        };
        Ok(Self {
            app: field(fields, "appid")?.parse().context("appid")?,
            mode: Mode { width, height, fps },
            speakers: Speakers::from_count(speakers)
                .with_context(|| format!("{speakers} sound channels are not available"))?,
        })
    }
}

/// Why a request was refused, as the client shows it.
pub(crate) struct Refusal {
    status: Status,
    message: String,
}

impl Refusal {
    fn busy(message: &str) -> Self {
        Self {
            status: Status::Unavailable,
            message: message.to_owned(),
        }
    }
}

fn invalid(error: anyhow::Error) -> Refusal {
    Refusal {
        status: Status::BadRequest,
        message: format!("{error:#}"),
    }
}

fn failed(error: anyhow::Error) -> Refusal {
    tracing::error!("{error:#}");
    Refusal {
        status: Status::Internal,
        message: format!("{error:#}"),
    }
}

type Sessions = [Option<Arc<Session>>; VIEWERS];

/// Takes what no longer runs out of `state`, to be dropped once it is unlocked.
pub(crate) fn clear(state: &mut State) -> Option<(SharedApp, Sessions)> {
    let app = state.app.take_if(|app| !app.runs())?;
    Some((app, std::mem::take(&mut state.sessions)))
}

/// Ends them together, as each takes a moment.
fn end_all(sessions: Sessions) {
    std::thread::scope(|scope| {
        for session in sessions.iter().flatten() {
            scope.spawn(|| session.end());
        }
    });
}

impl Host {
    /// The app that runs, if any.
    pub(crate) fn current(&self) -> Option<SharedApp> {
        let mut state = lock(&self.stream);
        if let Some((app, sessions)) = clear(&mut state) {
            // Ending takes a moment.
            state.ending = Some(std::thread::spawn(move || {
                end_all(sessions);
                drop(app);
            }));
        }
        state.app.clone()
    }

    /// Ends the sessions and the app.
    pub(crate) fn end(&self) {
        let sessions = std::mem::take(&mut lock(&self.stream).sessions);
        end_all(sessions);
        let app = lock(&self.stream).app.take();
        drop(app);
    }

    fn launch(
        &self,
        device: &Client,
        connection: &Connection,
        fields: &Fields,
        resume: bool,
    ) -> Result<String, Refusal> {
        let keys = Keys::parse(fields).map_err(invalid)?;
        let _one_at_a_time = lock(&self.launching);
        // It may have been unpaired while it waited.
        let paired = self
            .paired
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clients
            .iter()
            .any(|client| client.uuid == device.uuid);
        if !paired {
            return Err(Refusal {
                status: Status::Unauthorized,
                message: "This device is not paired".to_owned(),
            });
        }
        let current = self.current();
        // The last app's sessions must have freed their ports.
        let ending = lock(&self.stream).ending.take();
        if ending.is_some_and(|ending| ending.join().is_err()) {
            tracing::error!("the last app did not end cleanly");
        }
        let started = current.is_none();
        let app = match (current, resume) {
            // Other devices go on showing it.
            (Some(app), true) => app,
            (None, true) => return Err(Refusal::busy("Nothing is running")),
            (Some(_), false) => return Err(Refusal::busy("An app is already running")),
            (None, false) => {
                let launch = Launch::parse(fields).map_err(invalid)?;
                let entry = app::entries(&self.home)
                    .into_iter()
                    .find(|entry| entry.id == launch.app)
                    .context("there is no such app")
                    .map_err(invalid)?;
                let app = App::start(entry, launch.mode, launch.speakers).map_err(failed)?;
                let app = Arc::new(app);
                lock(&self.stream).app = Some(app.clone());
                app
            }
        };
        let place = lock(&self.stream)
            .place(&device.uuid)
            .ok_or_else(|| Refusal::busy("Too many devices show this app"))?;
        let ports = *self
            .ports
            .get(place)
            .context("unknown place")
            .map_err(failed)?;
        // Frees the ports for the new session.
        let last = lock(&self.stream)
            .sessions
            .get_mut(place)
            .and_then(Option::take);
        if let Some(last) = last {
            last.end();
        }
        let session = Session::new(
            (keys.key, keys.key_id),
            peer_group(connection.peer.ip()),
            app,
            device.uuid.clone(),
            connection.local.ip().to_canonical(),
            ports,
        )
        .map_err(|error| {
            if started {
                // Nobody would see it.
                let app = lock(&self.stream).app.take();
                drop(app);
            }
            failed(error)
        })?;
        if let Some(place) = lock(&self.stream).sessions.get_mut(place) {
            *place = Some(Arc::new(session));
        }
        let address = SocketAddr::new(connection.local.ip().to_canonical(), self.rtsp_port);
        Ok(format!("rtspenc://{address}"))
    }
}

/// The paired device that asks, if it may play.
fn player(host: &Host, connection: &Connection) -> Result<Client, Refusal> {
    let refused = |message: &str| Refusal {
        status: Status::Unauthorized,
        message: message.to_owned(),
    };
    let device = host
        .device(connection)
        .ok_or_else(|| refused("This device is not paired"))?;
    if device.perm & PLAY_DEVICE_PERMISSION == PLAY_DEVICE_PERMISSION {
        Ok(device)
    } else {
        Err(refused("This device may not play; pair it again"))
    }
}

fn refuse(refusal: &Refusal) -> Response {
    xml::reply(refusal.status, &refusal.message, &[])
}

async fn start(host: Shared, connection: Connection, fields: Fields, resume: bool) -> Response {
    let device = match player(&host, &connection) {
        Ok(device) => device,
        Err(refusal) => return refuse(&refusal),
    };
    let started =
        tokio::task::spawn_blocking(move || host.launch(&device, &connection, &fields, resume));
    match started.await {
        Ok(Ok(url)) => {
            let done = if resume { "resume" } else { "gamesession" };
            xml::reply(Status::Ok, "OK", &[(done, "1"), ("sessionUrl0", &url)])
        }
        Ok(Err(refusal)) => refuse(&refusal),
        Err(_) => xml::reply(Status::Internal, "Starting failed unexpectedly", &[]),
    }
}

pub(crate) async fn launch(
    Shares(host): Shares<Shared>,
    Extension(connection): Extension<Connection>,
    Query(fields): Query<Fields>,
) -> Response {
    start(host, connection, fields, false).await
}

pub(crate) async fn resume(
    Shares(host): Shares<Shared>,
    Extension(connection): Extension<Connection>,
    Query(fields): Query<Fields>,
) -> Response {
    start(host, connection, fields, true).await
}

pub(crate) async fn cancel(
    Shares(host): Shares<Shared>,
    Extension(connection): Extension<Connection>,
) -> Response {
    let device = match player(&host, &connection) {
        Ok(device) => device,
        Err(refusal) => return refuse(&refusal),
    };
    let ended = tokio::task::spawn_blocking(move || {
        let _one_at_a_time = lock(&host.launching);
        let sessions = lock(&host.stream).sessions.clone();
        let mut others = sessions
            .iter()
            .flatten()
            .filter(|session| session.device != device.uuid);
        if others.any(|session| session.alive()) {
            return Err(Refusal::busy("Another device is playing"));
        }
        host.end();
        Ok(())
    });
    match ended.await {
        Ok(Ok(())) => xml::reply(Status::Ok, "OK", &[("cancel", "1")]),
        Ok(Err(refusal)) => refuse(&refusal),
        Err(_) => xml::reply(Status::Internal, "Ending failed unexpectedly", &[]),
    }
}
