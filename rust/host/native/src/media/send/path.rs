//! One authenticated return check per socket. Both belong to the same
//! attempt. Keep the two previous destinations until both have answered.
use super::*;
use dg::{Class as Channel, Path};
use rubylight_wire::native_media::SealError;

const TIMEOUT_US: u64 = 3_000_000;
const PER_SECOND: usize = 32;

#[derive(Default)]
pub(super) struct Paths {
    checking: [Option<Check>; 2],
    proven: [Option<Proof>; 2],
    pub(super) pictures: Option<Candidate>,
    floor: Option<u64>,
    replies: [u64; PER_SECOND],
    next: usize,
}

struct Check {
    proof: Proof,
    candidate: Candidate,
    confirmed: bool,
}

struct Proof {
    from: SocketAddr,
    counter: u64,
    request: Path,
    challenge: [u8; 16],
    expires: u64,
}

impl Proof {
    fn matches(&self, from: SocketAddr, counter: u64, now: u64) -> bool {
        self.from == from && self.counter == counter && now < self.expires
    }
}

fn ended(_: SealError) -> io::Error {
    io::ErrorKind::NotConnected.into()
}

impl Output {
    pub fn peer(&self) -> SocketAddr {
        self.peer.load()
    }

    #[cfg(test)]
    pub fn path(&self, from: SocketAddr, path: Path) -> Result<()> {
        self.check(from, 0, path, None)
    }

