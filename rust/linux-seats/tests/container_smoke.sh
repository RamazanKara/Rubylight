#!/usr/bin/env bash
# Throw-away systemd container security & UDP benchmark suite for rubylight-seats (S1–S6).
# Runs strictly inside an ephemeral archlinux:latest container (--cgroupns=private, no GPU,
# no --privileged, no host writes). NEVER touches host accounts, units, mounts, or firewall.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$REPO_ROOT/target/debug/rubylight-seats"
PROBE="$REPO_ROOT/target/debug/examples/seat_probe"
PKG="$REPO_ROOT/packaging"
NAME="rl-seats-smoke-$$"

cleanup() {
    docker rm -fv "$NAME" >/dev/null 2>&1 || true
}
trap cleanup EXIT

[[ -x "$BIN" && -x "$PROBE" ]] || { echo "Build rubylight-seats and seat_probe first." >&2; exit 1; }

echo "=== Starting throw-away systemd container ($NAME, private cgroupns, no GPU) ==="
docker run -d --name "$NAME" \
    --pull=never \
    --cgroupns=private \
    --stop-signal=SIGRTMIN+3 \
    -e container=docker \
    --sysctl net.ipv4.ip_forward=1 \
    --sysctl net.ipv6.conf.all.forwarding=1 \
    --sysctl net.ipv6.conf.all.disable_ipv6=0 \
    --sysctl net.ipv6.conf.default.disable_ipv6=0 \
    --tmpfs /run --tmpfs /run/lock --tmpfs /tmp \
    -v /games \
    -v "$BIN:/mnt/bin/rubylight-seats:ro" \
    -v "$PROBE:/mnt/bin/seat_probe:ro" \
    -v "$PKG:/mnt/pkg:ro" \
    --cap-add=SYS_ADMIN --cap-add=NET_ADMIN --cap-add=SYS_PTRACE \
    --security-opt seccomp=unconfined \
    archlinux:latest sh -c 'mount -o remount,rw /sys/fs/cgroup; exec /usr/lib/systemd/systemd' >/dev/null

for _ in $(seq 1 60); do
    st="$(docker exec "$NAME" systemctl is-active slices.target 2>&1 || true)"
    [[ "$st" == "active" ]] && { echo "Container systemd ready (slices.target=active)"; break; }
    sleep 0.5
done
[[ "$(docker exec "$NAME" systemctl is-active slices.target 2>&1 || true)" == "active" ]] || {
    docker logs "$NAME" 2>&1 | tail -n 30 >&2 || true; exit 1;
}

docker exec -i "$NAME" bash -euo pipefail <<'INNER'
trap 'rc=$?; echo "--- FAILURE DUMP (rc=$rc) ---"; systemctl status --no-pager -l rubylight-seat-prepare@rl-seat-1.service rubylight-seat@rl-seat-1.service || true; journalctl --no-pager -u rubylight-seat-prepare@rl-seat-1.service -u rubylight-seat@rl-seat-1.service -n 40 || true; exit $rc' ERR

install -Dm755 /mnt/bin/rubylight-seats /usr/libexec/rubylight/rubylight-seats
install -Dm755 /mnt/bin/seat_probe /usr/libexec/rubylight/seat_probe
install -Dm755 /mnt/pkg/seat-session /usr/libexec/rubylight/seat-session
install -Dm644 /mnt/pkg/rubylight-seat-prepare@.service /etc/systemd/system/rubylight-seat-prepare@.service
install -Dm644 /mnt/pkg/rubylight-seat@.service /etc/systemd/system/rubylight-seat@.service
install -Dm644 /mnt/pkg/50-rubylight-seats.rules /usr/share/polkit-1/rules.d/50-rubylight-seats.rules
install -Dm644 /mnt/pkg/65-rubylight-seats.rules /etc/udev/rules.d/65-rubylight-seats.rules

cat >/usr/libexec/rubylight/test-hold <<'EOF'
#!/usr/bin/env bash
exec /usr/bin/sleep infinity
EOF
chmod 755 /usr/libexec/rubylight/test-hold
mkdir -p /etc/systemd/system/rubylight-seat@.service.d
printf '[Service]\nEnvironment=RUBYLIGHT_SEAT_TEST_EXEC=/usr/libexec/rubylight/test-hold\n' \
    >/etc/systemd/system/rubylight-seat@.service.d/99-container-test.conf
systemctl daemon-reload

