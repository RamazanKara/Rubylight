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
        if wildcard_field(ports) {
            // A service-wide exception is not evidence that the listener is closed.
            ensure!(!rule.for_others && wildcard_field(app));
        } else {
            // Windows also has symbolic ports. Don't guess their meaning.
            for entry in ports.split(',') {
                let (lo, hi) = entry.split_once('-').unwrap_or((entry, entry));
                ensure!(lo.trim().parse::<u16>()? <= hi.trim().parse::<u16>()?);
            }
            if !lists(ports, 3389) {
                return Ok(());
            }
        }
        ensure!(networks & active != 0 && !rule.limited);
        match rule.action {
            NET_FW_ACTION_ALLOW => self.allowed |= networks,
            NET_FW_ACTION_BLOCK => self.blocked |= networks,
            _ => anyhow::bail!("unrecognised firewall action"),
        }
        Ok(())
    }

    fn reachable(&self, active: i32) -> Result<bool> {
        let open = self.allowed & !self.blocked;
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
        let empty = interfaces.Anonymous.Anonymous.vt == VT_EMPTY;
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

/// A disabled or open profile can become active on the next network. Only
/// profiles that block all inbound traffic can safely be omitted from the rule scan.
fn rule_profiles(
    active: i32,
    mut read: impl FnMut(NET_FW_PROFILE_TYPE2) -> Result<(bool, NET_FW_ACTION, bool)>,
) -> Result<i32> {
    ensure!(active != 0);
    let mut profiles = 0;
    for profile in [
        NET_FW_PROFILE2_DOMAIN,
        NET_FW_PROFILE2_PRIVATE,
        NET_FW_PROFILE2_PUBLIC,
    ] {
        let (enabled, default, block_all) = read(profile)?;
        ensure!(enabled && default == NET_FW_ACTION_BLOCK);
        if !block_all {
            profiles |= profile.0;
        }
    }
    Ok(profiles)
}

impl Policy {
    pub(super) fn remote_desktop_reachable(&self) -> Result<bool> {
        // SAFETY: COM is initialised for the lifetime of the policy, products and rules.
        unsafe {
            ensure!(self.policy.LocalPolicyModifyState()? == NET_FW_MODIFY_STATE_OK);
            ensure!(!policy_rules()?);
            let products: INetFwProducts =
                CoCreateInstance(&NetFwProducts, None, CLSCTX_INPROC_SERVER)?;
            ensure!(products.Count()? == 0);
            let active = self.policy.CurrentProfileTypes()?;
            let profiles = rule_profiles(active, |profile| {
                Ok((
                    self.policy.get_FirewallEnabled(profile)?.as_bool()
                        && no_adapters(self.policy.get_ExcludedInterfaces(profile)?)?,
                    self.policy.get_DefaultInboundAction(profile)?,
                    self.policy.get_BlockAllInboundTraffic(profile)?.as_bool(),
                ))
            })?;

            // Read only relevant fields. Unlike a best-effort list of host rules, no failed
            // getter, cast or partial enumeration may produce a negative answer here.
            let mut desktop = Desktop::default();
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
                if !wildcard_field(&service) && !service.eq_ignore_ascii_case("TermService") {
                    return Ok(());
                }
                let app = rule.ApplicationName()?.to_string();
                let ports = if protocol == NET_FW_IP_PROTOCOL_TCP.0 {
                    rule.LocalPorts()?.to_string()
                } else {
                    String::new()
                };
                let extra: INetFwRule3 = rule.cast()?;
                let limited = !no_adapters(rule.Interfaces()?)?
                    || extra.SecureFlags()? != 0
                    || !wildcard_field(&rule.LocalAddresses()?.to_string())
                    || !wildcard_field(&rule.RemoteAddresses()?.to_string())
                    || (protocol == NET_FW_IP_PROTOCOL_TCP.0
                        && !wildcard_field(&rule.RemotePorts()?.to_string()))
                    || !rule
                        .InterfaceTypes()?
                        .to_string()
                        .eq_ignore_ascii_case("All")
                    || !wildcard_field(&extra.LocalAppPackageId()?.to_string())
                    || !wildcard_field(&extra.LocalUserOwner()?.to_string())
                    || !wildcard_field(&extra.LocalUserAuthorizedList()?.to_string())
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
                    for_others: !service.is_empty(),
                    ..Default::default()
                };
                desktop.record(&summary, profiles, active)
            })?;
            desktop.reachable(active)
        }
    }
}

#[cfg(test)]
mod tests {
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
            all,
            private | NET_FW_PROFILE2_PUBLIC.0 | NET_FW_PROFILE2_DOMAIN.0
        );
    }
}