    // Quinn is never called under the send turn. Its remote address is a
    // consistency check on Rest, never proof that either socket can receive.
    pub(in crate::media) fn check(
        &self,
        from: SocketAddr,
        counter: u64,
        path: Path,
        migration: Option<(SocketAddr, Arc<crate::media::window::Window>)>,
    ) -> Result<()> {
        self.turn(Class::Feedback, |order, now| {
            ensure!(!order.stopped);
            if let Some(link) = &order.link {
                ensure!(link.upgrade().is_some_and(|link| link.may_send()));
            }
            let paths = &mut order.paths;
            let index = path.class as usize;
            ensure!(paths.replies[paths.next] <= now);
            paths.replies[paths.next] = now + 1_000_000;
            paths.next = (paths.next + 1) % PER_SECOND;
            if let Some(proof) = &paths.proven[index]
                && proof.matches(from, counter, now)
                && path.step == Step::Confirm
                && proof.challenge == path.token
            {
                return self.reply(
                    proof,
                    Step::Moved,
                    if index == 1 {
                        paths.pictures.as_ref()
                    } else {
                        None
                    },
                );
            }
            let initial = migration.is_none();
            if initial {
                ensure!(
                    path.class == Channel::Pictures
                        && paths.pictures.is_none()
                        && from.ip() == self.peer().ip()
                        && from != self.peer()
                );
            } else {
                ensure!(paths.floor.is_none_or(|floor| counter > floor));
                ensure!(path.class == Channel::Rest || paths.pictures.is_some());
            }
            let new_pair = path.step == Step::Probe
                && paths.pictures.is_some()
                && paths
                    .checking
                    .iter()
                    .flatten()
                    .all(|p| p.proof.request.token != path.token);
            if new_pair {
                // A delayed probe from a previous attempt must not retire
                // either of the newer handles, even if its own slot is empty.
                ensure!(
                    paths
                        .checking
                        .iter()
                        .flatten()
                        .all(|p| p.proof.counter < counter)
                );
                paths.checking = Default::default();
            }
            let slot = &mut paths.checking[index];
            match path.step {
                Step::Probe => {
                    if slot.as_ref().is_none_or(|p| p.proof.counter < counter) {
                        let candidate = if new_pair {
                            self.sealer.first_of_pair(from)
                        } else {
                            self.sealer.candidate(from)
                        }
                        .map_err(ended)?;
                        *slot = Some(Check {
                            proof: Proof {
                                from,
                                counter,
                                request: path,
                                challenge: rand::random(),
                                expires: now + TIMEOUT_US,
                            },
                            candidate,
                            confirmed: false,
                        });
                    }
                    let p = slot.as_ref().unwrap();
                    ensure!(p.proof.matches(from, counter, now) && path == p.proof.request);
                    return self.reply(&p.proof, Step::Challenge, Some(&p.candidate));
                }
                Step::Confirm => {
                    let p = slot
                        .as_mut()
                        .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
                    ensure!(p.proof.matches(from, counter, now) && path.token == p.proof.challenge);
                    p.confirmed = true;
                }
                _ => anyhow::bail!("unexpected path step"),
            }
            let split = initial || paths.pictures.is_some();
            let ready = |p: &Check| p.confirmed && now < p.proof.expires;
            if split && !paths.checking[1].as_ref().is_some_and(ready) {
                return Ok(());
            }
            if let Some((remote, window)) = migration {
                let Some(rest) = paths.checking[0].as_ref().filter(|p| ready(p)) else {
                    return Ok(());
                };
                ensure!(rest.proof.from == remote);
                if let Some(pic) = &paths.checking[1] {
                    ensure!(
                        pic.proof.from.ip() == remote.ip()
                            && pic.proof.from != remote
                            && pic.proof.request.token == rest.proof.request.token
                            && pic.proof.counter != rest.proof.counter
                    );
                }
                let rest = paths.checking[0].take().unwrap();
                self.sealer
                    .commit_pair(
                        rest.candidate,
                        paths.checking[1].as_ref().map(|p| &p.candidate),
                    )
                    .map_err(ended)?;
                paths.proven[0] = Some(rest.proof);
                self.peer.store(remote);
                order.budget.reset(now);
                order.files = Default::default();
                order.reports = order
                    .settings
                    .map_or_else(Reports::default, |(kbps, period)| {
                        Reports::new(kbps, period)
                    });
                if order.playing {
                    window.update(&order.budget, now);
                }
                order.window = Some(window);
                self.quic_bytes.store(0, Ordering::Relaxed);
            }
            if split {
                let pic = paths.checking[1].take().unwrap();
                if initial {
                    self.sealer.commit_pictures(&pic.candidate).map_err(ended)?;
                }
                paths.proven[1] = Some(pic.proof);
                paths.pictures = Some(pic.candidate);
                self.picture_path.fetch_add(1, Ordering::Release);
            }
            paths.floor = paths.proven.iter().flatten().map(|p| p.counter).max();
            // The first confirmation earned exactly one reply too. A lost
            // Moved is recovered by another Confirm with a fresh sequence.
            if let Some(rest) = &paths.proven[0] {
                self.reply(rest, Step::Moved, None)?;
            }
            if let Some(pic) = &paths.proven[1] {
                self.reply(pic, Step::Moved, paths.pictures.as_ref())?;
            }
            Ok(())
        })
    }

    fn reply(&self, proof: &Proof, step: Step, candidate: Option<&Candidate>) -> Result<()> {
        let reply = Path {
            step,
            class: proof.request.class,
            token: proof.challenge,
        };
        let mut bytes = [0; dg::MIN_DATAGRAM + dg::PATH_BYTES];
        let at = dg::HEADER_BYTES + dg::PART_HEAD_BYTES;
        bytes[dg::HEADER_BYTES..at].copy_from_slice(
            &PartHead {
                kind: kind::PATH,
                ..Default::default()
            }
            .encode(),
        );
        bytes[at..at + dg::PATH_BYTES].copy_from_slice(&reply.encode());
        let mut batch = match candidate {
            Some(id) => self.sealer.claim_for(id, 1),
            None => self.sealer.claim(1),
        }
        .map_err(ended)?;
        ensure!(batch.destination() == proof.from);
        batch.seal(&mut bytes).map_err(ended)?;
        // One reply cannot use segmentation. It cannot change the
        // active route's fallback for picture batches either.
        self.socket
            .send(proof.from, &bytes, bytes.len(), &mut None)?;
        Ok(())
    }
}