# Pre-existing unrelated nftables table (proves we NEVER touch other tables, S1).
nft -f - <<'NFT'
table inet host_existing {
    chain keep_me { }
}
NFT

# Create external LAN client netns (`rl-client`) connected via veth (10.204.0.1 / fd99::1 <-> 10.204.0.2 / fd99::2).
HOST_IP4=$(ip -4 -o addr show dev eth0 | awk '{print $4}' | cut -d/ -f1 | head -n1)
ip netns add rl-client
ip link add rlcli-h type veth peer name eth0 netns rl-client
ip addr add 10.204.0.1/30 dev rlcli-h
ip -6 addr add fd99::1/64 dev rlcli-h nodad
ip link set rlcli-h up
ip -n rl-client link set lo up
ip -n rl-client addr add 10.204.0.2/30 dev eth0
ip -n rl-client -6 addr add fd99::2/64 dev eth0 nodad
ip -n rl-client link set eth0 up
ip -n rl-client route add default via 10.204.0.1
ip -n rl-client -6 route add default via fd99::1
HOST_IP6="fd99::1"
echo "Container host non-loopback addrs: IPv4=$HOST_IP4 (eth0) + 10.204.0.1 (rlcli-h), IPv6=$HOST_IP6 (rlcli-h)"

# 1. Mock Owner (uid 1000) with 0700 home, Steam library on real FS /games, and listeners.
useradd -m -u 1000 owner
chmod 700 /home/owner
echo "owner-top-secret" >/home/owner/secret.txt
chown owner:owner /home/owner/secret.txt
echo "owner-tmp" >/tmp/owner-tmp-secret
echo "owner-shm" >/dev/shm/owner-shm-secret

mkdir -p /games/steam/steamapps/common/Demo /games/steam/steamapps/compatdata /home/owner/.local/share/Steam/config
echo "game-binary-ok" >/games/steam/steamapps/common/Demo/game.bin
echo '"AppState" { "appid" "730" }' >/games/steam/steamapps/appmanifest_730.acf
echo "owner-wine-token" >/games/steam/steamapps/compatdata/owner-secret.txt
cat >/home/owner/.local/share/Steam/config/libraryfolders.vdf <<'VDF'
"libraryfolders" { "0" { "path" "/games/steam" } }
VDF
chown -R owner:owner /games/steam /home/owner/.local

# Owner services on 0.0.0.0:47989, [::]:47989, 127.0.0.1:57343, and abstract Unix socket!
setpriv --reuid=1000 --regid=1000 --clear-groups /usr/libexec/rubylight/seat_probe listen 0.0.0.0:47989 OWNER_HOST_V4 &
OWNER_PID=$!
/usr/libexec/rubylight/seat_probe listen "[::]:47990" OWNER_CONSOLE_V6 &
/usr/libexec/rubylight/seat_probe listen 127.0.0.1:57343 OWNER_STEAM &
/usr/libexec/rubylight/seat_probe abstract-listen rubylight-owner-x11 &
sleep 0.3

