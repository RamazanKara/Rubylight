//! Browser visit admission, independent of how the page carries messages.
use super::LockPolicy;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub struct Moment {
    pub at: Instant,
    pub wall_ms: u64,
}

impl Moment {
    pub fn within(self, start: Self, seconds: u64) -> bool {
        self.at
            .checked_duration_since(start.at)
            .is_some_and(|elapsed| elapsed < Duration::from_secs(seconds))
            && self.wall_ms.saturating_sub(start.wall_ms) < seconds * 1000
    }
}

pub fn ends_on_lock(policy: LockPolicy, by_person: bool) -> bool {
    by_person && policy == LockPolicy::DisconnectOnLock
}

/// Tabs and connections of one visit share the pause after a No or timeout.
/// An unrelated visit can still ask. Never queue another question on this one.
#[derive(Clone, Default)]
pub struct BrowserApproval(Arc<Mutex<Option<Pause>>>);

#[derive(Clone, Copy, Debug)]
pub struct Pause {
    pub until: Instant,
    pub unanswered: bool,
}

impl BrowserApproval {
    pub fn ask(&self, now: impl Fn() -> Instant, show: impl FnOnce() -> bool) -> Result<(), Pause> {
        let start = now();
        let Ok(mut next) = self.0.try_lock() else {
            return Err(Pause {
                until: start,
                unanswered: true,
            });
        };
        if let Some(pause) = *next
            && start < pause.until
        {
            return Err(pause);
        }
        if show() {
            return Ok(());
        }
        let end = now();
        // confirm_browser waits up to 20 seconds and returns false for both
        // a refusal and a timeout. This distinction only changes the wording.
        let pause = Pause {
            until: end + Duration::from_secs(60),
            unanswered: end.duration_since(start) >= Duration::from_secs(20),
        };
        *next = Some(pause);
        Err(pause)
    }
}

pub struct Challenge {
    pub nonce: String,
    issued: Moment,
}

impl Challenge {
    pub fn new(issued: Moment) -> Self {
        Self {
            issued,
            nonce: hex::encode(butterpollo_crypto::crypto::random::<32>()),
        }
    }
}

#[derive(Clone)]
pub struct Binding {
    origin: String,
    key: [u8; 65],
}

impl Binding {
    pub fn new(origin: String, public_key: &str) -> Option<Self> {
        let key: [u8; 65] = hex::decode(public_key).ok()?.try_into().ok()?;
        butterpollo_crypto::pairing_seal::pairing_public_key_valid(public_key)
            .then_some(Self { origin, key })
    }

    pub fn verify(&self, challenge: Challenge, proof: Proof<'_>, now: Moment) -> bool {
        use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
        if self.origin != proof.origin || !now.within(challenge.issued, 8) {
            return false;
        }
        let mut signature = [0; 64];
        if hex::decode_to_slice(proof.signature, &mut signature).is_err() {
            return false;
        }
        let role = if proof.control {
            "controller"
        } else {
            "viewer"
        };
        let message = format!(
            "rubylight/work/v1\n{}\n{}\n{}\n{}\n{}\n{}",
            challenge.nonce, proof.certificate, self.origin, proof.token, role, proof.generation
        );
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, self.key)
            .verify(message.as_bytes(), &signature)
            .is_ok()
    }
}

pub struct Proof<'a> {
    pub origin: &'a str,
    pub certificate: &'a str,
    pub token: &'a str,
    pub generation: u64,
    pub control: bool,
    pub signature: &'a str,
}

