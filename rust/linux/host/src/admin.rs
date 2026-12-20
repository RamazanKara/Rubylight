//! The admin page: pairs devices, shows who is streaming, and ends what runs. It has its own
//! HTTPS port, and answers only browsers that the owner approved with a code, so it needs no
//! password.

use crate::{
    Host, Shared, apps,
    frames::VIEWERS,
    lock, log,
    pairing::{Pin, may_start_pairing},
    stream::Session,
    tls::{Connection, peer_group},
    video::Figures,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension, Router,
    body::Body,
    extract::{Query, Request, State},
    http::{
        HeaderMap, HeaderValue, Method, StatusCode,
        header::{self, HeaderName},
    },
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use butterpollo_crypto::crypto;
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    net::IpAddr,
    path::PathBuf,
    sync::{Arc, PoisonError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Only the browser itself can set a cookie with this prefix over HTTPS, for this host alone.
pub(crate) const COOKIE: &str = "__Host-rubylight";
/// Every change needs this header. Pages from elsewhere can't send it without this server's
/// consent, which it never gives.
pub(crate) const FROM_PAGE: HeaderName = HeaderName::from_static("x-rubylight");
/// How long a browser's code waits to be approved.
const EXPIRY: Duration = Duration::from_secs(600);
/// Codes one address may have waiting at once.
pub(crate) const PER_PEER: usize = 2;
/// Codes that may wait at once.
pub(crate) const WAITING: usize = 16;
/// Browsers that may be approved at once.
const BROWSERS: usize = 32;
/// The longest a browser keeps a cookie.
const COOKIE_SECONDS: u32 = 400 * 24 * 60 * 60;
/// All that a refused request is told.
pub(crate) const REFUSED: &str =
    "This page opens only from the home network or the private network.";
const BODY_BYTES: usize = 1024;
const BODY_TIMEOUT: Duration = Duration::from_secs(10);

/// The six digits a browser shows until the owner approves it.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "String")]
pub(crate) struct Code(u32);

impl Code {
    const COUNT: u32 = 1_000_000;

    pub(crate) fn parse(text: &str) -> Option<Self> {
        (text.len() == 6 && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse().ok().map(Self))
            .flatten()
    }
}

impl TryFrom<String> for Code {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or("not a code")
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:06}", self.0)
    }
}

/// A browser that may use the page. Its token is kept only as a hash.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Browser {
    id: String,
    token: String,
    kind: String,
    /// Seconds since 1970.
    added: u64,
}

struct Asking {
    code: Code,
    token: [u8; 32],
    kind: &'static str,
    peer: IpAddr,
    created: Instant,
}

/// Who sends a request, by its cookie.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Who {
    Approved { id: String },
    Waiting(Code),
    Unknown,
}

/// The approved browsers, and those that wait for it.
pub(crate) struct Desk {
    path: PathBuf,
    browsers: Vec<Browser>,
    asking: Vec<Asking>,
}

impl Desk {
    pub(crate) fn open(path: PathBuf) -> Result<Self> {
        let browsers = match std::fs::read(&path) {
            Ok(saved) => serde_json::from_slice(&saved)
                .with_context(|| format!("{} is damaged", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            path,
            browsers,
            asking: Vec::new(),
        })
    }

    pub(crate) fn who(&self, token: &str) -> Who {
        let token = crypto::hash(token.as_bytes());
        if let Some(browser) = self
            .browsers
            .iter()
            .find(|browser| crypto::digest_matches(&token, &browser.token))
        {
            return Who::Approved {
                id: browser.id.clone(),
            };
        }
        self.asking
            .iter()
            .find(|asking| {
                asking.created.elapsed() < EXPIRY && crypto::equal(&asking.token, &token)
            })
            .map_or(Who::Unknown, |asking| Who::Waiting(asking.code))
    }

    /// Gives a new browser its secret token and the code to approve it with.
    pub(crate) fn ask(&mut self, peer: IpAddr, kind: &'static str) -> Result<(String, Code)> {
        self.asking
            .retain(|asking| asking.created.elapsed() < EXPIRY);
        let peer = peer_group(peer);
        let from_peer = self.asking.iter().filter(|a| a.peer == peer).count();
        ensure!(
            from_peer < PER_PEER && self.asking.len() < WAITING,
            "Too many codes are waiting. Try again in ten minutes."
        );
        let code = loop {
            let code = Code(u32::from_le_bytes(crypto::random()) % Code::COUNT);
            if self.asking.iter().all(|asking| asking.code != code) {
                break code;
            }
        };
        let token = hex::encode(crypto::random::<32>());
        self.asking.push(Asking {
            code,
            token: crypto::hash(token.as_bytes()),
            kind,
            peer,
            created: Instant::now(),
        });
        Ok((token, code))
    }

    /// Approves the browser that shows `code`, and says what it is. `None` when none does.
    pub(crate) fn approve(&mut self, code: Code) -> Result<Option<&'static str>> {
        let Some(place) = self
            .asking
            .iter()
            .position(|asking| asking.code == code && asking.created.elapsed() < EXPIRY)
        else {
            return Ok(None);
        };
        ensure!(
            self.browsers.len() < BROWSERS,
            "Too many browsers are approved; remove one first"
        );
        let asking = self.asking.swap_remove(place);
        let mut browsers = self.browsers.clone();
        browsers.push(Browser {
            id: uuid::Uuid::new_v4().to_string(),
            token: hex::encode(asking.token),
            kind: asking.kind.to_owned(),
            added: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        });
        self.save(browsers)?;
        Ok(Some(asking.kind))
    }