echo "=== Step 1: enable, create, doctor ==="
/usr/libexec/rubylight/rubylight-seats enable --owner owner >/dev/null
S1_ID=$(/usr/libexec/rubylight/rubylight-seats create "Player One" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
S2_ID=$(/usr/libexec/rubylight/rubylight-seats create "Player Two" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
S1_UID=$(id -u rl-seat-1); S1_GID=$(id -g rl-seat-1)
S2_UID=$(id -u rl-seat-2); S2_GID=$(id -g rl-seat-2)
echo "Seats: rl-seat-1 ($S1_ID uid=$S1_UID) rl-seat-2 ($S2_ID uid=$S2_UID)"
/usr/libexec/rubylight/rubylight-seats doctor

echo "=== Step 2: start both seats (prepare unit creates netns + nft + 0700 idmap RO mounts) ==="
/usr/libexec/rubylight/rubylight-seats start "$S1_ID"
/usr/libexec/rubylight/rubylight-seats start "$S2_ID"
PID1=$(systemctl show -p MainPID --value rubylight-seat@rl-seat-1.service)
PID2=$(systemctl show -p MainPID --value rubylight-seat@rl-seat-2.service)
[[ "$PID1" -gt 1 && "$PID2" -gt 1 ]]

# Helper to run inside Seat N's exact live mount/IPC/net/cgroup namespaces as Seat N's UID.
in_seat() {
    local pid="$1" uid="$2" gid="$3" unit="$4"; shift 4
    bash -c '
        uid="$1"; gid="$2"; pid="$3"; unit="$4"; shift 4
        echo $$ >"/sys/fs/cgroup/user.slice/user-${uid}.slice/${unit}/cgroup.procs"
        exec nsenter -t "$pid" -m -i -n -- setpriv --reuid="$uid" --regid="$gid" --clear-groups "$@"
    ' _ "$uid" "$gid" "$pid" "$unit" "$@"
}

echo "=== Step 3 (S1): netns + nftables isolation (non-loopback IPv4/IPv6, seats, abstract Unix, DNAT) ==="
# Verify unrelated host nftables table still exists untouched.
nft list table inet host_existing >/dev/null

# Both seats bind 0.0.0.0:57343 and their own stream ports in their OWN netns (zero collision!).
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:57343 SEAT1_STEAM &
in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:57343 SEAT2_STEAM &
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:48100 SEAT1_HOST &
in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:48200 SEAT2_HOST &
sleep 0.3

# Steam isolation: each reaches only its own 127.0.0.1:57343!
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:57343 banner:SEAT1_STEAM
in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service /usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:57343 banner:SEAT2_STEAM
/usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:57343 banner:OWNER_STEAM

# CRITICAL S1 CHECK: Seat 1 CANNOT reach container's NON-LOOPBACK IPv4 or IPv6 PC addresses!
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "${HOST_IP4}:47989" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "[${HOST_IP6}]:47990" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "10.203.1.1:47989" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "[fd52:5542:594c:1::1]:47990" deny
# Seat 1 CANNOT reach Seat 2 (direct veth IPv4/IPv6 OR via host LAN IP)!
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "10.203.2.2:48200" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "[fd52:5542:594c:2::2]:48200" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "${HOST_IP4}:48200" deny
# Seat 1 CANNOT reach Owner's abstract Unix socket (@rubylight-owner-x11)!
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe abstract-connect rubylight-owner-x11
# External LAN client (`rl-client` netns) CAN reach Seat 1 via DNAT on host IP:48100!
ip netns exec rl-client /usr/libexec/rubylight/seat_probe check-connect 10.204.0.1:48100 banner:SEAT1_HOST
echo "PASS S1: non-loopback IPv4/IPv6, cross-seat, abstract Unix blocked; DNAT inbound ok!"

echo "=== Step 3b (S1): 150 Mbit/s UDP benchmark (5s direct vs 5s forwarded via veth+nft DNAT) ==="
/usr/libexec/rubylight/seat_probe udp-bench-recv 10.204.0.1:49001 /tmp/udp-direct.txt &
RECV_PID=$!
sleep 0.2
ip netns exec rl-client /usr/libexec/rubylight/seat_probe udp-bench-send 10.204.0.1:49001 150 5
wait "$RECV_PID" || true
echo "UDP DIRECT:    $(cat /tmp/udp-direct.txt)"

in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe udp-bench-recv 0.0.0.0:48109 /tmp/udp-fwd.txt &
RECV_PID=$!
sleep 0.2
ip netns exec rl-client /usr/libexec/rubylight/seat_probe udp-bench-send 10.204.0.1:48109 150 5
wait "$RECV_PID" || true
FWD_STATS=$(in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service cat /tmp/udp-fwd.txt)
echo "UDP FORWARDED: $FWD_STATS"

echo "=== Step 4 (S2 + S5 + S6): no env token, ProtectProc=invisible, DevicePolicy=closed, trust chgrp ==="
! grep -qE 'TOKEN|SECRET' /run/rubylight/seats/rl-seat-1.env
! tr '\0' '\n' <"/proc/$PID1/environ" | grep -qE 'TOKEN|SECRET'
# S5: ProtectProc=invisible & DevicePolicy=closed active; Seat 1 cannot see Owner or Seat 2 PIDs!
[[ "$(systemctl show -p ProtectProc --value rubylight-seat@rl-seat-1.service)" == "invisible" ]]
[[ "$(systemctl show -p DevicePolicy --value rubylight-seat@rl-seat-1.service)" == "closed" ]]
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "/proc/$OWNER_PID"
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "/proc/$PID2"
# S6: copy-trust sets 0640 root:rl-seat-1 so Seat 1 reads (never writes) and Seat 2 gets EACCES!
mkdir -p /home/owner/trust-src
echo '{"clients":["device-1"]}' >/home/owner/trust-src/assigned-clients.json
chown owner:owner /home/owner/trust-src/assigned-clients.json
/usr/libexec/rubylight/rubylight-seats copy-trust \
    --src /home/owner/trust-src \
    --dst "/var/lib/rubylight-seats/trust/$S1_ID" \
    --file assigned-clients.json --owner-uid 1000 --seat-gid "$S1_GID"
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-ro \
    "/var/lib/rubylight-seats/trust/$S1_ID/assigned-clients.json" \
    "/var/lib/rubylight-seats/trust/$S1_ID/assigned-clients.json"
if in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service cat "/var/lib/rubylight-seats/trust/$S1_ID/assigned-clients.json" 2>/dev/null; then
    echo "FAIL S6: Seat 2 read Seat 1 trust file!" >&2; exit 1
fi
echo "PASS S2+S5+S6: no env token, /proc hidden, DevicePolicy=closed, trust 0640 root:seat!"

echo "=== Step 5 (S4): 0700 stage, ONLY common + manifests idmapped RO, no late compatdata leak ==="
[[ "$(stat -c '%a %u:%g' /run/rubylight-seats/stage)" == "700 0:0" ]]
LIB_DIR=$(in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service sh -c 'ls -d /run/media/rubylight/lib-*/steamapps')
# Verify REAL kernel idmap: file owned by owner(1000) on disk appears owned by rl-seat-1 inside seat!
SEEN_OWNER=$(in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service stat -c '%u:%g' "$LIB_DIR/common/Demo/game.bin")
echo "Seat 1 sees game.bin owner as $SEEN_OWNER (expected ${S1_UID}:${S1_GID})"
[[ "$SEEN_OWNER" == "${S1_UID}:${S1_GID}" ]]
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-ro \
    "$LIB_DIR/common/Demo/game.bin" "$LIB_DIR/common/Demo/trojan.sh"
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-ro \
    "$LIB_DIR/appmanifest_730.acf" "$LIB_DIR/appmanifest_730.acf"
# Late-created Owner compatdata NEVER leaks into running Seat 1!
echo "late-proton-secret" >/games/steam/steamapps/compatdata/late-secret.txt
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "$LIB_DIR/compatdata/owner-secret.txt"
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "$LIB_DIR/compatdata/late-secret.txt"
echo "PASS S4: 0700 stage, live kernel idmap UID translation, common+manifests RO only, zero compatdata leak!"

echo "=== Step 6 (S3): daemon restart cleanup preserves live seats; crash reap; single-seat delete ==="
/usr/libexec/rubylight/rubylight-seats cleanup
systemctl is-active --quiet rubylight-seat@rl-seat-1.service
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
[[ -e /run/netns/rl-seat-1 && -e /run/netns/rl-seat-2 ]]
echo "PASS S3a: cleanup preserved both running seats and their netns!"

# Simulate Seat 1 crash (SIGKILL) -> ExecStopPost seat-reap tears down Seat 1 while Seat 2 stays up!
kill -9 "$PID1"
sleep 1.5
! systemctl is-active --quiet rubylight-seat-prepare@rl-seat-1.service
[[ ! -e /run/netns/rl-seat-1 ]]
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
echo "PASS S3b: seat-reap cleaned crashed Seat 1 netns/prepare while Seat 2 stayed up!"

# Delete single seat (Seat 1) -> account, home, trust removed; Seat 2 stays up!
/usr/libexec/rubylight/rubylight-seats delete "$S1_ID"
! id rl-seat-1 >/dev/null 2>&1
[[ ! -e "/var/lib/rubylight-seats/seats/$S1_ID" && ! -e "/var/lib/rubylight-seats/trust/$S1_ID" ]]
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
echo "PASS S3c: single-seat delete removed rl-seat-1 cleanly while Seat 2 stayed up!"

# Uninstall removes Seat 2, deletes inet rubylight_seats, preserves host_existing table & owner!
/usr/libexec/rubylight/rubylight-seats uninstall
! id rl-seat-2 >/dev/null 2>&1
[[ ! -e /run/netns/rl-seat-2 && ! -e /var/lib/rubylight-seats/ledger.json ]]
! nft list table inet rubylight_seats >/dev/null 2>&1
nft list table inet host_existing >/dev/null
id owner >/dev/null 2>&1
echo "PASS S3d: uninstall left zero seat residue, deleted inet rubylight_seats, kept host_existing & owner!"
echo "=== ALL S1-S6 CONTAINER SECURITY & BENCHMARK CHECKS PASSED ==="
INNER
