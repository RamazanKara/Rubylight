//! Fail-closed cgroup v2 eBPF network isolation for `user-<seat-uid>.slice` (finding D3).
//!
//! Attached in `ExecStartPre=+` BEFORE any seat process starts (start aborts if attachment fails).
//! Covers all 6 cgroup sock_addr hooks:
//! - `BPF_CGROUP_INET4_BIND`
//! - `BPF_CGROUP_INET4_CONNECT`
//! - `BPF_CGROUP_UDP4_SENDMSG`
//! - `BPF_CGROUP_INET6_BIND`
//! - `BPF_CGROUP_INET6_CONNECT`
//! - `BPF_CGROUP_UDP6_SENDMSG`
//!
//! Policy enforced by the emitted bytecode:
//! 1. Rewrites IPv4 `127.0.0.1:*` (and `0.0.0.0:57343` on bind) to the seat's own loopback IP
//!    `127.128.<hi>.<lo>` so Steam (`57343`) and local IPC stay isolated inside the seat.
//! 2. Denies (`return 0` -> `EPERM`) any connect/sendmsg/bind to Owner's port block
//!    (`47984..=48020`) or any other seat's port block (`48095..=48830` minus own block).
//! 3. Allows `127.0.0.53:53` on connect/sendmsg only (systemd-resolved local DNS stub).
//! 4. Denies all other `127.0.0.0/8` addresses (blocking Seat B's `127.128.x.y` and any other
//!    loopback target).
//! 5. Denies ALL IPv6 loopback (`::1`) and IPv4-mapped loopback (`::ffff:127.0.0.0/104`), closing
//!    the `::ffff:127.0.0.1:57343` bypass, and denies IPv6 wildcard `::` binds on `:57343`,
//!    Owner ports, or other seats' port blocks.

use crate::model::{
    ALL_SEATS_PORT_MAX, ALL_SEATS_PORT_MIN, OWNER_PORT_MAX, OWNER_PORT_MIN, STEAM_UI_PORT,
    SeatSlot, seat_loopback_ip,
};
use std::net::{Ipv4Addr, Ipv6Addr};

/// `struct bpf_sock_addr` field offsets (`include/uapi/linux/bpf.h`).
const OFF_USER_IP4: i16 = 4;
const OFF_USER_IP6_0: i16 = 8;
const OFF_USER_IP6_1: i16 = 12;
const OFF_USER_IP6_2: i16 = 16;
const OFF_USER_IP6_3: i16 = 20;
const OFF_USER_PORT: i16 = 24;

/// eBPF opcodes (`include/uapi/linux/bpf_common.h` & `bpf.h`).
const LDX_W: u8 = 0x61; // dst = *(u32 *)(src + off)
const STX_W: u8 = 0x63; // *(u32 *)(dst + off) = src
const MOV32_X: u8 = 0xbc; // dst = (u32)src
const MOV32_K: u8 = 0xb4; // dst = (u32)imm
const AND32_K: u8 = 0x54; // dst &= (u32)imm
const TO_BE16: u8 = 0xdc; // BPF_ALU | BPF_END | BPF_TO_BE (imm=16): ntohs(dst)
const JA: u8 = 0x05; // pc += off
const JEQ32_K: u8 = 0x16; // if (u32)dst == imm goto +off
const JNE32_K: u8 = 0x56; // if (u32)dst != imm goto +off
const JGT32_K: u8 = 0x26; // if (u32)dst > imm goto +off
const JLT32_K: u8 = 0xa6; // if (u32)dst < imm goto +off
const EXIT: u8 = 0x95;

/// `enum bpf_attach_type` values verified from `/usr/include/linux/bpf.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum AttachHook {
    Inet4Bind = 8,
    Inet6Bind = 9,
    Inet4Connect = 10,
    Inet6Connect = 11,
    Udp4Sendmsg = 14,
    Udp6Sendmsg = 15,
}

pub const ALL_HOOKS: [AttachHook; 6] = [
    AttachHook::Inet4Bind,
    AttachHook::Inet4Connect,
    AttachHook::Udp4Sendmsg,
    AttachHook::Inet6Bind,
    AttachHook::Inet6Connect,
    AttachHook::Udp6Sendmsg,
];

/// Network isolation parameters for one seat slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeatNetworkPolicy {
    pub seat_uid: u32,
    pub seat_ip: Ipv4Addr,
    pub own_port_min: u16,
    pub own_port_max: u16,
}

