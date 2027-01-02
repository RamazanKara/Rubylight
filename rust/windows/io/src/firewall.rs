//! Windows Firewall rules that keep Moonlight from reaching the host. The
//! installer allows the host on every network, but a block rule (left when
//! Windows' "allow access" prompt was dismissed, for instance on a network
//! marked public) overrides any allow rule, and restoring the firewall's
//! defaults removes the installer's. [`allow`] puts both right when asked. A
//! rule somebody narrowed, to a port, an address or another network, was made
//! on purpose and stays.

mod desktop;

use anyhow::{Result, anyhow, bail, ensure};
use butterpollo_config::config::Ports;
use std::path::Path;
use windows::{
    Win32::{
        Foundation::{VARIANT_FALSE, VARIANT_TRUE},
        NetworkManagement::WindowsFirewall::*,
        System::{Com::*, Ole::IEnumVARIANT, Variant::*},
    },
    core::{BSTR, Interface},
};

/// What [`problems`] says where no rule made on this PC helps. Both name their own remedy.
pub const BLOCKS_ALL: &str = "Windows Firewall blocks all incoming connections on this network. Turn that off in Windows Security > Firewall & network protection, for the network marked active";
pub const MANAGED: &str = "Your organization manages Windows Firewall on this PC, so rules made here have no effect. Ask its administrator to allow Rubylight";
/// Nothing blocks the host, but nothing lets it through either.
const NO_RULE: &str =
    "No Windows Firewall rule allows incoming connections to the host on this network";
/// The name setup gives its rule, so that uninstalling removes this one too.
const RULE: &str = "Rubylight";
/// Between the names of several rules in the one sentence about them.
const AND: &str = "\", \"";

/// What stands in the way of streams, as sentences without their full stop.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Problems {
    /// Why no device gets through.
    pub blocked: Option<String>,
    /// [`allow`] puts that right.
    pub allowable: bool,
    /// Rules for less than the whole host that still block something every stream needs.
    pub narrower: Option<String>,
}

struct ComUninit(bool);
impl Drop for ComUninit {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: pairs with CoInitializeEx returning S_OK or S_FALSE on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn expand_env_path(text: &str) -> String {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    if !text.contains('%') {
        return text.to_owned();
    }
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `wide` is NUL-terminated; two-call buffer sizing reads only into `out`.
    unsafe {
        let len = ExpandEnvironmentStringsW(windows::core::PCWSTR(wide.as_ptr()), None);
        if len == 0 {
            return text.to_owned();
        }
        let mut out = vec![0u16; len as usize];
        let written =
            ExpandEnvironmentStringsW(windows::core::PCWSTR(wide.as_ptr()), Some(&mut out));
        if written == 0 || written as usize > out.len() {
            return text.to_owned();
        }
        String::from_utf16_lossy(&out[..written.saturating_sub(1) as usize])
    }
}

fn wildcard_field(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty() || trimmed == "*"
}

/// Windows makes one rule for TCP and one for UDP with the same name: it is said once.
fn once(names: &mut Vec<String>, name: &str) {
    if !names.iter().any(|known| known == name) {
        names.push(name.to_owned());
    }
}

/// Whether a rule for `app_name` is for this program and no other.
fn names(app_name: Option<&str>, program_lower: &str) -> bool {
    app_name.is_some_and(|name| expand_env_path(name.trim()).to_lowercase() == program_lower)
}

/// The ports every stream needs, with their protocol. The console's and the microphone's may be
/// closed on purpose.
fn needed_with(base_port: u16, native: bool) -> Vec<(i32, u16)> {
    let ports = Ports::from_base(base_port);
    let (tcp, udp) = (NET_FW_IP_PROTOCOL_TCP.0, NET_FW_IP_PROTOCOL_UDP.0);
    let mut list = vec![
        (tcp, ports.https),
        (tcp, ports.http),
        (tcp, ports.rtsp),
        (udp, ports.video),
        (udp, ports.control),
        (udp, ports.audio),
    ];
    if native {
        list.push((udp, ports.https));
    }
    list
}

/// Whether a rule's list, such as `47989,48000-48010`, has the port in it.
fn lists(list: &str, port: u16) -> bool {
    list.split(',').any(|entry| {
        let (from, to) = entry.split_once('-').unwrap_or((entry, entry));
        from.trim().parse::<u16>().is_ok_and(|from| from <= port)
            && to.trim().parse::<u16>().is_ok_and(|to| port <= to)
    })
}

/// What a rule means for the host on the networks this PC is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    /// Blocks this program, all of it, and no other one. Windows leaves such rules when its
    /// question was dismissed, so these are the ones [`allow`] turns off.
    ShutsOut,
    /// Blocks every program.
    ShutsOutAll,
    /// Blocks part of what streams need, as somebody wanted it.
    Narrower,
    LetsIn,
}

#[derive(Clone, Copy, Default)]
struct RuleSummary<'a> {
    name: &'a str,
    direction: NET_FW_RULE_DIRECTION,
    enabled: bool,
    profiles: i32,
    action: NET_FW_ACTION,
    protocol: i32,
    app_name: Option<&'a str>,
    local_ports: Option<&'a str>,
    remote_addresses: Option<&'a str>,
    /// Only for some network adapters, addresses of this PC or ports of the other side.
    limited: bool,
    /// For a Store app, a service or a user. Without a program it reads like one for all of them,
    /// and every PC has dozens.
    for_others: bool,
}

