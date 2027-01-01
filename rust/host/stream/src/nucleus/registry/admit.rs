//! Nucleus Co-op and background-stream session admission.

use super::super::*;
use super::{Entry, Registry, stop};

/// A console request has no device, launch id or controller. Resolve its
/// saved entry against the same fresh catalog used for admission.
enum Source<'a> {
    Device(&'a Admission<'a>),
    Console { host: &'a Shared, uuid: &'a str },
}

/// Start the copies without creating a stream, taking a seat or preparing
/// the PC's displays. The console follows startup on Home like any launch.
pub fn start_on_pc(h: &Shared, uuid: &str) -> Result<u32, Refusal> {
    let _turn = h
        .launch_transition
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if h.stop.load(std::sync::atomic::Ordering::Acquire) {
        return Err(Refusal::unavailable(
            "The host is stopping. Try again after it restarts.",
        ));
    }
    if crate::updater::installing(h) {
        return Err(Refusal::busy("Rubylight is installing an update"));
    }
    crate::launch::steps::card_answers(h, butterpollo_session::session::Role::Stream)
        .map_err(|error| Refusal::unavailable(format!("{error:#}")))?;
    crate::launch::check_streaming_session(h, "coop_start")
        .map_err(|error| Refusal::unavailable(format!("{error:#}")))?;
    // A previous host may have left this game running with its settings
    // swapped in. The console must offer to quit it before starting copies.
    crate::game_settings::adopt(h);
    let config = h
        .config
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    h.nucleus
        .admit_session(&config, Source::Console { host: h, uuid })
        .map(|(session, _)| session)
}

fn console_entry(host: &Shared, uuid: &str, catalog: &Catalog) -> Result<CoopApp, Refusal> {
    let apps = host
        .apps
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let entry = apps::available(catalog, &apps)
        .into_iter()
        .find(|coop| {
            coop.app.extra.get("uuid").and_then(Value::as_str) == Some(uuid)
                && starts_exe(&coop.app)
                && !starts_launcher(&coop.app)
        })
        .ok_or_else(|| {
            Refusal::not_found(
                "This co-op entry is unavailable. Check the game’s handler and save the game.",
            )
        })?;
    if crate::process::split_games::check_app(&entry.app)
        .map_err(|error| Refusal::unavailable(format!("{error:#}")))?
        .is_some()
    {
        return Err(Refusal::busy(
            "Two games on one TV needs the whole display. Turn off background streaming and single-window capture for this pair.",
        ));
    }
    if host
        .current_app
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|app| app.id == entry.app.id() || entry.app.aliases.contains(&app.id))
    {
        return Err(Refusal::busy(
            "This game is already running on the PC. Quit it on Home before starting co-op.",
        ));
    }
    Ok(entry)
}

impl Registry {
    /// Admit a launch: start a session of its game, or seat the device in
    /// the running one. The launch then holds its slot until
    /// [`leave`](Self::leave). A background stream's refusal names the app
    /// and why it can't stream in the background; it never runs another way.
    pub fn admit(&self, request: Admission) -> Result<Seat, Refusal> {
        let game = request.game;
        // A device's second screen is the same player as its first: it takes no seat.
        if request
            .client
            .uuid
            .ends_with(butterpollo_session::state::SECOND_SCREEN_SUFFIX)
        {
            return Err(Refusal::busy(format!(
                "{} plays on this device's first screen: a second screen takes no co-op seat",
                game.app().name
            )));
        }
        if game.kind() == Kind::Coop {
            return self.admit_game(request);
        }
        let setting = request.config.get(mode::KEY, "");
        let admitted = match mode::parse(setting) {
            Ok(mode::Mode::Nucleus) => self.admit_game(request),
            Ok(mode::Mode::Workstation) => {
                Err(Refusal::unavailable(mode::Closed::NotReady.reason()))
            }
            Err(reason) => Err(Refusal::unavailable(reason)),
        };
        admitted.map_err(|refusal| Refusal {
            message: format!(
                "{} can't stream in the background: {}",
                game.app().name,
                mid_sentence(&refusal.message)
            ),
            ..refusal
        })
    }

