//! Only a complete view of every Windows Firewall profile can rule out a connection.
use super::*;
use windows::{
    Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*},
    core::{Owned, w},
};

/// The local COM collection alone says nothing about rules supplied by Group Policy.
fn policy_rules() -> Result<bool> {
    let mut key = HKEY::default();
    // SAFETY: the name is terminated. On success the handle is closed exactly once.
    unsafe {
        let result = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Policies\Microsoft\WindowsFirewall\FirewallRules"),
            None,
            KEY_QUERY_VALUE | KEY_WOW64_64KEY,
            &mut key,
        );
        if result == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        result.ok()?;
        let _key = Owned::new(key);
        Ok(true)
    }
}

/// An explicit block beats any number of allows, but only on the same networks.
/// Rules with additional restrictions need an effective-policy evaluation.
#[derive(Default)]
struct Desktop {
    allowed: i32,
    blocked: i32,
    partial_blocks: i32,
}

impl Desktop {
    fn record(&mut self, rule: &RuleSummary, profiles: i32, active: i32) -> Result<()> {
        let networks = rule.profiles & profiles;
        if rule.direction != NET_FW_RULE_DIR_IN
            || !rule.enabled
            || networks == 0
            || ![NET_FW_IP_PROTOCOL_TCP.0, NET_FW_IP_PROTOCOL_ANY.0].contains(&rule.protocol)
        {
            return Ok(());
        }
        let app = rule.app_name.unwrap_or_default().trim();
        if !wildcard_field(app)
            && !app
                .rsplit(['\\', '/'])
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("svchost.exe"))
        {
            return Ok(());
        }
        if !wildcard_field(app) {
            let svchost = crate::os_helpers::system_directory()?.join("svchost.exe");
            ensure!(expand_env_path(app).eq_ignore_ascii_case(&svchost.to_string_lossy()));
        }
        let ports = rule.local_ports.unwrap_or_default();
        let service_wide = wildcard_field(ports) && (rule.for_others || !wildcard_field(app));
        if !wildcard_field(ports) {
            // Windows also has symbolic ports. Don't guess their meaning.
            for entry in ports.split(',') {
                let (lo, hi) = entry.split_once('-').unwrap_or((entry, entry));
                ensure!(lo.trim().parse::<u16>()? <= hi.trim().parse::<u16>()?);
            }
            if !lists(ports, 3389) {
                return Ok(());
            }
        }
        match rule.action {
            NET_FW_ACTION_ALLOW => {
                ensure!(networks & active != 0 && !rule.limited && !service_wide);
                self.allowed |= networks;
            }
            NET_FW_ACTION_BLOCK if rule.limited || service_wide => self.partial_blocks |= networks,
            NET_FW_ACTION_BLOCK => self.blocked |= networks,
            _ => anyhow::bail!("unrecognised firewall action"),
        }
        Ok(())
    }

    fn reachable(&self, active: i32) -> Result<bool> {
        let open = self.allowed & !self.blocked;
        // A narrow block matters only where something might otherwise let RDP in.
        ensure!(open & self.partial_blocks == 0);
        // A block might cover just the active part of a wider exception.
        ensure!(open == 0 || open & active != 0);
        Ok(open != 0)
    }
}

/// A list of adapters narrows either a rule or the protection of a whole profile.
///
/// # Safety
/// Pass a fresh VARIANT returned by the firewall.
unsafe fn no_adapters(mut interfaces: VARIANT) -> Result<bool> {
    // SAFETY: the caller passes a live value and this function clears it once.
    unsafe {
        let empty = matches!(interfaces.Anonymous.Anonymous.vt, VT_EMPTY | VT_NULL);
        VariantClear(&mut interfaces)?;
        Ok(empty)
    }
}

#[cfg(test)]
impl RuleSummary<'_> {
    pub(super) fn admits_remote_desktop(&self, profiles: i32, active: i32) -> Result<bool> {
        let mut desktop = Desktop::default();
        desktop.record(self, profiles, active)?;
        desktop.reachable(active)
    }
}

/// Package rules do not apply to svchost. Windows can also expose a packaged
/// app rule with no package ID but an owner. Without local user conditions the
/// owner alone restricts the traffic (INetFwRule3::get_LocalUserOwner).
fn unrelated_app(
    packaged: bool,
    owner: &str,
    user_conditions: bool,
    network_service: bool,
) -> bool {
    packaged
        || (network_service && !user_conditions && !wildcard_field(owner) && owner != "S-1-5-20")
}

