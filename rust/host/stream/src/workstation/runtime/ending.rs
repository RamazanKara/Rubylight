//! End answers at once and signs out beside it. The sign-out takes many seconds
//! and holds the locks that the console's page, Nightjar's status and every other
//! Work request wait for, so all of them ask here before they wait.

use super::*;
use butterpollo_session::workstation::provider::WorkstationProvider;

/// What a device is told that asks for something while Work ends.
pub(super) const WHY: &str = "The second desktop is ending on the PC. Try again in a moment.";

/// The End that is under way, and what can be said without the locks it holds.
#[derive(Clone)]
pub(super) struct Ending {
    /// The public generation when End was asked, for what a status says.
    pub generation: u64,
    /// The provider session to sign out. Its number stays across a disconnect or
    /// a detach, which move the public generation; a newer Work has another one.
    pub session: Option<u64>,
    pub presentation: String,
    pub revision: u64,
    pub preferences: console::Preferences,
    /// The device's End, so that its retry gets the same answer.
    pub answered: Option<(String, AccessPath, u64, [u8; 32], Value)>,
}

/// Ends the Work that was asked to end, by whatever public generation it has by
/// now: others may have had the lock since End answered.
pub(super) fn sign_out<P: WorkstationProvider>(
    live: &mut Coordinator<P>,
    ending: &Ending,
) -> Result<(), CoordinatorError> {
    // The PC owner may have asked while a worker was exiting. Retry its exact
    // outstanding cleanup before ending the desktop.
    if live.has_pending_cleanup() {
        live.retry_cleanup()?;
    }
    let same =
        ending.session.is_some() && live.owned_session().map(|s| s.generation) == ending.session;
    if same && live.phase() != CoordinatorPhase::Ended {
        let now = live.workstation().map_or(0, |w| w.generation());
        live.end_locally(now)?;
    }
    Ok(())
}

impl<D: ChildDesktop> Engine<D> {
    pub(super) fn ending(&self) -> Option<Ending> {
        self.ending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// An End of what runs now.
    pub(super) fn ending_of(
        &self,
        live: &Live<D>,
        book: &Book,
        answered: Option<(String, AccessPath, u64, [u8; 32], Value)>,
    ) -> Ending {
        Ending {
            generation: live.workstation().map_or(0, |w| w.generation()),
            session: live.owned_session().map(|s| s.generation),
            presentation: self.resources.services.presentation(),
            revision: book.revision,
            preferences: book.preferences.clone(),
            answered,
        }
    }
    fn set_ending(&self, ending: Option<Ending>) {
        *self.ending.lock().unwrap_or_else(|e| e.into_inner()) = ending;
    }
}

impl<D: ChildDesktop + Send + 'static> Engine<D> {
    /// The caller has checked that this generation may end. The thread waits for
    /// the locks the caller still holds.
    pub(super) fn end_beside(&self, h: &Shared, ending: Ending) -> Result<(), ErrorCode> {
        self.set_ending(Some(ending));
        let host = h.clone();
        let spawned = std::thread::Builder::new()
            .name("work-end".into())
            .spawn(move || {
                if let Some(runtime) = host.work_runtime.get() {
                    runtime.engine.sign_out(&host);
                }
            });
        if let Err(error) = spawned {
            self.set_ending(None);
            tracing::warn!("Work couldn't start to end: {error}");
            return Err(ErrorCode::Internal);
        }
        Ok(())
    }
    /// The slow half. A failure leaves Work blocked with its cleanup pending, which
    /// the console and every device's status show.
    pub(super) fn finish_end(&self, h: &Shared) {
        let Some(ending) = self.ending() else { return };
        let Ok(mut live) = self.live.lock() else {
            self.set_ending(None);
            return;
        };
        if let Err(error) = sign_out(&mut live, &ending) {
            tracing::warn!("Work didn't end: {error:?}");
        }
        // Before anybody is told to look again, and while nobody else has the locks.
        self.set_ending(None);
        if let Ok(mut book) = self.book.lock() {
            book.prune(h, &mut live);
            book.update(h);
        }
    }
    /// A device's request while Work ends: nothing here waits for the sign-out.
    pub(super) fn request_while_ending(
        &self,
        h: &Shared,
        c: &Client,
        path: AccessPath,
        request: &Request,
        ending: &Ending,
    ) -> Reply {
        let grant = grant(h, c, path).ok_or(Denied)?;
        match request {
            Request::Status => {
                let facts = Facts {
                    generation: ending.generation,
                    revision: ending.revision,
                    ..Facts::absent()
                };
                let mut status = native::status(&grant, &facts, &[]);
                status.capabilities = self.resources.services.capabilities();
                status.ending = true;
                Ok(json!(status))
            }
            Request::Session(_) => {
                let (id, fingerprint) = request.identity();
                if let Some((device, at, old, was, reply)) = &ending.answered
                    && (device, *at, *old) == (&c.uuid, path, id)
                {
                    return if *was == fingerprint {
                        Ok(reply.clone())
                    } else {
                        Err(Conflict)
                    };
                }
                Ok(refused(id, wire::RefusalReason::RevisionConflict, WHY))
            }
            _ => Err(ErrorCode::SessionBusy),
        }
    }
}