    /// The game of the running background stream of app `app_id` that
    /// `device` plays in, which it returns to.
    fn returning(&self, app_id: u32, device: &str) -> Option<String> {
        self.lock()
            .sessions
            .values()
            .filter(|entry| entry.app_id == app_id)
            .find_map(|entry| {
                entry.instance.session(|s| {
                    (!s.ended() && s.kind == Kind::Background && s.slot_of(device).is_some())
                        .then(|| s.game.clone())
                })
            })
    }

    /// Tie the receipt to this seat while admission still owns the
    /// registry lock. A simultaneous kick cannot recreate the old start.
    fn track_seat(&self, instance: &dyn Instance, holder: &super::PlayerLaunch, slot: usize) {
        use crate::quit::starts::Kind as StartKind;
        let kind = if holder.background {
            StartKind::Background(holder.session)
        } else {
            StartKind::Coop(holder.session)
        };
        if let Some(end) =
            instance.session(|s| Some(s.slots.get(slot)?.seat.as_ref()?.ended_at.clone()))
        {
            self.starts.seated(&holder.client, &holder.id, kind, end);
        }
    }

    fn admit_game(&self, request: Admission) -> Result<Seat, Refusal> {
        let (session, slot) = self.admit_session(request.config, Source::Device(&request))?;
        Ok(Seat {
            session,
            slot: slot.expect("a device always takes a seat"),
        })
    }