    fn forget(&mut self, id: &str) -> Result<()> {
        let mut browsers = self.browsers.clone();
        browsers.retain(|browser| browser.id != id);
        self.save(browsers)
    }

    fn save(&mut self, browsers: Vec<Browser>) -> Result<()> {
        butterpollo_session::state::write_json(&self.path, &browsers)
            .context("could not save the approved browsers")?;
        self.browsers = browsers;
        Ok(())
    }
}

/// What the page can ask for.
#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    /// Types a device's PIN.
    Pin {
        number: u64,
        pin: Pin,
    },
    Unpair {
        device: String,
    },
    Disconnect {
        device: String,
    },
    /// Ends the app and every stream.
    Close {},
    /// Approves another browser.
    Approve {
        code: Code,
    },
    Forget {
        browser: String,
    },
}

#[derive(Serialize)]
struct Page {
    name: String,
    app: Option<Running>,
    streams: Vec<Stream>,
    places: usize,
    waiting: Vec<Waiting>,
    devices: Vec<Device>,
    browsers: Vec<Approved>,
    log: Vec<String>,
}

#[derive(Serialize)]
struct Running {
    id: u32,
    title: String,
    width: u32,
    height: u32,
    fps: u32,
}

#[derive(Serialize)]
struct Stream {
    device: String,
    name: String,
    address: IpAddr,
    up_s: u64,
    picture: Option<Sent>,
    figures: Option<Figures>,
    /// Figures that stop getting newer are of a stream that stopped.
    figures_age_s: Option<u64>,
}

#[derive(Serialize)]
struct Sent {
    width: u32,
    height: u32,
    fps: f64,
    codec: &'static str,
    /// What the client asked for.
    kbps: u32,
}

#[derive(Serialize)]
pub(crate) struct Waiting {
    pub(crate) number: u64,
    pub(crate) name: String,
    pub(crate) address: IpAddr,
}

#[derive(Serialize)]
struct Device {
    id: String,
    name: String,
}

#[derive(Serialize)]
struct Approved {
    id: String,
    kind: String,
    added: u64,
    this: bool,
}

#[derive(Serialize)]
struct Game {
    id: u32,
    title: String,
    cover: bool,
}

impl Host {
    fn page(&self, browser: &str) -> Page {
        let app = self.current().map(|app| Running {
            id: app.entry.id,
            title: app.entry.title.clone(),
            width: app.mode.width,
            height: app.mode.height,
            fps: app.mode.fps,
        });
        let devices: Vec<_> = self
            .paired
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clients
            .iter()
            .map(|client| Device {
                id: client.uuid.clone(),
                name: client.name.clone(),
            })
            .collect();
        let sessions = lock(&self.stream).sessions.clone();
        let streams = sessions
            .iter()
            .flatten()
            .filter(|session| session.alive())
            .map(|session| {
                let figures = *lock(&session.figures);
                Stream {
                    device: session.device.clone(),
                    address: session.peer,
                    up_s: session.created.elapsed().as_secs(),
                    name: devices
                        .iter()
                        .find(|device| device.id == session.device)
                        .map_or_else(|| "Unknown device".to_owned(), |device| device.name.clone()),
                    picture: lock(&session.negotiated).as_ref().map(|stream| Sent {
                        width: stream.width,
                        height: stream.height,
                        fps: f64::from(stream.fps_millihz()) / 1000.,
                        codec: if stream.codec == 1 { "HEVC" } else { "H.264" },
                        kbps: stream.bitrate_kbps,
                    }),
                    figures,
                    figures_age_s: figures.map(|figures| figures.taken.elapsed().as_secs()),
                }
            })
            .collect();
        let browsers = lock(&self.admin)
            .browsers
            .iter()
            .map(|approved| Approved {
                id: approved.id.clone(),
                kind: approved.kind.clone(),
                added: approved.added,
                this: approved.id == browser,
            })
            .collect();
        Page {
            name: self.name.clone(),
            app,
            streams,
            places: VIEWERS,
            waiting: lock(&self.pins).waiting(),
            devices,
            browsers,
            log: log::recent(),
        }
    }

