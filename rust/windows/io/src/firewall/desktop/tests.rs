//! Anonymous field projections of the active inbound TCP/ANY rules on three Windows PCs.
//! Each line groups equivalent rules. There are no rule names, addresses, account IDs or paths.
//! Order: action, profiles, protocol, service, program, packaged, owner, user filter,
//! local ports (only relevance to 3389), any other restriction, count.
use super::*;

fn replay(data: &str) -> Result<bool> {
    let mut desktop = Desktop::default();
    let mut active = 0;
    for line in data.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        match fields.as_slice() {
            ["policy", networks, "0", "0", "0"] => active = networks.parse()?,
            ["profile", _, "1", "0", "0", "0"] | ["normal", "1"] | ["total", _] => {}
            [
                "rule",
                action,
                profiles,
                protocol,
                service,
                program,
                package,
                owner,
                users,
                ports,
                limited,
                count,
            ] => {
                let owner = match *owner {
                    "any" => "",
                    "network" => "S-1-5-20",
                    "other" => "another owner",
                    _ => panic!("unknown owner"),
                };
                let service = match *service {
                    "any" => "",
                    "star" => "*",
                    "rdp" => "TermService",
                    "other" => continue,
                    _ => panic!("unknown service"),
                };
                if unrelated_app(*package == "1", owner, *users == "1", true) {
                    continue;
                }
                let rule = RuleSummary {
                    enabled: true,
                    direction: NET_FW_RULE_DIR_IN,
                    action: NET_FW_ACTION(action.parse()?),
                    protocol: protocol.parse()?,
                    profiles: profiles.parse()?,
                    app_name: match *program {
                        "host" => Some(r"%SystemRoot%\System32\svchost.exe"),
                        "other" => Some("example.exe"),
                        "any" => None,
                        _ => panic!("unknown program"),
                    },
                    local_ports: Some(match *ports {
                        "rdp" => "3389",
                        "other" => "80",
                        "symbol" => "RPC",
                        "any" => "*",
                        _ => panic!("unknown ports"),
                    }),
                    limited: *limited == "1" || *users == "1" || !owner.is_empty(),
                    for_others: !wildcard_field(service),
                    ..Default::default()
                };
                for _ in 0..count.parse::<usize>()? {
                    desktop.record(&rule, 7, active)?;
                }
            }
            _ => panic!("unexpected fixture line"),
        }
    }
    desktop.reachable(active)
}

#[test]
fn the_stock_rules_on_private_and_public_networks_do_not_admit_remote_desktop() {
    for data in [include_str!("private.txt"), include_str!("public.txt")] {
        assert!(!replay(data).unwrap());
    }
    // A user-scoped block overlaps the actual Remote Desktop allow on this PC.
    assert!(replay(include_str!("scoped-block.txt")).is_err());
}

/// The VM's public profile before and after the Windows TCP-In rule was enabled,
/// with a matching explicit block, then with the block removed.
#[test]
fn the_vm_can_distinguish_the_open_and_blocked_listener() {
    let stock = include_str!("public.txt");
    let open = format!("{stock}rule 1 7 6 rdp host 0 any 0 rdp 0 1\n");
    let blocked = format!("{open}rule 0 7 6 any any 0 any 0 rdp 0 1\n");
    assert!(!replay(stock).unwrap());
    assert!(replay(&open).unwrap());
    assert!(!replay(&blocked).unwrap());
    assert!(replay(&open).unwrap());
}

#[test]
fn active_profiles_with_the_firewall_off_or_default_allow_are_open() {
    for state in [
        (false, NET_FW_ACTION_BLOCK, false),
        (true, NET_FW_ACTION_ALLOW, false),
    ] {
        let private = NET_FW_PROFILE2_PRIVATE;
        let result = rule_profiles(private.0, |p| {
            Ok(if p == private {
                state
            } else {
                (true, NET_FW_ACTION_BLOCK, false)
            })
        });
        let profiles = result.unwrap();
        assert_eq!(profiles.off, !state.0);
        let mut desktop = Desktop {
            allowed: profiles.default_allow,
            ..Default::default()
        };
        assert!(desktop.reachable(private.0).unwrap());
        desktop
            .record(
                &RuleSummary {
                    direction: NET_FW_RULE_DIR_IN,
                    enabled: true,
                    protocol: NET_FW_IP_PROTOCOL_TCP.0,
                    local_ports: Some("3389"),
                    action: NET_FW_ACTION_BLOCK,
                    profiles: private.0,
                    ..Default::default()
                },
                profiles.scan,
                private.0,
            )
            .unwrap();
        assert_eq!(desktop.reachable(private.0).unwrap(), !state.0);
    }
}

#[test]
fn any_service_includes_remote_desktop_but_a_package_does_not() {
    let stock = include_str!("public.txt");
    let any = format!("{stock}rule 1 7 256 star any 0 any 0 any 0 1\n");
    let app = format!("{stock}rule 1 7 256 star any 1 any 0 any 0 1\n");
    assert!(replay(&any).unwrap());
    assert!(!replay(&app).unwrap());
}

#[test]
fn a_block_cannot_open_an_otherwise_closed_port() {
    for (profiles, limited) in [(2, true), (4, false)] {
        let mut desktop = Desktop::default();
        desktop
            .record(
                &RuleSummary {
                    direction: NET_FW_RULE_DIR_IN,
                    enabled: true,
                    protocol: NET_FW_IP_PROTOCOL_TCP.0,
                    local_ports: Some("3389"),
                    action: NET_FW_ACTION_BLOCK,
                    profiles,
                    limited,
                    ..Default::default()
                },
                7,
                2,
            )
            .unwrap();
        assert!(!desktop.reachable(2).unwrap());
    }
}

#[test]
fn policy_and_service_account_must_be_known_before_discarding_an_exception() {
    assert!(unrelated_app(true, "", false, false));
    assert!(known_policy(NET_FW_MODIFY_STATE_INBOUND_BLOCKED));
    assert!(!known_policy(NET_FW_MODIFY_STATE_GP_OVERRIDE));
    assert!(!unrelated_app(false, "S-1-5-20", false, true));
    assert!(!unrelated_app(false, "another owner", true, true));
    assert!(!unrelated_app(false, "another owner", false, false));
    assert!(unrelated_app(false, "another owner", false, true));
}
