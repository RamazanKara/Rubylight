//! Native protocol v1 UDP port layout (`NATIVE-V1.md` §2) and the single gate constant.
//!
//! While [`ENABLED`] is `false`, nothing in host or Nightjar opens, checks, maps, advertises or
//! prints the native UDP ports. Once `native-connection-1` lands the host capability and console
//! switch, callers switch from [`ENABLED`] to that capability; until then, every port place reads
//! this one constant.

/// Whether Rubylight's native protocol v1 UDP ports are active.
///
/// Stays `false` until the native connection capability is enabled.
pub const ENABLED: bool = false;

/// Default host base port (`port` in `sunshine.conf`).
pub const DEFAULT_BASE_PORT: u16 = 47989;

/// Offset from the base port for the Play / Nightjar guests / background games / Remote Monitor
/// QUIC + datagram UDP endpoint (`rubylight/1`): `base - 5` (`47984` at default base).
pub const PLAY_OFFSET: i16 = -5;

/// Offset from the base port for the browser WebTransport (`h3`) UDP endpoint (play, guests,
/// Second desktop in the browser): `base + 2` (`47991` at default base), same number as the
/// guest/play/work HTTPS page.
pub const BROWSER_OFFSET: i16 = 2;

/// Default UDP port for Play (`rubylight/1`) at [`DEFAULT_BASE_PORT`].
pub const DEFAULT_PLAY_UDP: u16 = play_udp(DEFAULT_BASE_PORT);

/// Default UDP port for browser WebTransport (`h3`) at [`DEFAULT_BASE_PORT`].
pub const DEFAULT_BROWSER_UDP: u16 = browser_udp(DEFAULT_BASE_PORT);

/// Default UDP port for Work (`rubylight-work/2`), bound only while Work is on.
pub const DEFAULT_WORK_UDP: u16 = 55421;

/// Play / Nightjar native UDP port for `base_port` (`base - 5`).
pub const fn play_udp(base_port: u16) -> u16 {
    base_port - 5
}

/// Browser WebTransport UDP port for `base_port` (`base + 2`).
pub const fn browser_udp(base_port: u16) -> u16 {
    base_port + 2
}

/// Work native UDP port for `work_port` (same number as the configured Work port).
pub const fn work_udp(work_port: u16) -> u16 {
    work_port
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_is_off_and_default_ports_match_design_section_2() {
        assert!(!std::hint::black_box(ENABLED));
        assert_eq!(DEFAULT_PLAY_UDP, 47984);
        assert_eq!(DEFAULT_BROWSER_UDP, 47991);
        assert_eq!(DEFAULT_WORK_UDP, 55421);
        assert_eq!(play_udp(47989), 47984);
        assert_eq!(browser_udp(47989), 47991);
        assert_eq!(work_udp(55421), 55421);
    }

    #[test]
    fn changed_base_and_work_ports_shift_the_native_udp_ports() {
        assert_eq!(play_udp(48589), 48584);
        assert_eq!(browser_udp(48589), 48591);
        assert_eq!(play_udp(49000), 48995);
        assert_eq!(browser_udp(49000), 49002);
        assert_eq!(work_udp(56000), 56000);
    }
}