/// The media worker also checks this deadline. After a sleep, the worker may
/// run before the next socket check, and must already refuse stale input.
#[derive(Clone, Default)]
pub struct Presence(Arc<Mutex<Option<(u64, Moment)>>>);
impl Presence {
    pub fn needs_approval(&self, now: Moment) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|(_, last)| !now.within(last, 30))
    }
    pub fn enter(&mut self, now: Moment) -> u64 {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let next = state.map_or(1, |(id, _)| id + 1);
        *state = Some((next, now));
        next
    }
    pub fn connection(&self) -> Option<u64> {
        self.0.lock().ok()?.map(|(id, _)| id)
    }
    pub fn current(&self, connection: u64) -> bool {
        self.connection() == Some(connection)
    }
    pub fn live(&self, connection: u64, now: Moment) -> bool {
        self.0.lock().is_ok_and(|state| {
            state.is_some_and(|(id, last)| id == connection && now.within(last, 30))
        })
    }
    pub fn heartbeat(&mut self, connection: u64, now: Moment) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        if !state.is_some_and(|(id, last)| id == connection && now.within(last, 30)) {
            return false;
        }
        *state = Some((connection, now));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{self, KeyPair},
    };

    fn later(start: Moment, mono: u64, wall: i64) -> Moment {
        Moment {
            at: start.at + Duration::from_secs(mono),
            wall_ms: start.wall_ms.saturating_add_signed(wall * 1000),
        }
    }
    fn now() -> Moment {
        Moment {
            at: Instant::now(),
            wall_ms: 100_000,
        }
    }

    #[test]
    fn only_a_lock_that_disconnects_live_browsers_ends_their_return() {
        assert!(ends_on_lock(LockPolicy::DisconnectOnLock, true));
        assert!(!ends_on_lock(LockPolicy::DisconnectOnLock, false));
        assert!(!ends_on_lock(LockPolicy::Continue, true));
        assert!(!ends_on_lock(LockPolicy::Continue, false));
    }

    #[test]
    fn late_heartbeat_cannot_extend_control_through_sleep_or_clock_rollback() {
        let start = now();
        for end in [
            later(start, 30, -90),
            later(start, 1, 60),
            later(start, 30, 30),
        ] {
            let mut visit = Presence::default();
            let id = visit.enter(start);
            assert!(!visit.needs_approval(later(start, 29, 29)));
            assert!(!visit.live(id, end));
            assert!(!visit.heartbeat(id, end));
            assert!(visit.needs_approval(end));
        }
    }

    #[test]
    fn older_tab_cannot_act_or_renew_after_replacement() {
        let start = now();
        let mut visit = Presence::default();
        let first = visit.enter(start);
        let worker = visit.clone();
        let second = visit.enter(later(start, 5, 5));
        assert!(!worker.live(first, later(start, 6, 6)));
        assert!(visit.current(second));
        assert!(!visit.current(first));
        assert!(!visit.heartbeat(first, later(start, 20, 20)));
        assert!(visit.needs_approval(later(start, 35, 35)));
    }

    #[test]
    fn no_second_question_while_open_or_for_a_minute_after_a_no() {
        let questions = BrowserApproval::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let refusal = questions
            .ask(
                || at(5),
                || {
                    assert!(
                        questions
                            .ask(|| at(5), || panic!("overlapping question"))
                            .is_err()
                    );
                    false
                },
            )
            .unwrap_err();
        assert!(!refusal.unanswered);
        let other_tab = questions.clone();
        let still = other_tab
            .ask(|| at(64), || panic!("new question during cooldown"))
            .unwrap_err();
        assert_eq!(still.until, at(65));
        assert!(BrowserApproval::default().ask(|| at(10), || true).is_ok());
        assert!(other_tab.ask(|| at(65), || true).is_ok());

        let clock = std::cell::Cell::new(at(70));
        let timeout = questions
            .ask(
                || clock.get(),
                || {
                    clock.set(at(90));
                    false
                },
            )
            .unwrap_err();
        assert!(timeout.unanswered);
        let still = other_tab
            .ask(|| at(120), || panic!("second question after timeout"))
            .unwrap_err();
        assert!(still.unanswered);
        assert_eq!(still.until, at(150));
    }

    fn key() -> signature::EcdsaKeyPair {
        let alg = &signature::ECDSA_P256_SHA256_FIXED_SIGNING;
        let rng = SystemRandom::new();
        let bytes = signature::EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        signature::EcdsaKeyPair::from_pkcs8(alg, bytes.as_ref(), &rng).unwrap()
    }

    fn try_proof(change: &str) -> bool {
        let start = now();
        let signer = key();
        let enrolled = if change == "browser" {
            key().public_key().as_ref().to_vec()
        } else {
            signer.public_key().as_ref().to_vec()
        };
        let binding = Binding::new("https://pc".into(), &hex::encode(enrolled)).unwrap();
        let challenge = Challenge::new(start);
        let message = format!(
            "rubylight/work/v1\n{}\ncert\nhttps://pc\nvisit\nviewer\n7",
            challenge.nonce
        );
        let signature = signer
            .sign(&SystemRandom::new(), message.as_bytes())
            .unwrap();
        let signature = hex::encode(signature.as_ref());
        let mut proof = Proof {
            origin: "https://pc",
            certificate: "cert",
            token: "visit",
            generation: 7,
            control: false,
            signature: &signature,
        };
        let mut at = later(start, 7, 7);
        let mut challenge = challenge;
        match change {
            "origin" => proof.origin = "https://other",
            "certificate" => proof.certificate = "other",
            "visit" => proof.token = "other",
            "generation" => proof.generation += 1,
            "role" => proof.control = true,
            "unsigned" => proof.signature = "",
            "replay" => challenge = Challenge::new(start),
            "late" => at = later(start, 8, -9),
            "sleep" => at = later(start, 1, 8),
            _ => {}
        }
        binding.verify(challenge, proof, at)
    }

    #[test]
    fn only_the_enrolled_browser_can_answer_the_fresh_challenge() {
        assert!(try_proof(""));
        let accepted: Vec<_> = [
            "origin",
            "certificate",
            "visit",
            "generation",
            "role",
            "unsigned",
            "replay",
            "late",
            "sleep",
            "browser",
        ]
        .into_iter()
        .filter(|case| try_proof(case))
        .collect();
        assert!(accepted.is_empty(), "accepted {accepted:?}");
    }
}
