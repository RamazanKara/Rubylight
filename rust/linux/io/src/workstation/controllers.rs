//! Whether controllers are visible to a second session.
pub use butterpollo_session::workstation::game::controllers::Exposure;

pub fn observe() -> Exposure {
    Exposure::Unknown
}
/// Only a simulated worker can assert that its controllers are private here.
pub struct WorkerDevices(Box<dyn Fn() -> Exposure>);
impl WorkerDevices {
    #[cfg(any(test, feature = "test-devices"))]
    pub fn with_pads(
        session: u32,
        pads: impl Fn() -> Vec<butterpollo_session::workstation::game::controllers::Owner> + 'static,
    ) -> Result<Self, Exposure> {
        use butterpollo_session::workstation::game::controllers::Owner;
        let watch = Self(Box::new(move || {
            let pads = pads();
            let players = pads.iter().filter(|owner| **owner != Owner::Hidden).count();
            Exposure::with_private_pad(session, [], pads, players)
        }));
        watch.recheck()?;
        Ok(watch)
    }
    /// The same for a game that reads its pad through Rubylight's own XInput library.
    #[cfg(any(test, feature = "test-devices"))]
    pub fn with_library_pads(
        session: u32,
        pads: impl Fn() -> Vec<butterpollo_session::workstation::game::controllers::Owner> + 'static,
    ) -> Result<Self, Exposure> {
        let watch = Self(Box::new(move || Exposure::with_own_reader(session, pads())));
        watch.recheck()?;
        Ok(watch)
    }
    pub fn unchanged(&self) -> bool {
        self.recheck().is_ok()
    }
    pub fn check(&self) -> anyhow::Result<()> {
        self.recheck().map_err(|_| super::unsupported())
    }
    pub fn recheck(&self) -> Result<(), Exposure> {
        let exposure = (self.0)();
        if exposure.blocks_launch() {
            Err(exposure)
        } else {
            Ok(())
        }
    }
}