    /// Ends the stream of `device`, if it has one. Call with `launching` locked.
    fn disconnect(&self, device: &str) -> bool {
        let session: Option<Arc<Session>> = lock(&self.stream)
            .sessions
            .iter_mut()
            .find_map(|place| place.take_if(|session| session.device == device));
        let streamed = session.as_ref().is_some_and(|session| session.alive());
        if let Some(session) = session {
            session.end();
        }
        streamed
    }

    /// Does what the page asks for and says how it went.
    fn act(&self, action: Action) -> Result<String, Refusal> {
        let not_saved = |error: anyhow::Error| {
            tracing::error!("{error:#}");
            Refusal::Failed(error.to_string())
        };
        match action {
            Action::Pin { number, pin } => {
                if lock(&self.pins).answer(number, pin) {
                    Ok("PIN sent. The device shows whether it was right.".to_owned())
                } else {
                    Err(Refusal::gone("That request is over. Tap pair again."))
                }
            }
            Action::Unpair { device } => {
                let _one_at_a_time = lock(&self.launching);
                self.paired
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&self.paired_path, &device)
                    .map_err(not_saved)?;
                self.disconnect(&device);
                tracing::info!("a device was unpaired on the admin page");
                Ok("Device removed.".to_owned())
            }
            Action::Disconnect { device } => {
                let _one_at_a_time = lock(&self.launching);
                if self.disconnect(&device) {
                    Ok("Stream ended. The game keeps running.".to_owned())
                } else {
                    Err(Refusal::gone("That device is not streaming."))
                }
            }
            Action::Close {} => {
                let _one_at_a_time = lock(&self.launching);
                if self.current().is_none() {
                    return Err(Refusal::gone("Nothing is running."));
                }
                tracing::info!("the app is closed from the admin page");
                self.end();
                Ok("Game closed.".to_owned())
            }
            Action::Approve { code } => match lock(&self.admin).approve(code) {
                Ok(Some(kind)) => Ok(format!("{kind} approved.")),
                Ok(None) => Err(Refusal::gone("No browser shows that code.")),
                Err(error) => Err(not_saved(error)),
            },
            Action::Forget { browser } => {
                lock(&self.admin).forget(&browser).map_err(not_saved)?;
                Ok("Browser removed.".to_owned())
            }
        }
    }
}

enum Refusal {
    Gone(String),
    Failed(String),
}

impl Refusal {
    fn gone(message: &str) -> Self {
        Self::Gone(message.to_owned())
    }
}

/// What kind of device a browser runs on, which is all that is kept of its description.
fn kind(headers: &HeaderMap) -> &'static str {
    let agent = headers
        .get(header::USER_AGENT)
        .and_then(|agent| agent.to_str().ok())
        .unwrap_or_default();
    [
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android device"),
        ("Windows", "Windows PC"),
        ("Macintosh", "Mac"),
        ("Linux", "Linux PC"),
    ]
    .into_iter()
    .find(|(word, _)| agent.contains(word))
    .map_or("Browser", |(_, kind)| kind)
}

fn token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|cookies| cookies.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .find_map(|cookie| {
            let (name, value) = cookie.trim().split_once('=')?;
            (name == COOKIE).then_some(value)
        })
}