impl RuleSummary<'_> {
    fn covers(&self, (protocol, port): (i32, u16)) -> bool {
        (self.protocol == protocol || self.protocol == NET_FW_IP_PROTOCOL_ANY.0)
            && self
                .local_ports
                .is_none_or(|list| wildcard_field(list) || lists(list, port))
    }

    /// What this rule does to the program on the networks in `profiles`. None: nothing.
    fn effect(&self, program_lower: &str, profiles: i32, needed: &[(i32, u16)]) -> Option<Effect> {
        let own = names(self.app_name, program_lower);
        // Empty ApplicationName matches all programs.
        let every_program = self.app_name.is_none_or(|name| name.trim().is_empty());
        if self.direction != NET_FW_RULE_DIR_IN
            || !self.enabled
            || self.profiles & profiles == 0
            || !(own || (every_program && !self.for_others))
            || !needed.iter().any(|&port| self.covers(port))
        {
            return None;
        }
        let any_port = self.local_ports.is_none_or(wildcard_field);
        let any_remote = self.remote_addresses.is_none_or(wildcard_field);
        let home = any_remote
            || self.remote_addresses.is_some_and(|list| {
                list.split(',')
                    .any(|at| at.trim().to_lowercase().starts_with("localsubnet"))
            });
        match self.action {
            NET_FW_ACTION_BLOCK if any_port && any_remote && !self.limited && !self.for_others => {
                Some(if own {
                    Effect::ShutsOut
                } else {
                    Effect::ShutsOutAll
                })
            }
            NET_FW_ACTION_BLOCK if home => Some(Effect::Narrower),
            // Whoever allowed this program or these ports only from some addresses meant it so.
            // All ports from one address, for every program, is not about streams.
            NET_FW_ACTION_ALLOW if home || own || !any_port => Some(Effect::LetsIn),
            _ => None,
        }
    }
}

struct FirewallTracker {
    enabled_profiles: i32,
    blocking_profiles: i32,
    block_all_profiles: i32,
    needed: Vec<(i32, u16)>,
    /// The networks where a rule lets each needed port through.
    allowed: Vec<i32>,
    /// The rules that shut the host out, by name, and whether all of them are for it alone.
    shut_out: Vec<String>,
    only_own: bool,
    narrower: Vec<String>,
}

impl FirewallTracker {
    fn new_with(
        base_port: u16,
        enabled_profiles: i32,
        blocking_profiles: i32,
        block_all_profiles: i32,
        native: bool,
    ) -> Self {
        let needed = needed_with(base_port, native);
        let allowed = vec![0; needed.len()];
        Self {
            enabled_profiles,
            blocking_profiles,
            block_all_profiles,
            needed,
            allowed,
            shut_out: Vec::new(),
            only_own: true,
            narrower: Vec::new(),
        }
    }

    fn record(&mut self, rule: &RuleSummary<'_>, program_lower: &str) {
        let Some(effect) = rule.effect(program_lower, self.enabled_profiles, &self.needed) else {
            return;
        };
        match effect {
            Effect::ShutsOut | Effect::ShutsOutAll => {
                self.only_own &= effect == Effect::ShutsOut;
                once(&mut self.shut_out, rule.name);
            }
            Effect::Narrower => once(&mut self.narrower, rule.name),
            Effect::LetsIn => {
                let open = rule.profiles & self.enabled_profiles & !self.block_all_profiles;
                for (allowed, &port) in self.allowed.iter_mut().zip(&self.needed) {
                    if rule.covers(port) {
                        *allowed |= open;
                    }
                }
            }
        }
    }

    fn finish(self) -> Problems {
        if self.block_all_profiles != 0 {
            return Problems {
                blocked: Some(BLOCKS_ALL.into()),
                ..Problems::default()
            };
        }
        let missing_allow = self
            .allowed
            .iter()
            .any(|open| open & self.blocking_profiles != self.blocking_profiles);
        let blocked = if self.shut_out.is_empty() {
            missing_allow.then(|| NO_RULE.into())
        } else {
            Some(format!(
                "Windows Firewall rule \"{}\" blocks incoming connections to the host",
                self.shut_out.join(AND)
            ))
        };
        Problems {
            allowable: self.only_own && blocked.is_some(),
            blocked,
            narrower: (!self.narrower.is_empty()).then(|| {
                format!(
                    "Windows Firewall rule \"{}\" blocks some connections that streams need",
                    self.narrower.join(AND)
                )
            }),
        }
    }
}

/// Where company policy decides, no rule of this PC is to blame and none helps.
fn where_managed(found: Problems, managed: bool) -> Problems {
    if !managed || found.blocked.is_none() {
        return found;
    }
    Problems {
        blocked: Some(MANAGED.into()),
        ..Problems::default()
    }
}