#[derive(Default)]
struct Profiles {
    scan: i32,
    default_allow: i32,
    off: bool,
}

fn rule_profiles(
    active: i32,
    mut read: impl FnMut(NET_FW_PROFILE_TYPE2) -> Result<(bool, NET_FW_ACTION, bool)>,
) -> Result<Profiles> {
    ensure!(active != 0);
    let mut profiles = Profiles::default();
    for profile in [
        NET_FW_PROFILE2_DOMAIN,
        NET_FW_PROFILE2_PRIVATE,
        NET_FW_PROFILE2_PUBLIC,
    ] {
        let (enabled, default, block_all) = read(profile)?;
        let here = active & profile.0 != 0;
        if !enabled {
            profiles.off |= here;
            // No rule can close this network. If only inactive networks are
            // left open after all blocks, reachable() must still say unknown.
            profiles.default_allow |= profile.0;
        } else if !block_all {
            profiles.scan |= profile.0;
            if default == NET_FW_ACTION_ALLOW {
                profiles.default_allow |= profile.0;
            } else {
                ensure!(default == NET_FW_ACTION_BLOCK);
            }
        }
    }
    ensure!(profiles.default_allow == 0 || profiles.default_allow & active != 0);
    Ok(profiles)
}

fn known_policy(state: NET_FW_MODIFY_STATE) -> bool {
    matches!(
        state,
        NET_FW_MODIFY_STATE_OK | NET_FW_MODIFY_STATE_INBOUND_BLOCKED
    )
}

impl Policy {
    pub(super) fn remote_desktop_reachable(&self) -> Result<bool> {
        // SAFETY: COM is initialised for the lifetime of the policy, products and rules.
        unsafe {
            ensure!(known_policy(self.policy.LocalPolicyModifyState()?));
            ensure!(!policy_rules()?);
            let products: INetFwProducts =
                CoCreateInstance(&NetFwProducts, None, CLSCTX_INPROC_SERVER)?;
            ensure!(products.Count()? == 0);
            let active = self.policy.CurrentProfileTypes()?;
            let profiles = rule_profiles(active, |profile| {
                let enabled = self.policy.get_FirewallEnabled(profile)?.as_bool();
                ensure!(!enabled || no_adapters(self.policy.get_ExcludedInterfaces(profile)?)?);
                Ok((
                    enabled,
                    self.policy.get_DefaultInboundAction(profile)?,
                    self.policy.get_BlockAllInboundTraffic(profile)?.as_bool(),
                ))
            })?;

            if profiles.off {
                return Ok(true);
            }
            // Default allow still yields to an explicit block on the same network.
            let mut desktop = Desktop {
                allowed: profiles.default_allow,
                ..Default::default()
            };
            let account = crate::steam::registry_string(
                HKEY_LOCAL_MACHINE,
                r"SYSTEM\CurrentControlSet\Services\TermService",
                "ObjectName",
            )
            .ok_or_else(|| anyhow!("could not read the Remote Desktop service account"))?;
            let network_service = account.eq_ignore_ascii_case(r"NT AUTHORITY\NetworkService");
            self.each_rule(|rule| {
                let enabled = rule.Enabled()?.as_bool();
                let direction = rule.Direction()?;
                let action = rule.Action()?;
                let protocol = rule.Protocol()?;
                if !enabled
                    || direction != NET_FW_RULE_DIR_IN
                    || ![NET_FW_IP_PROTOCOL_TCP.0, NET_FW_IP_PROTOCOL_ANY.0].contains(&protocol)
                {
                    return Ok(());
                }
                let service = rule.ServiceName()?.to_string();
                let service_specific = !wildcard_field(&service);
                if service_specific && !service.eq_ignore_ascii_case("TermService") {
                    return Ok(());
                }
                let app = rule.ApplicationName()?.to_string();
                let ports = if protocol == NET_FW_IP_PROTOCOL_TCP.0 {
                    rule.LocalPorts()?.to_string()
                } else {
                    String::new()
                };
                let extra: INetFwRule3 = rule.cast()?;
                let packaged = !wildcard_field(&extra.LocalAppPackageId()?.to_string());
                let owner = extra.LocalUserOwner()?.to_string();
                let users = !wildcard_field(&extra.LocalUserAuthorizedList()?.to_string());
                if unrelated_app(packaged, &owner, users, network_service) {
                    return Ok(());
                }
                let limited = users
                    || !wildcard_field(&owner)
                    || !no_adapters(rule.Interfaces()?)?
                    || extra.SecureFlags()? != 0
                    || !wildcard_field(&rule.LocalAddresses()?.to_string())
                    || !wildcard_field(&rule.RemoteAddresses()?.to_string())
                    || (protocol == NET_FW_IP_PROTOCOL_TCP.0
                        && !wildcard_field(&rule.RemotePorts()?.to_string()))
                    || !rule
                        .InterfaceTypes()?
                        .to_string()
                        .eq_ignore_ascii_case("All")
                    || !wildcard_field(&extra.RemoteUserAuthorizedList()?.to_string())
                    || !wildcard_field(&extra.RemoteMachineAuthorizedList()?.to_string());
                let summary = RuleSummary {
                    limited,
                    enabled,
                    direction,
                    action,
                    protocol,
                    profiles: rule.Profiles()?,
                    app_name: Some(&app),
                    local_ports: Some(&ports),
                    for_others: service_specific,
                    ..Default::default()
                };
                desktop.record(&summary, profiles.scan, active)
            })?;
            desktop.reachable(active)
        }
    }
}

