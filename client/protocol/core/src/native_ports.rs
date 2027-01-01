//! Native protocol v1 UDP port gate (`NATIVE-V1.md` §2) and checked Play-port derivation.
//!
//! While [`ENABLED`] is `false`, nothing in host or Nightjar opens, checks, maps, advertises or
//! reads the native UDP port. Once `native-connection-1` lands the host capability and console
//! switch, callers switch from [`ENABLED`] to that capability; until then, every port place reads
//! this one constant.

/// Whether Rubylight's native protocol v1 UDP port is active.
///
/// Stays `false` until the native connection capability is enabled.
pub const ENABLED: bool = false;

/// Checked Play / Nightjar native UDP port for `base_port` (`base_port - 5`).
///
/// Returns `None` when `base_port <= 5` (which would underflow or yield port `0`).
pub const fn play_port(base_port: u16) -> Option<u16> {
    if base_port > 5 {
        Some(base_port - 5)
    } else {
        None
    }
}

/// Whether a single parsed native port hint matches the host's Play UDP port (`base_port - 5`).
pub const fn matches_play_port(base_port: u16, advertised: u16) -> bool {
    matches!(play_port(base_port), Some(expected) if advertised == expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_is_off_and_play_port_derivation_is_checked() {
        assert!(!std::hint::black_box(ENABLED));
        for base in 0..=5 {
            assert_eq!(play_port(base), None, "base {base}");
            assert!(!matches_play_port(base, 0));
        }
        assert_eq!(play_port(6), Some(1));
        assert_eq!(play_port(47989), Some(47984));
        assert_eq!(play_port(48589), Some(48584));
        assert_eq!(play_port(49000), Some(48995));
        assert_eq!(play_port(65535), Some(65530));
        assert!(matches_play_port(47989, 47984));
        assert!(matches_play_port(48989, 48984));
        assert!(!matches_play_port(47989, 0));
        assert!(!matches_play_port(47989, 12345));
    }
}