/// Reads what `rule` says. None where Windows can't tell.
fn read<T>(rule: &INetFwRule, visit: impl FnOnce(&RuleSummary<'_>) -> T) -> Option<T> {
    let text = |field: windows::core::Result<BSTR>| field.ok().map(|text| text.to_string());
    let set = |field: windows::core::Result<BSTR>| {
        field.is_ok_and(|text| !wildcard_field(&text.to_string()))
    };
    // SAFETY: COM is initialised for as long as anybody has the rule.
    unsafe {
        let name = text(rule.Name()).unwrap_or_default();
        let app_name = text(rule.ApplicationName());
        let local_ports = text(rule.LocalPorts());
        let remote_addresses = text(rule.RemoteAddresses());
        Some(visit(&RuleSummary {
            name: &name,
            direction: rule.Direction().ok()?,
            enabled: rule.Enabled().ok()?.as_bool(),
            profiles: rule.Profiles().ok()?,
            action: rule.Action().ok()?,
            protocol: rule.Protocol().ok()?,
            app_name: app_name.as_deref(),
            local_ports: local_ports.as_deref(),
            remote_addresses: remote_addresses.as_deref(),
            limited: set(rule.LocalAddresses())
                || set(rule.RemotePorts())
                || rule.InterfaceTypes().is_ok_and(|types| types != "All"),
            for_others: set(rule.ServiceName())
                || rule.cast::<INetFwRule3>().is_ok_and(|rule| {
                    set(rule.LocalAppPackageId())
                        || set(rule.LocalUserOwner())
                        || set(rule.LocalUserAuthorizedList())
                }),
        }))
    }
}

/// An inbound rule for all of `program`'s connections on every network. Windows doesn't know it yet.
fn whole_rule(name: &str, program: &Path, action: NET_FW_ACTION) -> Result<INetFwRule> {
    // SAFETY: COM is initialised for as long as the caller has the rule.
    unsafe {
        let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
        rule.SetName(&BSTR::from(name))?;
        rule.SetApplicationName(&BSTR::from(program.to_string_lossy().as_ref()))?;
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(action)?;
        make_whole(&rule)?;
        Ok(rule)
    }
}

/// Turns `rule` on for every port and every network. Whose addresses it is for stays.
fn make_whole(rule: &INetFwRule) -> Result<()> {
    // SAFETY: COM is initialised for as long as anybody has the rule.
    unsafe {
        // Windows refuses "any protocol" while there are ports, and ports with "any protocol".
        if rule.Protocol()? != NET_FW_IP_PROTOCOL_ANY.0 {
            rule.SetLocalPorts(&BSTR::from("*"))?;
            rule.SetRemotePorts(&BSTR::from("*"))?;
            rule.SetProtocol(NET_FW_IP_PROTOCOL_ANY.0)?;
        }
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetEnabled(VARIANT_TRUE)?;
    }
    Ok(())
}

/// Extracts an [`INetFwRule`] only when `variant` carries a `VT_DISPATCH` object.
///
/// # Safety
/// `variant` must be an initialized Win32 `VARIANT`.
unsafe fn variant_rule(variant: &VARIANT) -> Option<INetFwRule> {
    // SAFETY: Reading the tag `vt` on a valid `VARIANT` is always safe; `pdispVal` is read only
    // when `vt == VT_DISPATCH`.
    unsafe {
        if variant.Anonymous.Anonymous.vt != VT_DISPATCH {
            return None;
        }
        variant
            .Anonymous
            .Anonymous
            .Anonymous
            .pdispVal
            .as_ref()
            .and_then(|dispatch| dispatch.cast::<INetFwRule>().ok())
    }
}

/// Windows Firewall's settings, with COM on this thread for as long as they are in use.
struct Policy {
    policy: INetFwPolicy2,
    // Last, so that COM goes after the policy.
    _com: ComUninit,
}

impl Policy {
    fn open() -> Result<Self> {
        // SAFETY: COM is initialised on this thread (and uninitialised strictly when CoInitializeEx
        // returned S_OK or S_FALSE) before the policy is created, and outlives it.
        unsafe {
            let init = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _com = ComUninit(
                init == windows::Win32::Foundation::S_OK
                    || init == windows::Win32::Foundation::S_FALSE,
            );
            let policy = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
            Ok(Self { policy, _com })
        }
    }

    fn each_rule(&self, mut visit: impl FnMut(&INetFwRule) -> Result<()>) -> Result<()> {
        // SAFETY: COM is initialised for as long as `self` lives, and each enumerated VARIANT is
        // tag-checked before VariantClear.
        unsafe {
            let items: IEnumVARIANT = self.policy.Rules()?._NewEnum()?.cast()?;
            loop {
                let mut item = [VARIANT::default()];
                let mut fetched = 0;
                let status = items.Next(&mut item, &mut fetched);
                let rule = variant_rule(&item[0]);
                VariantClear(&mut item[0])?;
                status.ok()?;
                if status == windows::Win32::Foundation::S_FALSE && fetched == 0 {
                    return Ok(());
                }
                ensure!(status == windows::Win32::Foundation::S_OK && fetched == 1);
                visit(&rule.ok_or_else(|| anyhow!("unreadable firewall rule"))?)?;
            }
        }
    }

    /// The networks this PC is on, as bits of `NET_FW_PROFILE_TYPE2`: where the firewall is on, and
    /// of those where it blocks what no rule allows and where it blocks everything.
    fn networks(&self) -> Result<[i32; 3]> {
        let [mut enabled, mut blocking, mut block_all] = [0i32; 3];
        // SAFETY: COM is initialised for as long as `self` lives.
        unsafe {
            let active = self.policy.CurrentProfileTypes()?;
            for profile in [
                NET_FW_PROFILE2_DOMAIN,
                NET_FW_PROFILE2_PRIVATE,
                NET_FW_PROFILE2_PUBLIC,
            ] {
                if active & profile.0 != 0 && self.policy.get_FirewallEnabled(profile)?.as_bool() {
                    enabled |= profile.0;
                    if self
                        .policy
                        .get_BlockAllInboundTraffic(profile)
                        .is_ok_and(|b| b.as_bool())
                    {
                        block_all |= profile.0;
                        blocking |= profile.0;
                    } else if self.policy.get_DefaultInboundAction(profile)
                        == Ok(NET_FW_ACTION_BLOCK)
                    {
                        blocking |= profile.0;
                    }
                }
            }
        }
        Ok([enabled, blocking, block_all])
    }

    /// Whether company policy decides here, so that Windows ignores rules made on this PC.
    fn managed(&self) -> bool {
        // SAFETY: COM is initialised for as long as `self` lives.
        let state = unsafe { self.policy.LocalPolicyModifyState() };
        state == Ok(NET_FW_MODIFY_STATE_GP_OVERRIDE)
    }

    fn problems(&self, program: &Path, base_port: u16, native: bool) -> Result<Problems> {
        let [enabled, blocking, block_all] = self.networks()?;
        if enabled == 0 {
            return Ok(Problems::default());
        }
        let program = lower(program);
        let mut tracker =
            FirewallTracker::new_with(base_port, enabled, blocking, block_all, native);
        self.each_rule(|rule| {
            read(rule, |rule| tracker.record(rule, &program));
            Ok(())
        })?;
        Ok(where_managed(tracker.finish(), self.managed()))
    }

    /// Turns off the rules that shut out `program` and nothing else, and adds their names to `off`.
    fn unblock(
        &self,
        program: &Path,
        base_port: u16,
        native: bool,
        off: &mut Vec<String>,
    ) -> Result<()> {
        let [enabled, ..] = self.networks()?;
        let (program, needed) = (lower(program), needed_with(base_port, native));
        self.each_rule(|rule| {
            let found = read(rule, |rule| {
                (rule.effect(&program, enabled, &needed) == Some(Effect::ShutsOut))
                    .then(|| rule.name.to_owned())
            });
            if let Some(name) = found.flatten() {
                // SAFETY: COM is initialised for as long as `self` lives, and with it the rule.
                unsafe { rule.SetEnabled(VARIANT_FALSE)? };
                tracing::info!(rule = %name, "Turned off a Windows Firewall rule, as asked");
                once(off, &name);
            }
            Ok(())
        })
    }

    /// Lets `program` in with setup's rule. One that is there but turned off or narrowed is made
    /// whole again, so there is never a second one.
    fn permit(&self, program: &Path) -> Result<()> {
        let lower = lower(program);
        let mut there = false;
        self.each_rule(|rule| {
            let setups = read(rule, |rule| {
                rule.name == RULE
                    && names(rule.app_name, &lower)
                    && rule.direction == NET_FW_RULE_DIR_IN
                    && rule.action == NET_FW_ACTION_ALLOW
            });
            if !there && setups == Some(true) {
                make_whole(rule)?;
                there = true;
            }
            Ok(())
        })?;
        if !there {
            let rule = whole_rule(RULE, program, NET_FW_ACTION_ALLOW)?;
            // SAFETY: COM is initialised for as long as `self` lives, and the rule is complete.
            unsafe { self.policy.Rules()?.Add(&rule)? };
        }
        tracing::info!(
            rule = RULE,
            "Windows Firewall has Rubylight's own rule again"
        );
        Ok(())
    }
}

fn lower(program: &Path) -> String {
    program.to_string_lossy().to_lowercase()
}

/// What Windows Firewall does to inbound streams for `program` on the networks the PC is on now,
/// with the ports that follow from `base_port`. Nothing when the firewall is off or lets them in.
pub fn problems(program: &Path, base_port: u16) -> Result<Problems> {
    problems_with_play(program, base_port, false)
}

pub fn problems_with_play(program: &Path, base_port: u16, native: bool) -> Result<Problems> {
    Policy::open()?.problems(program, base_port, native)
}

/// Whether Windows Firewall lets other PCs reach Remote Desktop on the networks this PC is on.
pub fn remote_desktop_reachable() -> Result<bool> {
    Policy::open()?.remote_desktop_reachable()
}

/// Lets `program` through, because somebody asked: the rules that shut out this program and nothing
/// else are turned off, and where nothing allows it then, setup's rule does. Every other rule stays
/// as it is, and where that would not be enough, so do these. Needs administrator rights. `off`
/// gets the names of the rules it turned off, also when it fails after them.
pub fn allow(program: &Path, base_port: u16, native: bool, off: &mut Vec<String>) -> Result<()> {
    let firewall = Policy::open()?;
    ensure!(!firewall.managed(), MANAGED);
    if let Problems {
        allowable: false,
        blocked: Some(reason),
        ..
    } = firewall.problems(program, base_port, native)?
    {
        bail!(reason);
    }
    firewall
        .unblock(program, base_port, native, off)
        .map_err(|error| {
            anyhow!("Windows did not let Rubylight switch off the rule that blocks it: {error:#}")
        })?;
    if firewall
        .problems(program, base_port, native)?
        .blocked
        .as_deref()
        == Some(NO_RULE)
    {
        firewall
            .permit(program)
            .map_err(|error| anyhow!("Windows did not let Rubylight add its rule: {error:#}"))?;
    }
    match firewall.problems(program, base_port, native)?.blocked {
        Some(reason) => bail!(reason),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = r"c:\program files\butterpollo\butterpollo.exe";
    const BASE_PORT: u16 = 47989;
    const PRIVATE: i32 = NET_FW_PROFILE2_PRIVATE.0;
    const PUBLIC: i32 = NET_FW_PROFILE2_PUBLIC.0;
    const TCP: i32 = NET_FW_IP_PROTOCOL_TCP.0;
    const UDP: i32 = NET_FW_IP_PROTOCOL_UDP.0;

    /// A rule for all of the program, on every network.
    fn whole(name: &str, action: NET_FW_ACTION) -> RuleSummary<'_> {
        RuleSummary {
            name,
            direction: NET_FW_RULE_DIR_IN,
            enabled: true,
            profiles: NET_FW_PROFILE2_ALL.0,
            action,
            protocol: NET_FW_IP_PROTOCOL_ANY.0,
            app_name: Some(PROGRAM),
            local_ports: Some("*"),
            remote_addresses: Some("*"),
            limited: false,
            for_others: false,
        }
    }

    fn effect(rule: &RuleSummary<'_>) -> Option<Effect> {
        rule.effect(PROGRAM, PRIVATE, &needed_with(BASE_PORT, false))
    }

    fn blocked_by(rule: &str) -> String {
        format!("Windows Firewall rule \"{rule}\" blocks incoming connections to the host")
    }

    /// What is in the way on a private network that blocks what no rule allows.
    fn at_home(rules: &[RuleSummary<'_>]) -> Problems {
        let mut tracker = FirewallTracker::new_with(BASE_PORT, PRIVATE, PRIVATE, 0, false);
        for rule in rules {
            tracker.record(rule, PROGRAM);
        }
        tracker.finish()
    }

    #[test]
    fn remote_desktop_service_with_all_ports_cannot_prove_the_firewall_closed() {
        for app_name in [None, Some(r"%SystemRoot%\system32\svchost.exe")] {
            let service = RuleSummary {
                protocol: TCP,
                app_name,
                local_ports: Some("*"),
                for_others: true,
                ..whole("Remote Desktop", NET_FW_ACTION_ALLOW)
            };
            assert!(service.admits_remote_desktop(PRIVATE, PRIVATE).is_err());
        }
    }

    #[test]
    fn only_an_open_rule_for_its_port_or_for_everything_lets_others_in_to_remote_desktop() {
        // As Windows has it, off until somebody allows Remote Desktop from outside.
        let windows = RuleSummary {
            enabled: false,
            protocol: TCP,
            app_name: Some(r"%SystemRoot%\system32\svchost.exe"),
            local_ports: Some("3389"),
            for_others: true,
            ..whole("Remote Desktop", NET_FW_ACTION_ALLOW)
        };
        let on = RuleSummary {
            enabled: true,
            ..windows
        };
        let everything = RuleSummary {
            app_name: None,
            ..whole("All", NET_FW_ACTION_ALLOW)
        };
        assert!(on.admits_remote_desktop(PUBLIC, PRIVATE).is_err());
        assert!(on.admits_remote_desktop(PUBLIC, 0).is_err());
        assert!(
            RuleSummary {
                for_others: true,
                ..everything
            }
            .admits_remote_desktop(PRIVATE, PRIVATE)
            .is_err()
        );
        for (rule, admits) in [
            (windows, false),
            (on, true),
            (
                RuleSummary {
                    profiles: PUBLIC,
                    ..on
                },
                false,
            ),
            (
                RuleSummary {
                    protocol: UDP,
                    ..on
                },
                false,
            ),
            (
                RuleSummary {
                    action: NET_FW_ACTION_BLOCK,
                    ..on
                },
                false,
            ),
            (
                RuleSummary {
                    local_ports: Some("3000-4000"),
                    app_name: None,
                    ..on
                },
                true,
            ),
            (everything, true),
            (whole("Another program", NET_FW_ACTION_ALLOW), false),
        ] {
            assert_eq!(
                rule.admits_remote_desktop(PRIVATE, PRIVATE).unwrap(),
                admits,
                "{} {:?}",
                rule.name,
                rule.local_ports
            );
        }
    }

    #[test]
    fn firewall_rule_matcher_handles_env_vars_block_all_and_port_restrictions() {
        let allow = whole("Rubylight", NET_FW_ACTION_ALLOW);
        assert_eq!(
            effect(&RuleSummary {
                app_name: Some(r"%ProgramFiles%\Butterpollo\butterpollo.exe"),
                ..allow
            }),
            Some(Effect::LetsIn)
        );
        assert_eq!(
            effect(&RuleSummary {
                app_name: None,
                local_ports: None,
                remote_addresses: None,
                ..whole("everything", NET_FW_ACTION_BLOCK)
            }),
            Some(Effect::ShutsOutAll)
        );
        assert_eq!(
            effect(&RuleSummary {
                protocol: TCP,
                local_ports: Some("80"),
                ..allow
            }),
            None
        );
        // All of a single device's traffic, for every program: that is not about streams.
        assert_eq!(
            effect(&RuleSummary {
                app_name: None,
                remote_addresses: Some("192.168.1.99"),
                ..allow
            }),
            None
        );
    }

    #[test]
    fn only_what_windows_leaves_behind_is_blamed_and_turned_off() {
        let allow = whole("Rubylight", NET_FW_ACTION_ALLOW);
        let block = whole("butterpollo.exe", NET_FW_ACTION_BLOCK);
        // Its question, dismissed: every TCP port and every UDP port, on the network of that moment.
        for protocol in [TCP, UDP] {
            let rule = RuleSummary {
                protocol,
                profiles: PRIVATE,
                ..block
            };
            assert_eq!(effect(&rule), Some(Effect::ShutsOut));
            let found = at_home(&[allow, rule]);
            assert!(found.allowable);
            assert_eq!(found.blocked, Some(blocked_by("butterpollo.exe")));
        }
        // Somebody's own: the console's port, a guest network, public networks only, one that is off.
        for rule in [
            RuleSummary {
                protocol: TCP,
                local_ports: Some("47990"),
                ..block
            },
            RuleSummary {
                remote_addresses: Some("192.168.50.0/255.255.255.0"),
                ..block
            },
            RuleSummary {
                profiles: PUBLIC,
                ..block
            },
            RuleSummary {
                enabled: false,
                ..block
            },
        ] {
            assert_eq!(effect(&rule), None);
            assert_eq!(at_home(&[allow, rule]), Problems::default());
        }
        // These do keep devices away. They are named, but nobody is sent to turn them off.
        for rule in [
            RuleSummary {
                protocol: TCP,
                local_ports: Some("80, 47980-47990"),
                ..block
            },
            RuleSummary {
                remote_addresses: Some("LocalSubnet"),
                ..block
            },
            RuleSummary {
                limited: true,
                ..block
            },
        ] {
            let found = at_home(&[allow, rule]);
            assert_eq!(found.blocked, None);
            assert!(!found.allowable);
            assert_eq!(
                found.narrower.as_deref(),
                Some(
                    "Windows Firewall rule \"butterpollo.exe\" blocks some connections that streams need"
                )
            );
        }
    }

    #[test]
    fn rules_with_the_same_name_are_named_once() {
        let rule = whole("butterpollo.exe", NET_FW_ACTION_BLOCK);
        let other = whole("Rubylight", NET_FW_ACTION_BLOCK);
        assert_eq!(
            at_home(&[rule, rule, other, rule]).blocked,
            Some(blocked_by("butterpollo.exe\", \"Rubylight"))
        );
    }

    #[test]
    fn a_rule_for_a_store_app_a_service_or_a_user_says_nothing_about_the_host() {
        let others = |name, action| RuleSummary {
            app_name: None,
            for_others: true,
            ..whole(name, action)
        };
        let found = at_home(&[others("Movies", NET_FW_ACTION_ALLOW)]);
        assert_eq!(found.blocked.as_deref(), Some(NO_RULE));
        let allow = whole("Rubylight", NET_FW_ACTION_ALLOW);
        let found = at_home(&[allow, others("Movies", NET_FW_ACTION_BLOCK)]);
        assert_eq!(found, Problems::default());
    }

    #[test]
    fn an_allow_rule_narrowed_on_purpose_is_enough() {
        let allow = whole("Rubylight", NET_FW_ACTION_ALLOW);
        let home = RuleSummary {
            remote_addresses: Some("LocalSubnet,100.64.0.0/255.192.0.0"),
            ..allow
        };
        let everybodys = RuleSummary {
            app_name: None,
            ..home
        };
        let one_device = RuleSummary {
            remote_addresses: Some("192.168.1.99"),
            ..allow
        };
        for rule in [home, everybodys, one_device] {
            assert_eq!(at_home(&[rule]), Problems::default());
        }
        // Rules for the ports alone, as other hosts' guides describe them.
        let tcp = RuleSummary {
            app_name: None,
            protocol: TCP,
            local_ports: Some("47984,47989,48010"),
            ..allow
        };
        let udp = RuleSummary {
            protocol: UDP,
            local_ports: Some("47998-48000"),
            ..tcp
        };
        assert_eq!(at_home(&[tcp, udp]), Problems::default());
        let no_sound = RuleSummary {
            local_ports: Some("47998-47999"),
            ..udp
        };
        let found = at_home(&[tcp, no_sound]);
        assert_eq!(found.blocked.as_deref(), Some(NO_RULE));
    }

    #[test]
    fn allowing_is_offered_only_where_it_solves_everything() {
        let own = whole("butterpollo.exe", NET_FW_ACTION_BLOCK);
        let everybodys = RuleSummary {
            app_name: None,
            ..whole("No visitors", NET_FW_ACTION_BLOCK)
        };
        assert!(at_home(&[]).allowable);
        assert!(at_home(&[own]).allowable);
        assert!(!at_home(&[own, everybodys]).allowable);
        // Where company policy decides, the rules of this PC are neither the reason nor the way out.
        let managed = where_managed(at_home(&[own]), true);
        assert_eq!(managed.blocked.as_deref(), Some(MANAGED));
        assert!(!managed.allowable);
        assert_eq!(where_managed(at_home(&[own]), false), at_home(&[own]));
        let open = at_home(&[whole("Rubylight", NET_FW_ACTION_ALLOW)]);
        assert_eq!(where_managed(open, true), Problems::default());
    }

    #[test]
    fn a_program_without_rules_is_reported_when_the_firewall_is_on() {
        let found = problems(
            Path::new(r"C:\no\such\butterpollo-firewall-probe.exe"),
            BASE_PORT,
        )
        .unwrap();
        let installed = Path::new(r"C:\Program Files\Butterpollo\butterpollo.exe");
        if installed.exists() {
            // The installer's rule allows the installed host.
            assert_eq!(problems(installed, BASE_PORT).unwrap(), Problems::default());
        }
        // Either the firewall is off on this network, or nothing allows the probe.
        assert!(
            found
                .blocked
                .is_none_or(|reason| [NO_RULE, BLOCKS_ALL, MANAGED].contains(&reason.as_str()))
        );
    }

    /// Windows gives each Store app a rule for every port that names no program. Read as one for
    /// every program, a host without a rule looked allowed on any PC.
    #[test]
    fn no_store_app_of_this_pc_lets_the_host_in() {
        let needed = needed_with(BASE_PORT, false);
        let firewall = Policy::open().unwrap();
        firewall
            .each_rule(|rule| {
                let lets_in = read(rule, |rule| {
                    rule.effect(PROGRAM, NET_FW_PROFILE2_ALL.0, &needed) == Some(Effect::LetsIn)
                });
                // SAFETY: COM is initialised for as long as `firewall` lives.
                let group = unsafe { rule.Grouping() }.unwrap_or_default().to_string();
                assert!(lets_in != Some(true) || !group.starts_with("@{"), "{group}");
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn only_rules_that_name_the_program_are_its_own() {
        let prog = PROGRAM;
        assert!(names(Some(prog), prog));
        assert!(names(
            Some(r"%ProgramFiles%\Butterpollo\butterpollo.exe"),
            prog
        ));
        // A rule for every program or for another one is not Rubylight's to switch off.
        assert!(!names(None, prog));
        assert!(!names(Some(" "), prog));
        assert!(!names(Some(r"d:\portable\butterpollo.exe"), prog));
    }

    #[test]
    fn where_windows_blocks_everything_no_rule_is_blamed() {
        let mut tracker = FirewallTracker::new_with(BASE_PORT, PUBLIC, PUBLIC, PUBLIC, false);
        tracker.record(&whole("Rubylight", NET_FW_ACTION_ALLOW), PROGRAM);
        tracker.record(&whole("butterpollo.exe", NET_FW_ACTION_BLOCK), PROGRAM);
        let found = tracker.finish();
        assert_eq!(found.blocked.as_deref(), Some(BLOCKS_ALL));
        assert!(!found.allowable);
    }

    /// The rule is never given to the firewall.
    #[test]
    fn a_rule_of_setups_that_was_narrowed_is_made_whole() {
        let _com = Policy::open().unwrap();
        let rule = whole_rule(RULE, Path::new(PROGRAM), NET_FW_ACTION_ALLOW).unwrap();
        let lets_in = || {
            let needed = needed_with(BASE_PORT, false);
            read(&rule, |rule| {
                let lets_in = rule.effect(PROGRAM, PUBLIC, &needed) == Some(Effect::LetsIn);
                (
                    lets_in && needed.iter().all(|&port| rule.covers(port)),
                    rule.remote_addresses.map(str::to_owned),
                )
            })
            .unwrap()
        };
        assert_eq!(lets_in(), (true, Some("*".into())));
        // SAFETY: COM is initialised for as long as `_com` lives.
        unsafe {
            rule.SetProtocol(TCP).unwrap();
            rule.SetLocalPorts(&BSTR::from("47984,47989")).unwrap();
            rule.SetRemoteAddresses(&BSTR::from("LocalSubnet")).unwrap();
            rule.SetProfiles(PRIVATE).unwrap();
            rule.SetEnabled(VARIANT_FALSE).unwrap();
        }
        assert!(!lets_in().0);
        make_whole(&rule).unwrap();
        assert_eq!(lets_in(), (true, Some("LocalSubnet".into())));
        make_whole(&rule).unwrap();
        assert!(lets_in().0);
    }

    /// Adds block rules for two programs that don't exist to this PC's firewall and takes them out
    /// again. It never lets anything in. Needs administrator rights:
    /// `cargo test -p butterpollo-win-io -- --ignored firewall`.
    #[test]
    #[ignore = "adds and removes block rules in this PC's firewall"]
    fn only_the_block_rules_of_the_program_itself_are_switched_off() {
        let program = Path::new(r"C:\no\such\rubylight-firewall-probe.exe");
        let other = Path::new(r"C:\no\such\another-firewall-probe.exe");
        let firewall = Policy::open().unwrap();
        let [enabled, ..] = firewall.networks().unwrap();
        assert_ne!(enabled, 0, "the firewall is off on this network");
        const NAMES: [&str; 5] = [
            "Rubylight probe: the program",
            "Rubylight probe: another program",
            "Rubylight probe: the console's port",
            "Rubylight probe: a guest network",
            "Rubylight probe: other networks",
        ];
        // Which of them are on; None is one that isn't there.
        let on = || {
            let mut on = [None; 5];
            firewall
                .each_rule(|rule| {
                    read(rule, |rule| {
                        if let Some(at) = NAMES.iter().position(|name| *name == rule.name) {
                            on[at] = Some(rule.enabled);
                        }
                    });
                    Ok(())
                })
                .unwrap();
            on
        };
        assert_eq!(on(), [None; 5], "left over from an earlier run");
        let add = |name, program, narrow: &dyn Fn(&INetFwRule) -> windows::core::Result<()>| {
            let rule = whole_rule(name, program, NET_FW_ACTION_BLOCK)?;
            narrow(&rule)?;
            // SAFETY: COM is initialised for as long as `firewall` lives.
            unsafe { firewall.policy.Rules()?.Add(&rule)? };
            anyhow::Ok(())
        };
        // SAFETY: as above.
        let added = unsafe {
            [
                add(NAMES[0], program, &|_| Ok(())),
                add(NAMES[1], other, &|_| Ok(())),
                add(NAMES[2], program, &|rule| {
                    rule.SetProtocol(TCP)?;
                    rule.SetLocalPorts(&BSTR::from("47990"))
                }),
                add(NAMES[3], program, &|rule| {
                    rule.SetRemoteAddresses(&BSTR::from("192.0.2.0/24"))
                }),
                add(NAMES[4], program, &|rule| {
                    rule.SetProfiles(NET_FW_PROFILE2_ALL.0 & 7 & !enabled)
                }),
            ]
        };
        let before = on();
        let mut off = Vec::new();
        let unblocked = firewall.unblock(program, BASE_PORT, false, &mut off);
        let after = on();
        // Whatever the result, the rules go again before it is judged.
        for name in NAMES {
            // SAFETY: as above.
            unsafe { firewall.policy.Rules().unwrap().Remove(&BSTR::from(name)) }.unwrap();
        }
        assert_eq!(on(), [None; 5]);
        for done in added.into_iter().chain([unblocked]) {
            done.unwrap();
        }
        assert_eq!(before, [Some(true); 5]);
        assert_eq!(after, [false, true, true, true, true].map(Some));
        assert_eq!(off, NAMES[..1]);
    }

    #[test]
    fn tracker_ignores_disabled_profiles_and_requires_both_tcp_and_udp_across_blocking_profiles() {
        let allow_rule = |profiles, protocol| RuleSummary {
            profiles,
            protocol,
            ..whole("Rubylight", NET_FW_ACTION_ALLOW)
        };
        let blocked = |profiles, rules: &[RuleSummary<'_>]| {
            let mut tracker = FirewallTracker::new_with(BASE_PORT, profiles, profiles, 0, false);
            for rule in rules {
                tracker.record(rule, PROGRAM);
            }
            tracker.finish().blocked.is_some()
        };
        let any = NET_FW_IP_PROTOCOL_ANY.0;

        // Only Public is enabled and blocking; a Private-only allow rule must NOT hide Public block.
        assert!(blocked(PUBLIC, &[allow_rule(PRIVATE, any)]));

        // TCP-only allow rule leaves UDP uncovered.
        assert!(blocked(PUBLIC, &[allow_rule(PUBLIC, TCP)]));

        // Separate TCP + UDP rules cover Public; Private-only missing if both are blocking.
        let public = [allow_rule(PUBLIC, TCP), allow_rule(PUBLIC, UDP)];
        assert!(!blocked(PUBLIC, &public));
        assert!(blocked(PRIVATE | PUBLIC, &public));

        // Adding Private ANY covers both Private and Public.
        let [tcp, udp] = public;
        assert!(!blocked(
            PRIVATE | PUBLIC,
            &[tcp, udp, allow_rule(PRIVATE, any)]
        ));

        // ICMP-only block rule does not block TCP/UDP streaming, while UDP block rule does.
        let block = |name, protocol| RuleSummary {
            name,
            action: NET_FW_ACTION_BLOCK,
            ..allow_rule(PUBLIC, protocol)
        };
        let allow = allow_rule(PUBLIC, any);
        assert!(!blocked(PUBLIC, &[allow, block("Block ICMP", 1)]));
        assert!(blocked(PUBLIC, &[allow, block("Block UDP", UDP)]));
    }

    #[test]
    fn variant_rule_ignores_non_dispatch_variants() {
        let mut variant = VARIANT::default();
        // SAFETY: Setting the integer variant tag and value on a fresh local VARIANT is safe.
        unsafe {
            (*variant.Anonymous.Anonymous).vt = VT_I4;
            (*variant.Anonymous.Anonymous).Anonymous.lVal = 42;
            assert!(variant_rule(&variant).is_none());
        }
    }

    #[test]
    fn native_udp_port_is_checked_only_when_enabled_including_changed_base_port() {
        for (base, expected_udp) in [(BASE_PORT, 47984u16), (48989, 48984u16)] {
            let ports = Ports::from_base(base);
            let off = needed_with(base, false);
            assert_eq!(off.len(), 6);
            assert!(!off.contains(&(UDP, expected_udp)));
            assert_eq!(off[0], (TCP, expected_udp));

            let on = needed_with(base, true);
            assert_eq!(on.len(), 7);
            assert!(on.contains(&(UDP, expected_udp)));

            let tcp_allow = format!("{},{},{}", ports.https, ports.http, ports.rtsp);
            let udp_legacy = format!("{}-{}", ports.video, ports.audio);
            let udp_with_native = format!("{expected_udp},{}-{}", ports.video, ports.audio);
            let native_only_block = format!("{expected_udp}");

            let rule_tcp = RuleSummary {
                protocol: TCP,
                local_ports: Some(&tcp_allow),
                ..whole("TCP allow", NET_FW_ACTION_ALLOW)
            };
            let rule_udp_legacy = RuleSummary {
                protocol: UDP,
                local_ports: Some(&udp_legacy),
                ..whole("UDP legacy", NET_FW_ACTION_ALLOW)
            };
            let rule_udp_native = RuleSummary {
                protocol: UDP,
                local_ports: Some(&udp_with_native),
                ..whole("UDP native", NET_FW_ACTION_ALLOW)
            };
            let block_native = RuleSummary {
                protocol: UDP,
                local_ports: Some(&native_only_block),
                ..whole("Block native UDP", NET_FW_ACTION_BLOCK)
            };

            let run = |native: bool, rules: &[RuleSummary<'_>]| {
                let mut tracker = FirewallTracker::new_with(base, PRIVATE, PRIVATE, 0, native);
                for rule in rules {
                    tracker.record(rule, PROGRAM);
                }
                tracker.finish()
            };

            // Off: legacy TCP + UDP rules suffice, and a narrower block on UDP base-5 is ignored.
            assert_eq!(
                run(false, &[rule_tcp, rule_udp_legacy, block_native]),
                Problems::default()
            );

            // On: legacy UDP rule alone misses UDP base-5.
            assert_eq!(
                run(true, &[rule_tcp, rule_udp_legacy]).blocked.as_deref(),
                Some(NO_RULE)
            );
            // On: allowing UDP base-5 clears the missing-rule error.
            assert_eq!(run(true, &[rule_tcp, rule_udp_native]), Problems::default());
            // On: a narrower block on UDP base-5 is reported.
            assert!(
                run(true, &[rule_tcp, rule_udp_native, block_native])
                    .narrower
                    .is_some()
            );
        }
    }
}
