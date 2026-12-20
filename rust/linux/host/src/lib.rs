//! The Linux streaming test server: state shared by the request handlers, the routes, and startup.
//!
//! Adapted on 2026-12-19 from Rubylight's Windows host (`rust/host/stream`), by RamazanKara
//! <https://github.com/RamazanKara/Rubylight>, GPL-3.0-only. Each module names its source.
#![cfg(target_os = "linux")]

mod admin;
mod app;
mod apps;
mod audio;
mod awake;
mod capture;
mod config;
mod control;
mod cover;
mod discovery;
mod ei;
mod frames;
mod input;
mod keys;
mod launch;
mod library;
mod log;
mod media;
mod nvenc;
mod pace;
mod pad;
mod pairing;
mod priority;
mod rtsp;
mod scale;
mod serverinfo;
mod stream;
#[cfg(test)]
mod tests;
mod tls;
mod video;
mod xml;

use anyhow::{Context, Result};
use axum::{Router, routing::get};
use butterpollo_crypto::{crypto::Identity, pairing::Pairings};
use butterpollo_session::state::{Client, PairedState};
use config::{Command, DataFolder, Options};
use std::{
    net::SocketAddr,
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock},
    time::{Duration, Instant},
};
use tokio::task::JoinSet;

/// What the request handlers share.
struct Host {
    name: String,
    /// Whose games are listed.
    home: PathBuf,
    /// What can be started, as last read from disk, and when.
    library: Mutex<Option<(Instant, Arc<[app::Entry]>)>>,
    http_port: u16,
    https_port: u16,
    ports: [stream::Ports; frames::VIEWERS],
    rtsp_port: u16,
    identity: Identity,
    paired: RwLock<PairedState>,
    /// The browsers that may use the admin page.
    admin: Mutex<admin::Desk>,
    paired_path: PathBuf,
    /// Locked before `pairings` wherever both are held.
    pins: Mutex<pairing::PinDesk>,
    pairings: Mutex<Pairings>,
    /// Held while an app or a session starts or ends, before `stream`.
    launching: Mutex<()>,
    stream: Mutex<stream::State>,
}
type Shared = Arc<Host>;

/// How old the list of games may be when it is shown.
const LIBRARY_AGE: Duration = Duration::from_secs(10);

impl Host {
    /// Opens the identity and paired devices kept in `folder`, creating them the first time.
    fn open(folder: &DataFolder, name: String, http_port: u16, https_port: u16) -> Result<Self> {
        let identity = Identity::load(&folder.file("cert.pem"), &folder.file("key.pem"))
            .context("could not open this server's identity")?;
        let paired_path = folder.file("paired.json");
        let paired =
            PairedState::load(&paired_path).context("could not open the paired devices")?;
        // Keeps a new server ID, so a restart is still the same server to a client.
        paired
            .save(&paired_path)
            .context("could not save the paired devices")?;
        Ok(Self {
            name,
            home: std::env::home_dir().context("no home folder is set")?,
            library: Mutex::default(),
            http_port,
            https_port,
            ports: stream::Ports::after(http_port).context("the HTTP port is too high")?,
            rtsp_port: stream::rtsp_port(http_port).context("the HTTP port is too high")?,
            identity,
            paired: RwLock::new(paired),
            admin: Mutex::new(admin::Desk::open(folder.file("browsers.json"))?),
            paired_path,
            pins: Mutex::default(),
            pairings: Mutex::default(),
            launching: Mutex::default(),
            stream: Mutex::default(),
        })
    }

    /// What can be started, read from disk again only after a few seconds. A client asks for the
    /// cover of every game at once; those wait here for one reading instead of each doing it.
    fn entries(&self) -> Arc<[app::Entry]> {
        let mut library = lock(&self.library);
        if let Some((read, entries)) = &*library
            && read.elapsed() < LIBRARY_AGE
        {
            return entries.clone();
        }
        let entries: Arc<[_]> = app::entries(&self.home).into();
        *library = Some((Instant::now(), entries.clone()));
        entries
    }