    fn admit_session(
        &self,
        config: &Config,
        source: Source<'_>,
    ) -> Result<(u32, Option<usize>), Refusal> {
        let pc = self.pc();
        if let Some(why) = pc.unavailable() {
            return Err(Refusal::unavailable(why));
        }
        let _one = self.admit.lock().unwrap_or_else(PoisonError::into_inner);
        let configured = configured(config);
        let folder = self.folder(pc.as_ref(), &configured)?;
        let catalog = self.catalog(&folder, true).map_err(|error| {
            Refusal::unavailable(format!(
                "The co-op helper's handlers and games did not load: {error}"
            ))
        })?;
        let entry;
        let (target, device) = match source {
            Source::Device(request) => (request.game, Some(request)),
            Source::Console { host, uuid } => {
                entry = console_entry(host, uuid, &catalog)?;
                (Game::Coop(&entry), None)
            }
        };
        let kind = target.kind();
        let app = target.app();
        stop(self.reap());
        let (found, returning) = if let (Game::Background(_), Some(request)) = (target, device) {
            // A hub handler only for the game the user added at exactly this
            // path: a file-name match is another game's (Portal's hl2.exe is
            // not Half-Life 2). Any other one-player game streams in the
            // background with ours. Its owner returning to it finds the
            // session's game: no Steam read or folder scan again.
            match executable(app).and_then(|exe| catalog.added(exe)) {
                Some(found) => (Some(Chosen::Hub(found)), None),
                None => match self.returning(target.app_id(), &request.client.uuid) {
                    Some(game) => (None, Some(game)),
                    None => (Some(own_handler(pc.as_ref(), &catalog, app)?), None),
                },
            }
        } else {
            match catalog.find(&app.name, executable(app)) {
                Ok(found) => (Some(Chosen::Hub(found)), None),
                Err(missing) => return Err(Refusal::missing(&missing)),
            }
        };
        let game = returning
            .or_else(|| found.as_ref().map(Chosen::guid))
            .unwrap_or_default();
        let decision = {
            let state = self.lock();
            let current = state
                .sessions
                .values()
                .find_map(|entry| entry.instance.session(|s| (!s.ended()).then(|| s.clone())));
            coop::admit(
                current.as_ref(),
                &game,
                kind,
                device.map(|r| r.client.uuid.as_str()),
            )
        };
        let joined = match target {
            Game::Coop(coop) => coop.joined_session,
            _ => None,
        };
        // A launch racing Quit or a new session cannot turn an old Join
        // into a fresh start or a seat in the replacement game.
        let missing = || Refusal::not_found(crate::launch::APPLICATION_NOT_FOUND);
        if joined.is_some_and(|id| decision != Admit::Join(id)) {
            return Err(missing());
        }
        match decision {
            Admit::Busy(text) => Err(Refusal::busy(text)),
            Admit::Join(id) => {
                let request = device.expect("only devices can join a session");
                let client = request.client;
                let mut state = self.lock();
                let entry = state.sessions.get_mut(&id).ok_or_else(|| {
                    Refusal::busy(format!("The {} session ended: launch it again", app.name))
                })?;
                let slot = entry
                    .instance
                    .session(|s| {
                        if joined.is_some() && (s.ended() || s.slot_of(&client.uuid).is_none()) {
                            return Err(missing());
                        }
                        s.join(&client.uuid, &client.name, client.allows_coop_join())
                            .map_err(|refused| Refusal::busy(refused.to_string()))
                    })?
                    .slot();
                // The pad stays plugged while the seat is empty. Leave its old
                // rumble behind, keeping the other players' reports.
                drop(entry.take_feedback(slot));
                let holder = entry.holders.get_mut(slot).ok_or_else(|| {
                    Refusal::unavailable(format!("the session has no slot {slot}"))
                })?;
                let launch = super::PlayerLaunch::new(id, request);
                self.track_seat(entry.instance.as_ref(), &launch, slot);
                *holder = Some(launch);

                tracing::info!(session = id, ?kind, slot, client = %client.name, title = %app.name, "Co-op helper: a player joined");
                Ok((id, Some(slot)))
            }
            Admit::Start => {
                // The session returned to ended meanwhile.
                let Some(found) = found else {
                    return Err(Refusal::busy(format!(
                        "The {} session ended: launch it again",
                        app.name
                    )));
                };
                // A stream that ended parks its controller in the first
                // XInput slot, and the game would read that one (#56).
                match source {
                    Source::Device(request) => (request.release_parked)(),
                    Source::Console { host, .. } => crate::quit::release_parked_pads(
                        host, &crate::controller_sessions::under_way(host),
                    ),
                }.map_err(|error| {
                    Refusal::unavailable(format!(
                        "The co-op helper could not unplug the controllers of streams that ended: {error:#}"
                    ))
                })?;
                let free = pc.free_pads().map_err(|error| {
                    Refusal::unavailable(format!(
                        "The co-op helper could not count the free controller slots: {error:#}"
                    ))
                })?;
                let players = match (kind, &found) {
                    (Kind::Coop, Chosen::Hub(found)) => coop::players(
                        found.handler.max_players,
                        config.nucleus_coop_players(),
                        free,
                    ),
                    _ => coop::players(1, 1, free),
                }
                .map_err(|why| match source {
                    Source::Console { .. } if free == 0 => Refusal::unavailable(
                        "All controller slots are in use. Disconnect a controller and try again.",
                    ),
                    _ => Refusal::unavailable(why),
                })?;
                let policy = Policy::resolve(config)
                    .map_err(|error| Refusal::unavailable(format!("{error:#}")))?;
                let (size, warnings, instances) = match source {
                    Source::Device(r) => (r.size, r.warnings.clone(), r.instances.clone()),
                    Source::Console { host, .. } => {
                        // Same fallback as a launch without a mode. Each stream
                        // resizes its own window in nucleus::prepare. Route all
                        // instances off the PC until a player asks otherwise.
                        let size = crate::launch::launch_size(&Default::default(), config)
                            .map_err(|error| {
                                Refusal::unavailable(format!(
                                    "Check the fallback display mode in Settings. {error:#}"
                                ))
                            })?;
                        (
                            size,
                            Arc::default(),
                            crate::stream::instance_routes(host, config, false),
                        )
                    }
                };
                let own = match &found {
                    Chosen::Own(setup) => Some(setup),
                    Chosen::Hub(_) => None,
                };
                let refused = |error: String| {
                    Refusal::unavailable(format!(
                        "The co-op helper did not start {}: {error}",
                        app.name
                    ))
                };
                // A hub handler always runs elevated; ours as the user unless
                // it or the game needs administrator rights.
                let run = match own {
                    Some(setup) => run_of(pc.as_ref(), setup, true).map_err(String::from),
                    None => pc
                        .account()
                        .map_err(|error| format!("{error:#}"))
                        .and_then(|account| elevation::choose(Script::Hub, Need::Nothing, account)),
                }
                .map_err(refused)?;
                // Ours that a hub handler replaces or no game uses, but the
                // one this session starts with.
                let current = own.map(Setup::guid);
                let stale = catalog.stale(current.as_deref());
                pc.ready(&folder, run, own, &stale)
                    .map_err(|error| refused(format!("{error:#}")))?;
                // Last, so a launch refused for another reason leaves the
                // user's window open.
                self.close_for_session(&app.name)?;
                // Copied from the host's once Nucleus Co-op is closed: none of
                // its files changes while they are read.
                let copy = match run {
                    Run::User => Some(pc.user_copy(&folder).map_err(|error| {
                        refused(format!(
                            "the signed-in user's own copy of the co-op helper was not made: {error:#}"
                        ))
                    })?),
                    Run::Elevated => None,
                };
                // They go while Nucleus is closed. A failure leaves a handler
                // that is never chosen and is tried again next time: the
                // stream goes on, and its player sees why.
                let mut kept = Vec::new();
                let mut why = String::new();
                for own in stale {
                    if let Err(error) = pc.remove_own(&folder, copy.as_deref(), own) {
                        tracing::error!(file = own.file, error = %format!("{error:#}"), "Co-op helper: Rubylight's replaced or unused handler was not fully removed");
                        kept.push(own.file.as_str());
                        why = format!("{error:#}");
                    }
                }
                match kept.as_slice() {
                    [] => {}
                    [file] => warnings.set(
                        HANDLER_NOT_REMOVED,
                        format!("Rubylight's co-op handler {file} was not fully removed: {why}"),
                    ),
                    files => warnings.set(
                        HANDLER_NOT_REMOVED,
                        format!(
                            "Rubylight's co-op handlers {} were not fully removed: {why}",
                            files.join(", ")
                        ),
                    ),
                }
                let exe_path = match &found {
                    Chosen::Hub(found) => found.exe_path.clone(),
                    Chosen::Own(setup) => setup.exe_path.clone(),
                };
                let (handler, steam_app) = match found {
                    Chosen::Hub(found) => (found.handler, None),
                    // The game renders at the stream's size where it can be told,
                    // and a DirectInput game's raw input is taken from it.
                    Chosen::Own(setup) => (
                        pc.reads_direct_input(&setup.exe_path)
                            .and_then(|direct_input| {
                                pc.write_own(
                                    &folder,
                                    copy.as_deref(),
                                    &Setup {
                                        size: Some(size),
                                        direct_input,
                                        ..setup.clone()
                                    },
                                )
                            })
                            .map_err(|error| {
                                Refusal::unavailable(format!(
                                    "Rubylight's co-op handler for {} was not written: {error:#}",
                                    app.name
                                ))
                            })?,
                        setup.steam_app,
                    ),
                };
                let id = {
                    let mut state = self.lock();
                    state.next += 1;
                    state.next
                };
                let start = Start {
                    id,
                    kind,
                    folder: &folder,
                    user_copy: copy.as_deref(),
                    handler: &handler,
                    exe_path: &exe_path,
                    steam_app,
                    title: &app.name,
                    players,
                    owner: device.map(|r| (r.client.uuid.as_str(), r.client.name.as_str())),
                    size,
                    instances: instances
                        .clone()
                        .map(|routes| routes as butterpollo_win_io::nucleus::session::Instances),
                };
                let first = device.map(|r| super::PlayerLaunch::new(id, r));
                let instance: Arc<dyn Instance> = pc
                    .start(&start, policy, warnings)
                    .map_err(|error| refused(format!("{error:#}")))?
                    .into();
                let mut holders = vec![None; players];
                let mut state = self.lock();
                if let Some(holder) = &first {
                    self.track_seat(instance.as_ref(), holder, 0);
                }
                holders[0] = first;
                state.sessions.insert(
                    id,
                    Entry {
                        instance,
                        app_id: target.app_id(),
                        holders,
                        feedback: (0..players).map(|_| Vec::new()).collect(),
                        ended: None,
                        audio: instances,
                    },
                );
                tracing::info!(session = id, ?kind, players, game = %handler.guid, own = handler.own, ?run, client = %device.map_or("console", |r| r.client.name.as_str()), title = %app.name, "Co-op helper: session started");
                Ok((id, device.map(|_| 0)))
            }
        }
    }
}

/// `message` as it reads after a colon: its neutral lead word lowercased, any
/// other start (a game's title) kept as it is.
pub(super) fn mid_sentence(message: &str) -> String {
    for (lead, lower) in [
        ("The co-op helper", "the co-op helper"),
        ("Co-op ", "co-op "),
    ] {
        if let Some(rest) = message.strip_prefix(lead) {
            return format!("{lower}{rest}");
        }
    }
    message.to_owned()
}
