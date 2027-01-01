//! Active Nucleus Co-op session membership, feedback, and reaping.

use super::super::*;
use super::{Registry, stop};

/// A Resume already in flight can arrive after the last seat, or even the game,
/// disappears. Keep it bound to co-op for 30 s so it never takes over another
/// device's desktop.
fn remembers_game(session: &coop::Session, now: Instant) -> bool {
    session
        .ended_at()
        .is_none_or(|end| now.saturating_duration_since(end) < Duration::from_secs(30))
}

impl super::Entry {
    fn release_seat(&mut self, slot: usize, device: &str) {
        // A held button can only be released while input still routes here.
        let _ = self
            .instance
            .input(device, super::stream::neutral_controller());
        self.instance.session(|s| s.slots[slot].seat = None);
        if let Some(holder) = self.holders.get_mut(slot) {
            *holder = None;
        }
    }

    // Drain and distribute under the same lock as admission. Two streams
    // polling together must not put an older rumble after its stop.
    pub(super) fn take_feedback(&mut self, player: usize) -> Vec<PadReport> {
        for (slot, report) in self.instance.feedback() {
            if let Some(kept) = self.feedback.get_mut(slot) {
                if kept.len() == FEEDBACK_KEPT {
                    kept.remove(0);
                }
                kept.push(report);
            }
        }
        self.feedback
            .get_mut(player)
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

impl Registry {
    /// Only this device's last co-op stream can return to this seat. An
    /// unplayed Join reservation is not a game to resume. Check the deadline
    /// here too: the next tick may not have freed the slot yet.
    pub(crate) fn held_coop(&self, client: &Client) -> Option<(u32, u32)> {
        if !client.allows(butterpollo_session::state::LAUNCH_APPS) {
            return None;
        }
        self.lock().sessions.values().find_map(|entry| {
            entry.instance.session(|s| {
                if s.kind != Kind::Coop
                    || !entry.last_coop.contains(&client.uuid)
                    || s.ended()
                    || !s.allows_join(&client.uuid, client.allows_coop_join())
                {
                    return None;
                }
                let slot = s.slot_of(&client.uuid)?;
                let launch = entry.holders.get(slot)?.as_ref()?;
                if launch.held
                    || launch.client != client.uuid
                    || s.rejoin_left(slot, Instant::now())?.is_zero()
                {
                    return None;
                }
                Some((s.id, entry.app_id))
            })
        })
    }

    /// `seat`'s player plays the game on the PC too, or only on the client:
    /// their instance's device follows. What they should know, if anything.
    pub fn plays_on_pc(&self, seat: Seat, on_pc: bool) -> Option<&'static str> {
        let audio = self.lock().sessions.get(&seat.session)?.audio.clone()?;
        audio.on_pc(seat.slot, on_pc)
    }

    /// The session's instance while the registry has it.
    pub fn instance(&self, session: u32) -> Option<Arc<dyn Instance>> {
        self.lock()
            .sessions
            .get(&session)
            .map(|entry| entry.instance.clone())
    }

    /// The feedback for `seat`'s player since its last call. One read of
    /// the pads serves every slot; each slot keeps the last
    /// [`FEEDBACK_KEPT`] reports until its stream takes them.
    pub fn feedback(&self, seat: Seat) -> Vec<PadReport> {
        let mut state = self.lock();
        let Some(entry) = state.sessions.get_mut(&seat.session) else {
            return Vec::new();
        };
        entry.take_feedback(seat.slot)
    }

    /// The stream of `launch` ended or its pending launch expired: the device
    /// keeps its slot for [`coop::GRACE`]. A launch that no longer holds the
    /// slot leaves nothing.
    pub fn leave(&self, seat: Seat, launch: &str) {
        {
            let mut state = self.lock();
            if let Some(entry) = state.sessions.get_mut(&seat.session)
                && let Some(Some(holder)) = entry.holders.get_mut(seat.slot)
                && holder.held
                && holder.id == launch
            {
                holder.held = false;
                let device = entry.instance.session(|s| {
                    s.slots
                        .get(seat.slot)
                        .and_then(|slot| slot.seat.as_ref())
                        .map(|seat| seat.device.clone())
                });
                if let Some(device) = device {
                    // Release held pad inputs before `s.leave` marks the slot away
                    // (once away, `session.route` drops controller events).
                    let _ = entry
                        .instance
                        .input(&device, super::stream::neutral_controller());
                    entry.instance.session(|s| {
                        s.leave(&device, Instant::now());
                    });
                }
                tracing::info!(
                    session = seat.session,
                    slot = seat.slot,
                    "Co-op helper: a player's stream ended"
                );
            }
        }
        stop(self.reap());
    }

    /// Seat `client` in `session`, or return it to its own slot, from its
    /// session list. The slot waits [`coop::GRACE`] for the device to launch
    /// the entry, unless the device streams it now. Returns the slot and the
    /// entry's app id.
    pub fn join(&self, session: u32, client: &Client) -> Result<(usize, u32), JoinError> {
        // A device's second screen is the same player as its first and can never be
        // admitted to a co-op launch; refuse before taking a slot for `coop::GRACE`.
        if client
            .uuid
            .ends_with(butterpollo_session::state::SECOND_SCREEN_SUFFIX)
        {
            return Err(JoinError::Refused(Refused::NotPermitted));
        }
        stop(self.reap());
        let state = self.lock();
        let entry = state.sessions.get(&session).ok_or(JoinError::NoSession)?;
        // A background stream is private: its id is no session to join, and
        // its refusals would name the game.
        if entry.instance.session(|s| s.kind) != Kind::Coop {
            return Err(JoinError::NoSession);
        }
        let slot = entry
            .instance
            .session(|s| {
                let slot = s
                    .join(&client.uuid, &client.name, client.allows_coop_join())?
                    .slot();
                if !entry.holders.get(slot).is_some_and(PlayerLaunch::held) {
                    s.leave(&client.uuid, Instant::now());
                }
                Ok(slot)
            })
            .map_err(JoinError::Refused)?;
        tracing::info!(session, slot, client = %client.name, "Co-op helper: a device took a slot from its session list");
        Ok((slot, entry.app_id))
    }

    pub(crate) fn last_coop(&self, device: &str) -> Option<u32> {
        self.lock().sessions.values().find_map(|entry| {
            (entry.last_coop.contains(device)
                && entry
                    .instance
                    .session(|s| remembers_game(s, Instant::now())))
            .then_some(entry.app_id)
        })
    }

    pub(crate) fn playing_elsewhere(&self, device: &str) {
        let device = butterpollo_session::state::device_uuid(device);
        for entry in self.lock().sessions.values_mut() {
            entry.last_coop.remove(device);
        }
    }

    /// Release even a reservation made before launch. A renewed device may rejoin.
    pub(crate) fn release_device(&self, device: &str) {
        let mut state = self.lock();
        for entry in state.sessions.values_mut() {
            entry.last_coop.remove(device);
            if let Some(slot) = entry.instance.session(|s| s.slot_of(device)) {
                entry.release_seat(slot, device);
            }
        }
    }

    /// Unpair all has already cleared the roster. A reservation may have no stream.
    pub(crate) fn release_all_devices(&self) {
        let mut state = self.lock();
        for entry in state.sessions.values_mut() {
            entry.last_coop.clear();
            for player in entry.instance.session(|s| s.players()) {
                if let Some(device) = player.device {
                    entry.release_seat(player.slot, &device);
                }
            }
        }
    }

    /// Remove the player of `slot`; they cannot rejoin this session.
    /// Returns the device.
    pub fn kick(&self, session: u32, slot: usize) -> Option<String> {
        let mut state = self.lock();
        let entry = state.sessions.get_mut(&session)?;
        let active_device = entry.instance.session(|s| {
            s.slots
                .get(slot)
                .and_then(|s| s.seat.as_ref())
                .map(|seat| seat.device.clone())
        });
        if let Some(device) = &active_device {
            let _ = entry
                .instance
                .input(device, super::stream::neutral_controller());
        }
        let device = entry.instance.session(|s| s.kick(slot))?;
        entry.last_coop.remove(&device);
        if let Some(holder) = entry.holders.get_mut(slot) {
            *holder = None;
        }
        tracing::info!(
            session,
            slot,
            device,
            "Co-op helper: player removed in the web console"
        );
        Some(device)
    }

    /// The launches still holding or reserving a live seat.
    pub(crate) fn player_launches(&self) -> Vec<PlayerLaunch> {
        let mut players = Vec::new();
        for entry in self.lock().sessions.values() {
            entry.instance.session(|session| {
                let now = Instant::now();
                if session.ended() {
                    return;
                }
                for (i, launch) in entry.holders.iter().enumerate() {
                    if let Some(launch) = launch
                        && session.slot_of(&launch.client) == Some(i)
                        && (launch.background
                            || session
                                .rejoin_left(i, now)
                                .is_none_or(|left| !left.is_zero()))
                    {
                        players.push(launch.clone());
                    }
                }
            });
        }
        players
    }

    /// The running background stream `device` plays in, whether its stream
    /// runs or it stepped away and keeps its slot: only that device ever
    /// returns to it.
    pub fn background_of(&self, device: &str) -> Option<u32> {
        stop(self.reap());
        self.lock().sessions.iter().find_map(|(&id, entry)| {
            entry
                .instance
                .session(|s| {
                    !s.ended() && s.kind == Kind::Background && s.slot_of(device).is_some()
                })
                .then_some(id)
        })
    }

    /// End `session`: Nucleus and every instance stop. False when there is
    /// no such session.
    pub fn end(&self, session: u32) -> bool {
        self.end_with(session, End::Ended)
    }

    /// End every active co-op or background session during host shutdown so
    /// instances close cleanly and Player 1 saves sync back before exit.
    pub fn end_all(&self) {
        let ids: Vec<u32> = self.lock().sessions.keys().copied().collect();
        for id in ids {
            self.end_with(id, End::Ended);
        }
    }

    /// [`Self::end`] with why, which its players' streams and the console
    /// show. A session that ended already keeps its own reason.
    pub fn end_with(&self, session: u32, why: End) -> bool {
        let instance = {
            let state = self.lock();
            let Some(entry) = state.sessions.get(&session) else {
                return false;
            };
            entry.instance.session(|s| s.end(why));
            entry.instance.clone()
        };
        let why = instance.session(|s| match &s.phase {
            coop::Phase::Ended(End::Ended) | coop::Phase::Ended(End::Empty) => None,
            coop::Phase::Ended(why) => Some(why.to_string()),
            _ => None,
        });
        match why {
            Some(why) => tracing::warn!(session, why, "Co-op helper: session ended"),
            None => tracing::info!(session, "Co-op helper: session ended"),
        }
        instance.stop();
        stop(self.reap());
        true
    }

    /// Every session the registry has, ended ones until they are reaped.
    pub fn sessions(&self) -> Vec<Listed> {
        stop(self.reap());
        self.lock()
            .sessions
            .values()
            .map(|entry| Listed {
                app_id: entry.app_id,
                session: entry.instance.session(|s| s.clone()),
                held: entry.holders.iter().map(PlayerLaunch::held).collect(),
            })
            .collect()
    }

    /// The instances of sessions newly seen ended, for the caller to stop
    /// outside the lock; drops sessions ended for [`LINGER`] that no stream
    /// holds.
    pub(super) fn reap(&self) -> Vec<Arc<dyn Instance>> {
        let now = Instant::now();
        let mut stopping = Vec::new();
        self.lock().sessions.retain(|_, entry| {
            let ended = entry.instance.session(|s| {
                if !entry.last_coop.is_empty() && !remembers_game(s, now) {
                    entry.last_coop.clear();
                }
                s.ended()
            });
            if !ended {
                return true;
            }
            let since = *entry.ended.get_or_insert_with(|| {
                stopping.push(entry.instance.clone());
                now
            });
            entry.holders.iter().any(PlayerLaunch::held) || now.duration_since(since) < LINGER
        });
        stopping
    }
}