    /// The paired device on this connection: TLS proved it holds the key of a certificate
    /// that exactly matches a saved one.
    fn device(&self, connection: &tls::Connection) -> Option<Client> {
        let certificate = connection.certificate.as_deref()?;
        self.paired
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .client_by_certificate(certificate)
            .cloned()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The routes of one listener. What needs a paired device is only on HTTPS.
fn router(host: Shared, https: bool) -> Router {
    let mut router = Router::new()
        .route("/serverinfo", get(serverinfo::serverinfo))
        .route("/pair", get(pairing::pair))
        .route("/unpair", get(pairing::unpair));
    if https {
        router = router
            .route("/applist", get(apps::applist))
            .route("/appasset", get(apps::appasset))
            .route("/launch", get(launch::launch))
            .route("/resume", get(launch::resume))
            .route("/cancel", get(launch::cancel));
    }
    router.with_state(host)
}

/// Runs the server with this process's arguments until it is told to stop.
pub fn main() -> ExitCode {
    let options = match config::parse(std::env::args_os().skip(1)) {
        Ok(Command::Run(options)) => options,
        Ok(Command::Help) => {
            print!("{}", config::HELP);
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error:#}\n\n{}", config::HELP);
            return ExitCode::from(2);
        }
    };
    log::start();
    match run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("rubylight-linux stopped: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: Options) -> Result<()> {
    priority::configure(options.thread_priority);
    app::warn_orphans();
    let folder = DataFolder::open(&options.data_dir)?;
    let host = Arc::new(Host::open(
        &folder,
        options.name,
        options.http_port.get(),
        options.https_port.get(),
    )?);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let mut stop = config::StopSignals::new()?;
        let acceptor = tls::acceptor(&host.identity)?;
        let mut serving = JoinSet::new();
        for address in std::iter::once(options.bind).chain(options.also.iter().copied()) {
            let http = tls::listen(address, host.http_port).await?;
            let https = tls::listen(address, host.https_port).await?;
            let rtsp = tls::listen(address, host.rtsp_port).await?;
            serving.spawn(tls::serve(http, router(host.clone(), false), None));
            let secure = router(host.clone(), true);
            serving.spawn(tls::serve(https, secure, Some(acceptor.clone())));
            serving.spawn(rtsp::serve(rtsp, host.clone()));
        }
        let admin = tls::listen(options.bind, options.admin_port.get()).await?;
        let admin_acceptor = tls::admin_acceptor(&folder)?;
        let announcement = if options.announce {
            Some(discovery::Announcement::start(
                &host.name,
                options.bind,
                host.http_port,
            )?)
        } else {
            None
        };
        println!(
            "\"{}\" is ready on {}, HTTP port {}, HTTPS port {}.",
            host.name, options.bind, host.http_port, host.https_port
        );
        for address in &options.also {
            println!("It is also ready on {address}.");
        }
        println!("Pair from Nightjar, then type the request number and Nightjar's PIN here.");
        println!(
            "The admin page is https://{}/. Type the code it shows here.",
            SocketAddr::new(options.bind, options.admin_port.get())
        );
        config::read_input(host.clone())?;
        let admin_page = admin::router(host.clone());
        serving.spawn(tls::serve(admin, admin_page, Some(admin_acceptor)));
        tokio::select! {
            // They serve for good, so one that ended has failed.
            _ = serving.join_next() => tracing::error!("a listener failed; stopping"),
            () = stop.wait() => {}
        }
        // Nothing new may start while the app ends.
        serving.shutdown().await;
        // Ends the app too, or it would go on without anybody seeing it.
        tokio::task::spawn_blocking(move || host.end()).await?;
        if let Some(announcement) = announcement {
            announcement.stop();
        }
        println!("Stopped.");
        Ok(())
    })
}