impl SeatNetworkPolicy {
    pub fn for_seat(seat_uid: u32, slot: SeatSlot) -> Self {
        let (own_port_min, own_port_max) = slot.port_range();
        Self {
            seat_uid,
            seat_ip: seat_loopback_ip(seat_uid),
            own_port_min,
            own_port_max,
        }
    }
}

/// One 8-byte eBPF instruction (`struct bpf_insn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BpfInsn {
    pub code: u8,
    pub dst: u8,
    pub src: u8,
    pub off: i16,
    pub imm: u32,
}

impl BpfInsn {
    pub fn to_bytes(self) -> [u8; 8] {
        let off = self.off.to_ne_bytes();
        let imm = self.imm.to_ne_bytes();
        [
            self.code,
            (self.src << 4) | (self.dst & 0x0f),
            off[0],
            off[1],
            imm[0],
            imm[1],
            imm[2],
            imm[3],
        ]
    }
}

/// Tiny assembler with forward label patching so jump offsets can never drift.
#[derive(Default)]
struct Asm {
    insns: Vec<BpfInsn>,
    fixups: Vec<(usize, &'static str)>,
    labels: Vec<(&'static str, usize)>,
}

impl Asm {
    fn emit(&mut self, code: u8, dst: u8, src: u8, off: i16, imm: u32) {
        self.insns.push(BpfInsn {
            code,
            dst,
            src,
            off,
            imm,
        });
    }

    fn label(&mut self, name: &'static str) {
        self.labels.push((name, self.insns.len()));
    }

    fn jmp(&mut self, code: u8, dst: u8, imm: u32, target: &'static str) {
        let idx = self.insns.len();
        self.emit(code, dst, 0, 0, imm);
        self.fixups.push((idx, target));
    }

    fn ja(&mut self, target: &'static str) {
        self.jmp(JA, 0, 0, target);
    }

    fn finish(mut self) -> Vec<BpfInsn> {
        for (idx, name) in self.fixups {
            let target = self
                .labels
                .iter()
                .find(|(n, _)| *n == name)
                .unwrap_or_else(|| panic!("undefined BPF label {name}"))
                .1;
            let rel = (target as isize) - (idx as isize) - 1;
            self.insns[idx].off = i16::try_from(rel).expect("BPF jump offset overflow");
        }
        self.insns
    }
}

fn ip4_u32(addr: Ipv4Addr) -> u32 {
    u32::from_ne_bytes(addr.octets())
}

fn ip6_words(addr: Ipv6Addr) -> [u32; 4] {
    let o = addr.octets();
    [
        u32::from_ne_bytes([o[0], o[1], o[2], o[3]]),
        u32::from_ne_bytes([o[4], o[5], o[6], o[7]]),
        u32::from_ne_bytes([o[8], o[9], o[10], o[11]]),
        u32::from_ne_bytes([o[12], o[13], o[14], o[15]]),
    ]
}

/// Emits helper check: if host-order port in `r3` is inside Owner's port block or any OTHER
/// seat's port block, jump to `deny`.
fn emit_deny_other_rubylight_ports(a: &mut Asm, policy: SeatNetworkPolicy, after_owner: &'static str, after_seats: &'static str) {
    // Owner port block: [OWNER_PORT_MIN ..= OWNER_PORT_MAX] -> deny
    a.jmp(JLT32_K, 3, u32::from(OWNER_PORT_MIN), after_owner);
    a.jmp(JGT32_K, 3, u32::from(OWNER_PORT_MAX), after_owner);
    a.ja("deny");
    a.label(after_owner);

    // All seats port block: [ALL_SEATS_PORT_MIN ..= ALL_SEATS_PORT_MAX] minus own block -> deny
    a.jmp(JLT32_K, 3, u32::from(ALL_SEATS_PORT_MIN), after_seats);
    a.jmp(JGT32_K, 3, u32::from(ALL_SEATS_PORT_MAX), after_seats);
    // Inside seats band: allow ONLY if inside [own_port_min ..= own_port_max]
    a.jmp(JLT32_K, 3, u32::from(policy.own_port_min), "deny");
    a.jmp(JGT32_K, 3, u32::from(policy.own_port_max), "deny");
    a.label(after_seats);
}

/// Generates eBPF instructions for `BPF_CGROUP_INET4_BIND`.
pub fn build_inet4_bind(policy: SeatNetworkPolicy) -> Vec<BpfInsn> {
    let mut a = Asm::default();
    let loopback_mask = u32::from_ne_bytes([0xff, 0, 0, 0]);
    let loopback_net = u32::from_ne_bytes([127, 0, 0, 0]);
    let localhost = ip4_u32(Ipv4Addr::LOCALHOST);
    let any = ip4_u32(Ipv4Addr::UNSPECIFIED);
    let seat = ip4_u32(policy.seat_ip);

    // r2 = ctx->user_ip4 (network order), r3 = ntohs(ctx->user_port) (host order)
    a.emit(LDX_W, 2, 1, OFF_USER_IP4, 0);
    a.emit(LDX_W, 3, 1, OFF_USER_PORT, 0);
    a.emit(TO_BE16, 3, 0, 0, 16);

    // If binding 0.0.0.0:
    a.jmp(JNE32_K, 2, any, "not_any");
    // 0.0.0.0:57343 -> rewrite to seat_ip:57343 (stops Steam UI hijack!)
    a.jmp(JNE32_K, 3, u32::from(STEAM_UI_PORT), "any_check_ports");
    a.emit(MOV32_K, 4, 0, 0, seat);
    a.emit(STX_W, 1, 4, OFF_USER_IP4, 0);
    a.ja("allow");
    a.label("any_check_ports");
    // Deny 0.0.0.0 bind on Owner's ports or other seats' port blocks.
    emit_deny_other_rubylight_ports(&mut a, policy, "any_after_owner", "any_after_seats");
    a.ja("allow");

    a.label("not_any");
    // Check if r2 is in 127.0.0.0/8.
    a.emit(MOV32_X, 4, 2, 0, 0);
    a.emit(AND32_K, 4, 0, 0, loopback_mask);
    a.jmp(JNE32_K, 4, loopback_net, "non_loopback");

    // Inside 127.0.0.0/8: deny Owner/other-seat ports first.
    emit_deny_other_rubylight_ports(&mut a, policy, "lo_after_owner", "lo_after_seats");
    // 127.0.0.1 -> rewrite to seat_ip so Steam & local IPC stay inside the seat.
    a.jmp(JNE32_K, 2, localhost, "check_seat_ip");
    a.emit(MOV32_K, 4, 0, 0, seat);
    a.emit(STX_W, 1, 4, OFF_USER_IP4, 0);
    a.ja("allow");

    a.label("check_seat_ip");
    // Own seat_ip allowed; ANY OTHER 127.0.0.0/8 (e.g. Seat 2, 127.0.0.53) denied!
    a.jmp(JEQ32_K, 2, seat, "allow");
    a.ja("deny");

    a.label("non_loopback");
    // Non-loopback interface bind: still deny Owner/other-seat port blocks.
    emit_deny_other_rubylight_ports(&mut a, policy, "nl_after_owner", "nl_after_seats");

    a.label("allow");
    a.emit(MOV32_K, 0, 0, 0, 1);
    a.emit(EXIT, 0, 0, 0, 0);

    a.label("deny");
    a.emit(MOV32_K, 0, 0, 0, 0);
    a.emit(EXIT, 0, 0, 0, 0);
    a.finish()
}

/// Generates eBPF instructions for `BPF_CGROUP_INET4_CONNECT` and `BPF_CGROUP_UDP4_SENDMSG`.
pub fn build_inet4_connect(policy: SeatNetworkPolicy) -> Vec<BpfInsn> {
    let mut a = Asm::default();
    let loopback_mask = u32::from_ne_bytes([0xff, 0, 0, 0]);
    let loopback_net = u32::from_ne_bytes([127, 0, 0, 0]);
    let localhost = ip4_u32(Ipv4Addr::LOCALHOST);
    let resolved_dns = ip4_u32(Ipv4Addr::new(127, 0, 0, 53));
    let seat = ip4_u32(policy.seat_ip);

    a.emit(LDX_W, 2, 1, OFF_USER_IP4, 0);
    a.emit(LDX_W, 3, 1, OFF_USER_PORT, 0);
    a.emit(TO_BE16, 3, 0, 0, 16);

    // Check if dst is in 127.0.0.0/8.
    a.emit(MOV32_X, 4, 2, 0, 0);
    a.emit(AND32_K, 4, 0, 0, loopback_mask);
    a.jmp(JNE32_K, 4, loopback_net, "allow");

    // Allow systemd-resolved DNS stub at 127.0.0.53:53 ONLY.
    a.jmp(JNE32_K, 2, resolved_dns, "not_dns");
    a.jmp(JEQ32_K, 3, 53, "allow");
    a.ja("deny");

    a.label("not_dns");
    // Block Owner's Rubylight ports (47984..=48020) and other seats' port blocks.
    emit_deny_other_rubylight_ports(&mut a, policy, "c_after_owner", "c_after_seats");

    // 127.0.0.1 -> rewrite to seat_ip so Seat 1 talks ONLY to its own loopback services
    // (never to Owner's 127.0.0.1 services!).
    a.jmp(JNE32_K, 2, localhost, "check_seat_ip");
    a.emit(MOV32_K, 4, 0, 0, seat);
    a.emit(STX_W, 1, 4, OFF_USER_IP4, 0);
    a.ja("allow");

    a.label("check_seat_ip");
    // Own seat_ip allowed; ANY OTHER 127.0.0.0/8 (including Seat 2's 127.128.x.y) denied!
    a.jmp(JEQ32_K, 2, seat, "allow");

    a.label("deny");
    a.emit(MOV32_K, 0, 0, 0, 0);
    a.emit(EXIT, 0, 0, 0, 0);

    a.label("allow");
    a.emit(MOV32_K, 0, 0, 0, 1);
    a.emit(EXIT, 0, 0, 0, 0);
    a.finish()
}

/// Generates eBPF instructions for `BPF_CGROUP_INET6_BIND`.
/// Denies `::1`, `::ffff:127.0.0.0/104`, and wildcard `::` binds on `:57343` or other Rubylight ports.
pub fn build_inet6_bind(policy: SeatNetworkPolicy) -> Vec<BpfInsn> {
    let mut a = Asm::default();
    let v4_mapped_prefix = u32::from_ne_bytes([0, 0, 0xff, 0xff]);
    let v6_lo_last = u32::from_ne_bytes([0, 0, 0, 1]);
    let loopback_mask = u32::from_ne_bytes([0xff, 0, 0, 0]);
    let loopback_net = u32::from_ne_bytes([127, 0, 0, 0]);

    a.emit(LDX_W, 3, 1, OFF_USER_PORT, 0);
    a.emit(TO_BE16, 3, 0, 0, 16);

    // Load ip6[0..3] to detect ::, ::1, and ::ffff:127.0.0.0/104.
    a.emit(LDX_W, 2, 1, OFF_USER_IP6_0, 0);
    a.jmp(JNE32_K, 2, 0, "check_ports_only");
    a.emit(LDX_W, 2, 1, OFF_USER_IP6_1, 0);
    a.jmp(JNE32_K, 2, 0, "check_ports_only");
    a.emit(LDX_W, 2, 1, OFF_USER_IP6_2, 0);

    // Case A: ip6[2] == 0 -> check :: (ip6[3]==0) or ::1 (ip6[3]==1).
    a.jmp(JNE32_K, 2, 0, "check_v4mapped");
    a.emit(LDX_W, 4, 1, OFF_USER_IP6_3, 0);
    a.jmp(JEQ32_K, 4, v6_lo_last, "deny"); // ::1 ALWAYS denied
    a.jmp(JNE32_K, 4, 0, "check_ports_only");
    // Wildcard `::` bind: deny :57343 and other Rubylight ports.
    a.jmp(JEQ32_K, 3, u32::from(STEAM_UI_PORT), "deny");
    emit_deny_other_rubylight_ports(&mut a, policy, "v6any_after_owner", "v6any_after_seats");
    a.ja("allow");

    // Case B: ip6[2] == 0x0000ffff -> ::ffff:a.b.c.d
    a.label("check_v4mapped");
    a.jmp(JNE32_K, 2, v4_mapped_prefix, "check_ports_only");
    a.emit(LDX_W, 4, 1, OFF_USER_IP6_3, 0);
    a.emit(AND32_K, 4, 0, 0, loopback_mask);
    a.jmp(JEQ32_K, 4, loopback_net, "deny"); // ::ffff:127.0.0.0/104 ALWAYS denied

    a.label("check_ports_only");
    emit_deny_other_rubylight_ports(&mut a, policy, "v6_after_owner", "v6_after_seats");

    a.label("allow");
    a.emit(MOV32_K, 0, 0, 0, 1);
    a.emit(EXIT, 0, 0, 0, 0);

    a.label("deny");
    a.emit(MOV32_K, 0, 0, 0, 0);
    a.emit(EXIT, 0, 0, 0, 0);
    a.finish()
}

/// Generates eBPF instructions for `BPF_CGROUP_INET6_CONNECT` and `BPF_CGROUP_UDP6_SENDMSG`.
/// Denies `::1` and `::ffff:127.0.0.0/104` (blocks all IPv6 loopback / IPv4-mapped bypasses).
pub fn build_inet6_connect() -> Vec<BpfInsn> {
    let mut a = Asm::default();
    let v4_mapped_prefix = u32::from_ne_bytes([0, 0, 0xff, 0xff]);
    let v6_lo_last = u32::from_ne_bytes([0, 0, 0, 1]);
    let loopback_mask = u32::from_ne_bytes([0xff, 0, 0, 0]);
    let loopback_net = u32::from_ne_bytes([127, 0, 0, 0]);

    a.emit(LDX_W, 2, 1, OFF_USER_IP6_0, 0);
    a.jmp(JNE32_K, 2, 0, "allow");
    a.emit(LDX_W, 2, 1, OFF_USER_IP6_1, 0);
    a.jmp(JNE32_K, 2, 0, "allow");
    a.emit(LDX_W, 2, 1, OFF_USER_IP6_2, 0);

    a.jmp(JNE32_K, 2, 0, "check_v4mapped");
    a.emit(LDX_W, 4, 1, OFF_USER_IP6_3, 0);
    a.jmp(JEQ32_K, 4, v6_lo_last, "deny");
    a.ja("allow");

    a.label("check_v4mapped");
    a.jmp(JNE32_K, 2, v4_mapped_prefix, "allow");
    a.emit(LDX_W, 4, 1, OFF_USER_IP6_3, 0);
    a.emit(AND32_K, 4, 0, 0, loopback_mask);
    a.jmp(JEQ32_K, 4, loopback_net, "deny");

    a.label("allow");
    a.emit(MOV32_K, 0, 0, 0, 1);
    a.emit(EXIT, 0, 0, 0, 0);

    a.label("deny");
    a.emit(MOV32_K, 0, 0, 0, 0);
    a.emit(EXIT, 0, 0, 0, 0);
    a.finish()
}

/// Builds the full 6-hook eBPF program bundle for a seat slice.
pub fn build_slice_programs(policy: SeatNetworkPolicy) -> Vec<(AttachHook, Vec<BpfInsn>)> {
    let v4_bind = build_inet4_bind(policy);
    let v4_conn = build_inet4_connect(policy);
    let v6_bind = build_inet6_bind(policy);
    let v6_conn = build_inet6_connect();
    vec![
        (AttachHook::Inet4Bind, v4_bind),
        (AttachHook::Inet4Connect, v4_conn.clone()),
        (AttachHook::Udp4Sendmsg, v4_conn),
        (AttachHook::Inet6Bind, v6_bind),
        (AttachHook::Inet6Connect, v6_conn.clone()),
        (AttachHook::Udp6Sendmsg, v6_conn),
    ]
}

/// Simulated `bpf_sock_addr` context for pure-Rust verification of emitted eBPF bytecode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimSockAddr {
    pub ip4: Ipv4Addr,
    pub ip6: Ipv6Addr,
    pub port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimVerdict {
    Allow(SimSockAddr),
    Deny,
}

/// Executes emitted `BpfInsn` bytecode directly, matching Linux's eBPF semantics for `bpf_sock_addr`.
pub fn simulate(insns: &[BpfInsn], mut ctx: SimSockAddr) -> SimVerdict {
    let mut regs = [0u64; 11];
    regs[1] = 1; // non-null ctx sentinel
    let mut pc: usize = 0;
    let mut steps = 0usize;
    while pc < insns.len() {
        steps += 1;
        assert!(steps <= 1024, "BPF program exceeded step budget");
        let i = insns[pc];
        pc += 1;
        match i.code {
            LDX_W => {
                assert_eq!(i.src, 1);
                let val: u32 = match i.off {
                    OFF_USER_IP4 => ip4_u32(ctx.ip4),
                    OFF_USER_IP6_0 => ip6_words(ctx.ip6)[0],
                    OFF_USER_IP6_1 => ip6_words(ctx.ip6)[1],
                    OFF_USER_IP6_2 => ip6_words(ctx.ip6)[2],
                    OFF_USER_IP6_3 => ip6_words(ctx.ip6)[3],
                    OFF_USER_PORT => u32::from(ctx.port.to_be()),
                    other => panic!("unexpected bpf_sock_addr load offset {other}"),
                };
                regs[usize::from(i.dst)] = u64::from(val);
            }
            STX_W => {
                assert_eq!(i.dst, 1);
                assert_eq!(i.off, OFF_USER_IP4);
                let val = regs[usize::from(i.src)] as u32;
                ctx.ip4 = Ipv4Addr::from(val.to_ne_bytes());
            }
            MOV32_X => regs[usize::from(i.dst)] = u64::from(regs[usize::from(i.src)] as u32),
            MOV32_K => regs[usize::from(i.dst)] = u64::from(i.imm),
            AND32_K => regs[usize::from(i.dst)] = u64::from((regs[usize::from(i.dst)] as u32) & i.imm),
            TO_BE16 => {
                assert_eq!(i.imm, 16);
                let v = (regs[usize::from(i.dst)] as u16).to_be();
                regs[usize::from(i.dst)] = u64::from(v);
            }
            JA => pc = (pc as isize + isize::from(i.off)) as usize,
            JEQ32_K => {
                if (regs[usize::from(i.dst)] as u32) == i.imm {
                    pc = (pc as isize + isize::from(i.off)) as usize;
                }
            }
            JNE32_K => {
                if (regs[usize::from(i.dst)] as u32) != i.imm {
                    pc = (pc as isize + isize::from(i.off)) as usize;
                }
            }
            JGT32_K => {
                if (regs[usize::from(i.dst)] as u32) > i.imm {
                    pc = (pc as isize + isize::from(i.off)) as usize;
                }
            }
            JLT32_K => {
                if (regs[usize::from(i.dst)] as u32) < i.imm {
                    pc = (pc as isize + isize::from(i.off)) as usize;
                }
            }
            EXIT => {
                return if regs[0] == 1 {
                    SimVerdict::Allow(ctx)
                } else {
                    SimVerdict::Deny
                };
            }
            other => panic!("unsupported opcode 0x{other:02x}"),
        }
    }
    panic!("BPF program fell off end without EXIT");
}

/// Thin Linux `bpf(2)` loader/attacher for `user-<uid>.slice` (fail-closed in `ExecStartPre=+`).
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub mod linux_bpf {
    use super::{AttachHook, BpfInsn, SeatNetworkPolicy, build_slice_programs};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::Path;

    const BPF_PROG_LOAD: libc::c_long = 5;
    const BPF_PROG_ATTACH: libc::c_long = 8;
    const BPF_PROG_DETACH: libc::c_long = 9;
    const BPF_PROG_TYPE_CGROUP_SOCK_ADDR: u32 = 18;
    const BPF_F_ALLOW_MULTI: u32 = 2;

    #[repr(C)]
    struct BpfLoadAttr {
        prog_type: u32,
        insn_cnt: u32,
        insns: u64,
        license: u64,
        log_level: u32,
        log_size: u32,
        log_buf: u64,
        kern_version: u32,
        prog_flags: u32,
        prog_name: [u8; 16],
        prog_ifindex: u32,
        expected_attach_type: u32,
        _pad: [u64; 8],
    }

    #[repr(C)]
    struct BpfAttachAttr {
        target_fd: u32,
        attach_bpf_fd: u32,
        attach_type: u32,
        attach_flags: u32,
        replace_bpf_fd: u32,
        _pad: [u64; 8],
    }

    fn load_prog(hook: AttachHook, insns: &[BpfInsn]) -> io::Result<OwnedFd> {
        let raw: Vec<[u8; 8]> = insns.iter().map(|i| i.to_bytes()).collect();
        let license = b"GPL\0";
        let mut log_buf = vec![0u8; 8192];
        let mut attr = BpfLoadAttr {
            prog_type: BPF_PROG_TYPE_CGROUP_SOCK_ADDR,
            insn_cnt: u32::try_from(raw.len()).map_err(|_| io::Error::other("too many insns"))?,
            insns: raw.as_ptr() as u64,
            license: license.as_ptr() as u64,
            log_level: 1,
            log_size: log_buf.len() as u32,
            log_buf: log_buf.as_mut_ptr() as u64,
            kern_version: 0,
            prog_flags: 0,
            prog_name: *b"rl_seat_net\0\0\0\0\0",
            prog_ifindex: 0,
            expected_attach_type: hook as u32,
            _pad: [0; 8],
        };
        // SAFETY: `attr`, `raw`, `license`, and `log_buf` stay live across `SYS_bpf`.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_bpf,
                BPF_PROG_LOAD,
                &mut attr as *mut BpfLoadAttr,
                std::mem::size_of::<BpfLoadAttr>(),
            )
        };
        if fd < 0 {
            let err = io::Error::last_os_error();
            let nul = log_buf.iter().position(|&b| b == 0).unwrap_or(log_buf.len());
            let verifier = String::from_utf8_lossy(&log_buf[..nul]);
            return Err(io::Error::new(
                err.kind(),
                format!("BPF_PROG_LOAD({hook:?}) failed: {err}; verifier: {verifier}"),
            ));
        }
        // SAFETY: `fd` is a newly created valid file descriptor owned by this caller.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    /// Attaches all 6 fail-closed network isolation programs to `cgroup_dir` (`user-<uid>.slice`).
    pub fn attach_slice(cgroup_dir: &Path, policy: SeatNetworkPolicy) -> io::Result<()> {
        let cgroup = File::open(cgroup_dir)?;
        for (hook, insns) in build_slice_programs(policy) {
            let prog = load_prog(hook, &insns)?;
            let attr = BpfAttachAttr {
                target_fd: cgroup.as_raw_fd() as u32,
                attach_bpf_fd: prog.as_raw_fd() as u32,
                attach_type: hook as u32,
                attach_flags: BPF_F_ALLOW_MULTI,
                replace_bpf_fd: 0,
                _pad: [0; 8],
            };
            // SAFETY: valid open cgroup & prog fds; `attr` stays live across `SYS_bpf`.
            let rc = unsafe {
                libc::syscall(
                    libc::SYS_bpf,
                    BPF_PROG_ATTACH,
                    &attr as *const BpfAttachAttr,
                    std::mem::size_of::<BpfAttachAttr>(),
                )
            };
            if rc < 0 {
                return Err(io::Error::new(
                    io::Error::last_os_error().kind(),
                    format!("BPF_PROG_ATTACH({hook:?}) on {} failed", cgroup_dir.display()),
                ));
            }
        }
        Ok(())
    }

    /// Detaches all cgroup sock_addr programs on `cgroup_dir` during seat teardown/cleanup.
    pub fn detach_slice(cgroup_dir: &Path) -> io::Result<()> {
        if !cgroup_dir.exists() {
            return Ok(());
        }
        let cgroup = File::open(cgroup_dir)?;
        for hook in super::ALL_HOOKS {
            let attr = BpfAttachAttr {
                target_fd: cgroup.as_raw_fd() as u32,
                attach_bpf_fd: 0,
                attach_type: hook as u32,
                attach_flags: 0,
                replace_bpf_fd: 0,
                _pad: [0; 8],
            };
            // SAFETY: `attr` is valid for `BPF_PROG_DETACH`; ignore ENOENT when already detached.
            let _ = unsafe {
                libc::syscall(
                    libc::SYS_bpf,
                    BPF_PROG_DETACH,
                    &attr as *const BpfAttachAttr,
                    std::mem::size_of::<BpfAttachAttr>(),
                )
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s4(ip: Ipv4Addr, port: u16) -> SimSockAddr {
        SimSockAddr {
            ip4: ip,
            ip6: Ipv6Addr::UNSPECIFIED,
            port,
        }
    }

    fn s6(ip: Ipv6Addr, port: u16) -> SimSockAddr {
        SimSockAddr {
            ip4: Ipv4Addr::UNSPECIFIED,
            ip6: ip,
            port,
        }
    }

    #[test]
    fn bpf_blocks_owner_steam_hijack_and_rewrites_seat_loopback_d3() {
        let p1 = SeatNetworkPolicy::for_seat(980, SeatSlot::new(1).unwrap());
        let p2 = SeatNetworkPolicy::for_seat(981, SeatSlot::new(2).unwrap());
        let bind4 = build_inet4_bind(p1);
        let conn4 = build_inet4_connect(p1);

        // 0.0.0.0:57343 and 127.0.0.1:57343 are rewritten to Seat 1's private loopback IP.
        assert_eq!(
            simulate(&bind4, s4(Ipv4Addr::UNSPECIFIED, STEAM_UI_PORT)),
            SimVerdict::Allow(s4(p1.seat_ip, STEAM_UI_PORT))
        );
        assert_eq!(
            simulate(&bind4, s4(Ipv4Addr::LOCALHOST, STEAM_UI_PORT)),
            SimVerdict::Allow(s4(p1.seat_ip, STEAM_UI_PORT))
        );
        assert_eq!(
            simulate(&conn4, s4(Ipv4Addr::LOCALHOST, STEAM_UI_PORT)),
            SimVerdict::Allow(s4(p1.seat_ip, STEAM_UI_PORT))
        );

        // Seat 1 CANNOT connect to or bind Seat 2's 127.128.x.y!
        assert_eq!(simulate(&conn4, s4(p2.seat_ip, STEAM_UI_PORT)), SimVerdict::Deny);
        assert_eq!(simulate(&bind4, s4(p2.seat_ip, STEAM_UI_PORT)), SimVerdict::Deny);

        // Seat 1 CANNOT reach Owner's Rubylight host/console (47989/47990) or Seat 2's host (48200).
        for blocked_port in [47_984, 47_989, 47_990, 48_010, 48_200, 48_201] {
            assert_eq!(
                simulate(&conn4, s4(Ipv4Addr::LOCALHOST, blocked_port)),
                SimVerdict::Deny,
                "connect 127.0.0.1:{blocked_port} must be denied"
            );
            assert_eq!(
                simulate(&bind4, s4(Ipv4Addr::UNSPECIFIED, blocked_port)),
                SimVerdict::Deny,
                "bind 0.0.0.0:{blocked_port} must be denied"
            );
        }

        // Seat 1's own streaming ports on 0.0.0.0 ARE allowed.
        assert_eq!(
            simulate(&bind4, s4(Ipv4Addr::UNSPECIFIED, 48_100)),
            SimVerdict::Allow(s4(Ipv4Addr::UNSPECIFIED, 48_100))
        );

        // Local DNS stub 127.0.0.53:53 allowed for connect, denied for bind or other ports.
        let dns = Ipv4Addr::new(127, 0, 0, 53);
        assert_eq!(simulate(&conn4, s4(dns, 53)), SimVerdict::Allow(s4(dns, 53)));
        assert_eq!(simulate(&conn4, s4(dns, 80)), SimVerdict::Deny);
        assert_eq!(simulate(&bind4, s4(dns, 53)), SimVerdict::Deny);

        // Non-loopback LAN/WAN connect stays allowed.
        let lan = Ipv4Addr::new(192, 168, 1, 50);
        assert_eq!(simulate(&conn4, s4(lan, 443)), SimVerdict::Allow(s4(lan, 443)));
    }

    #[test]
    fn bpf_blocks_ipv6_loopback_and_v4mapped_bypass_d3() {
        let p1 = SeatNetworkPolicy::for_seat(980, SeatSlot::new(1).unwrap());
        let bind6 = build_inet6_bind(p1);
        let conn6 = build_inet6_connect();

        let v4mapped_lo = Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x7f00, 0x0001);
        let v4mapped_s2 = Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x7f80, 0x03d5);

        // ::1 and ::ffff:127.0.0.0/104 are ALWAYS denied on bind & connect!
        assert_eq!(simulate(&conn6, s6(Ipv6Addr::LOCALHOST, STEAM_UI_PORT)), SimVerdict::Deny);
        assert_eq!(simulate(&conn6, s6(v4mapped_lo, STEAM_UI_PORT)), SimVerdict::Deny);
        assert_eq!(simulate(&conn6, s6(v4mapped_s2, STEAM_UI_PORT)), SimVerdict::Deny);
        assert_eq!(simulate(&bind6, s6(Ipv6Addr::LOCALHOST, STEAM_UI_PORT)), SimVerdict::Deny);
        assert_eq!(simulate(&bind6, s6(v4mapped_lo, STEAM_UI_PORT)), SimVerdict::Deny);

        // Wildcard `::` bind on :57343, Owner :47989, or Seat 2 :48200 denied; Seat 1 :48100 allowed.
        assert_eq!(simulate(&bind6, s6(Ipv6Addr::UNSPECIFIED, STEAM_UI_PORT)), SimVerdict::Deny);
        assert_eq!(simulate(&bind6, s6(Ipv6Addr::UNSPECIFIED, 47_989)), SimVerdict::Deny);
        assert_eq!(simulate(&bind6, s6(Ipv6Addr::UNSPECIFIED, 48_200)), SimVerdict::Deny);
        assert_eq!(
            simulate(&bind6, s6(Ipv6Addr::UNSPECIFIED, 48_100)),
            SimVerdict::Allow(s6(Ipv6Addr::UNSPECIFIED, 48_100))
        );

        // Public IPv6 connect stays allowed.
        let pub6 = "2001:db8::1".parse::<Ipv6Addr>().unwrap();
        assert_eq!(simulate(&conn6, s6(pub6, 443)), SimVerdict::Allow(s6(pub6, 443)));
    }
}