#[cfg(test)]
mod masks {
    use super::*;

    #[test]
    fn a_matching_block_wins_over_the_allow_on_each_profile() {
        let private = NET_FW_PROFILE2_PRIVATE.0;
        let public = NET_FW_PROFILE2_PUBLIC.0;
        let both = private | public;
        let allow = RuleSummary {
            enabled: true,
            direction: NET_FW_RULE_DIR_IN,
            action: NET_FW_ACTION_ALLOW,
            protocol: NET_FW_IP_PROTOCOL_TCP.0,
            profiles: both,
            local_ports: Some("3389"),
            app_name: Some(r"%SystemRoot%\system32\svchost.exe"),
            for_others: true,
            ..Default::default()
        };
        let block = RuleSummary {
            action: NET_FW_ACTION_BLOCK,
            local_ports: Some("3300-3400"),
            app_name: None,
            for_others: false,
            ..allow
        };
        let on = |active, rules: &[RuleSummary<'_>]| -> Result<bool> {
            let mut desktop = Desktop::default();
            for rule in rules {
                desktop.record(rule, both, active)?;
            }
            desktop.reachable(active)
        };
        let reachable = |rules: &[RuleSummary<'_>]| on(both, rules);
        // An exception on both profiles is still open on public if only private is blocked.
        let private_block = RuleSummary {
            profiles: private,
            ..block
        };
        assert!(on(private, &[allow, private_block]).is_err());
        assert!(!reachable(&[allow, block]).unwrap());
        assert!(!reachable(&[block, allow]).unwrap());
        assert!(reachable(&[allow]).unwrap());
        assert!(
            !reachable(&[
                allow,
                RuleSummary {
                    action: NET_FW_ACTION_BLOCK,
                    ..allow
                }
            ])
            .unwrap()
        );
        assert!(
            reachable(&[
                allow,
                RuleSummary {
                    app_name: Some("example.exe"),
                    ..block
                }
            ])
            .unwrap()
        );
        assert!(
            reachable(&[
                allow,
                RuleSummary {
                    profiles: public,
                    ..block
                }
            ])
            .unwrap()
        );
        assert!(
            reachable(&[
                allow,
                RuleSummary {
                    limited: true,
                    ..block
                }
            ])
            .is_err()
        );
    }

    #[test]
    fn offline_or_an_uncertain_inactive_profile_cannot_prove_the_firewall_closed() {
        let private = NET_FW_PROFILE2_PRIVATE.0;
        let closed = (true, NET_FW_ACTION_BLOCK, false);
        assert!(rule_profiles(0, |_| Ok(closed)).is_err());
        for public in [
            None,
            Some((false, NET_FW_ACTION_BLOCK, false)),
            Some((true, NET_FW_ACTION_ALLOW, false)),
        ] {
            assert!(
                rule_profiles(private, |profile| {
                    if profile == NET_FW_PROFILE2_PUBLIC {
                        public.ok_or_else(|| anyhow!("unreadable"))
                    } else {
                        Ok(closed)
                    }
                })
                .is_err()
            );
        }
        let all = rule_profiles(private, |_| Ok(closed)).unwrap();
        assert_eq!(
            all.scan,
            private | NET_FW_PROFILE2_PUBLIC.0 | NET_FW_PROFILE2_DOMAIN.0
        );
    }
}

#[cfg(test)]
mod tests;