fn json(status: StatusCode, value: &impl Serialize) -> Response {
    match serde_json::to_string(value) {
        Ok(text) => (status, [(header::CONTENT_TYPE, "application/json")], text).into_response(),
        Err(error) => {
            tracing::error!("an answer could not be written: {error}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn message(status: StatusCode, message: &str) -> Response {
    json(status, &serde_json::json!({ "message": message }))
}

/// Runs what may wait for a disk or another thread off the network threads.
async fn work<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work)
        .await
        .inspect_err(|error| tracing::error!("the admin page failed: {error}"))
        .ok()
}

fn failed() -> Response {
    message(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong.")
}

/// The approved browser that sent a request.
#[derive(Clone)]
struct Approval(String);

/// Lets only approved browsers through.
async fn approved(State(host): State<Shared>, mut request: Request, next: Next) -> Response {
    let who = token(request.headers()).map_or(Who::Unknown, |token| lock(&host.admin).who(token));
    let code = match who {
        Who::Approved { id } => {
            request.extensions_mut().insert(Approval(id));
            return next.run(request).await;
        }
        Who::Waiting(code) => Some(code.to_string()),
        Who::Unknown => None,
    };
    json(
        StatusCode::UNAUTHORIZED,
        &serde_json::json!({ "code": code }),
    )
}

/// What holds for every request: only near addresses, no changes asked for by other pages, and
/// replies that other pages can't use.
async fn guard(request: Request, next: Next) -> Response {
    let near = request
        .extensions()
        .get::<Connection>()
        .is_some_and(|c| may_start_pairing(c.peer.ip(), c.local.ip()));
    let reads = request.method() == Method::GET || request.method() == Method::HEAD;
    let mut reply = if near && (reads || request.headers().contains_key(FROM_PAGE)) {
        next.run(request).await
    } else {
        message(StatusCode::FORBIDDEN, REFUSED)
    };
    let headers = reply.headers_mut();
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
             connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            "same-origin",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    reply
}

/// Gives a browser the code it must be approved with, keeping one that still waits.
async fn ask(
    State(host): State<Shared>,
    Extension(connection): Extension<Connection>,
    headers: HeaderMap,
) -> Response {
    let mut admin = lock(&host.admin);
    match token(&headers).map_or(Who::Unknown, |token| admin.who(token)) {
        Who::Approved { .. } => return json(StatusCode::OK, &serde_json::json!({ "code": null })),
        Who::Waiting(code) => {
            return json(
                StatusCode::OK,
                &serde_json::json!({ "code": code.to_string() }),
            );
        }
        Who::Unknown => {}
    }
    let kind = kind(&headers);
    let asked = admin.ask(connection.peer.ip(), kind);
    drop(admin);
    match asked {
        Ok((token, code)) => {
            println!(
                "{kind} at {} asks for the admin page. Type the code it shows to approve it.",
                connection.peer.ip()
            );
            let cookie = format!(
                "{COOKIE}={token}; Max-Age={COOKIE_SECONDS}; Path=/; Secure; HttpOnly; SameSite=Strict"
            );
            let reply = json(
                StatusCode::OK,
                &serde_json::json!({ "code": code.to_string() }),
            );
            ([(header::SET_COOKIE, cookie)], reply).into_response()
        }
        Err(error) => message(StatusCode::TOO_MANY_REQUESTS, &error.to_string()),
    }
}

async fn state(
    State(host): State<Shared>,
    Extension(Approval(browser)): Extension<Approval>,
) -> Response {
    work(move || host.page(&browser))
        .await
        .map_or_else(failed, |page| json(StatusCode::OK, &page))
}

async fn games(State(host): State<Shared>) -> Response {
    let games = work(move || {
        host.entries()
            .iter()
            .map(|entry| Game {
                id: entry.id,
                title: entry.title.clone(),
                cover: entry.cover.is_some(),
            })
            .collect::<Vec<_>>()
    });
    games
        .await
        .map_or_else(failed, |games| json(StatusCode::OK, &games))
}

async fn cover(State(host): State<Shared>, Query(asset): Query<apps::Asset>) -> Response {
    let mut reply = apps::cover(host, asset).await;
    if reply.status().is_success() {
        reply.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=86400"),
        );
    }
    reply
}

async fn act(State(host): State<Shared>, body: Body) -> Response {
    let body = tokio::time::timeout(BODY_TIMEOUT, axum::body::to_bytes(body, BODY_BYTES)).await;
    let action = match body {
        Ok(Ok(body)) => serde_json::from_slice::<Action>(&body).ok(),
        _ => None,
    };
    // What was sent may hold a PIN, so it is not repeated.
    let Some(action) = action else {
        return message(StatusCode::BAD_REQUEST, "Check what you typed.");
    };
    match work(move || host.act(action)).await {
        Some(Ok(done)) => message(StatusCode::OK, &done),
        Some(Err(Refusal::Gone(why))) => message(StatusCode::CONFLICT, &why),
        Some(Err(Refusal::Failed(why))) => message(StatusCode::INTERNAL_SERVER_ERROR, &why),
        None => failed(),
    }
}

/// One of the page's own files, the same for everybody.
fn file(kind: &'static str, text: &'static str) -> axum::routing::MethodRouter<Shared> {
    get(move || async move { ([(header::CONTENT_TYPE, kind)], text) })
}

pub(crate) fn router(host: Shared) -> Router {
    // Only what is added before the layer needs an approved browser.
    Router::new()
        .route("/api/state", get(state))
        .route("/api/games", get(games))
        .route("/api/cover", get(cover))
        .route("/api/do", post(act))
        .route_layer(middleware::from_fn_with_state(host.clone(), approved))
        .route("/api/ask", post(ask))
        .route(
            "/",
            file("text/html; charset=utf-8", include_str!("admin/page.html")),
        )
        .route(
            "/page.css",
            file("text/css; charset=utf-8", include_str!("admin/page.css")),
        )
        .route(
            "/page.js",
            file(
                "text/javascript; charset=utf-8",
                include_str!("admin/page.js"),
            ),
        )
        .layer(middleware::from_fn(guard))
        .with_state(host)
}
