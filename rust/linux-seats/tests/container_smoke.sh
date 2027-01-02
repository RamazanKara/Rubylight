#!/usr/bin/env bash
# Throw-away systemd container security & lifecycle suite for rubylight-seats (pasta + output nft).
# Runs strictly inside an ephemeral archlinux:latest container (--cgroupns=private, no GPU,
# ip_forward=0, FORWARD policy DROP, no host writes). NEVER touches host state.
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

echo "=== Starting throw-away systemd container ($NAME, private cgroupns, ip_forward=0, no GPU) ==="
docker run -d --name "$NAME" \
    --pull=never \
    --cgroupns=private \
    --stop-signal=SIGRTMIN+3 \
    -e container=docker \
    --device /dev/net/tun \
    --sysctl net.ipv4.ip_forward=0 \
    --sysctl net.ipv6.conf.all.forwarding=0 \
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
trap 'rc=$?; echo "--- FAILURE DUMP (rc=$rc) ---"; systemctl status --no-pager -l rubylight-seats.service rubylight-seat-prepare@rl-seat-1.service rubylight-seat@rl-seat-1.service || true; journalctl --no-pager -u rubylight-seats.service -u rubylight-seat-prepare@rl-seat-1.service -u rubylight-seat@rl-seat-1.service -n 50 || true; exit $rc' ERR

pacman -Sy --noconfirm passt >/dev/null 2>&1
pasta --version | head -n 1

install -Dm755 /mnt/bin/rubylight-seats /usr/libexec/rubylight/rubylight-seats
install -Dm755 /mnt/bin/seat_probe /usr/libexec/rubylight/seat_probe
install -Dm755 /mnt/pkg/seat-session /usr/libexec/rubylight/seat-session
install -Dm644 /mnt/pkg/rubylight-seats.service /etc/systemd/system/rubylight-seats.service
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

# Hostile ufw/Docker FORWARD policy DROP table (proves pasta coexists & we never touch other tables).
nft -f - <<'NFT'
table inet host_existing {
    chain forward {
        type filter hook forward priority 0; policy drop;
    }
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

# Mock Owner (uid 1000) with 0700 home, Steam library on real FS /games, and listeners.
useradd -m -u 1000 owner
chmod 700 /home/owner
echo "owner-top-secret" >/home/owner/secret.txt
chown owner:owner /home/owner/secret.txt
mkdir -p /games/steam/steamapps/common/Demo /games/steam/steamapps/compatdata /home/owner/.local/share/Steam/config
echo "game-binary-ok" >/games/steam/steamapps/common/Demo/game.bin
echo '"AppState" { "appid" "730" }' >/games/steam/steamapps/appmanifest_730.acf
echo "owner-wine-token" >/games/steam/steamapps/compatdata/owner-secret.txt
cat >/home/owner/.local/share/Steam/config/libraryfolders.vdf <<'VDF'
"libraryfolders" { "0" { "path" "/games/steam" } }
VDF
chown -R owner:owner /games/steam /home/owner/.local

setpriv --reuid=1000 --regid=1000 --clear-groups /usr/libexec/rubylight/seat_probe listen 0.0.0.0:47989 OWNER_HOST_V4 &
OWNER_PID=$!
/usr/libexec/rubylight/seat_probe listen "[::]:47990" OWNER_CONSOLE_V6 &
/usr/libexec/rubylight/seat_probe listen 127.0.0.1:57343 OWNER_STEAM &
/usr/libexec/rubylight/seat_probe abstract-listen rubylight-owner-x11 &
ip netns exec rl-client /usr/libexec/rubylight/seat_probe listen 10.204.0.2:8080 LAN_ROUTER &
sleep 0.3

echo "=== Step 1: start cap-dropped rubylight-seats.service, enable, create, doctor ==="
systemctl start rubylight-seats.service
systemctl is-active --quiet rubylight-seats.service
[[ -S /run/rubylight/pads.sock ]]
/usr/libexec/rubylight/rubylight-seats enable --owner owner >/dev/null
S1_ID=$(/usr/libexec/rubylight/rubylight-seats create "Player One" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
S2_ID=$(/usr/libexec/rubylight/rubylight-seats create "Player Two" | sed -n 's/.*"id": "\([^"]*\)".*/\1/p')
S1_UID=$(id -u rl-seat-1); S1_GID=$(id -g rl-seat-1)
S2_UID=$(id -u rl-seat-2); S2_GID=$(id -g rl-seat-2)
/usr/libexec/rubylight/rubylight-seats doctor

echo "=== Step 2: start both seats (prepare unit launches pasta as rl-pasta + output nft + idmap RO) ==="
/usr/libexec/rubylight/rubylight-seats start "$S1_ID"
/usr/libexec/rubylight/rubylight-seats start "$S2_ID"
PID1=$(systemctl show -p MainPID --value rubylight-seat@rl-seat-1.service)
PID2=$(systemctl show -p MainPID --value rubylight-seat@rl-seat-2.service)
[[ "$PID1" -gt 1 && "$PID2" -gt 1 ]]
[[ "$(cat /proc/sys/net/ipv4/ip_forward)" == "0" ]]
[[ "$(cat /proc/sys/net/ipv6/conf/all/forwarding)" == "0" ]]
grep -q '"Player One"' /run/rubylight/seats-live.json
grep -q '48100' /run/rubylight/seats-live.json
grep -q '"Player Two"' /run/rubylight/seats-live.json
grep -q '48200' /run/rubylight/seats-live.json
echo "Verified ip_forward=0, ipv6.conf.all.forwarding=0, and seats-live.json!"

in_seat() {
    local pid="$1" uid="$2" gid="$3" unit="$4"; shift 4
    bash -c '
        uid="$1"; gid="$2"; pid="$3"; unit="$4"; shift 4
        echo $$ >"/sys/fs/cgroup/user.slice/user-${uid}.slice/${unit}/cgroup.procs"
        exec nsenter -t "$pid" -m -i -n -- setpriv --reuid="$uid" --regid="$gid" --clear-groups "$@"
    ' _ "$uid" "$gid" "$pid" "$unit" "$@"
}

echo "=== Step 3: pasta + nft output isolation (PC, LAN router, cross-seat, abstract Unix; inbound OK) ==="
nft list table inet host_existing >/dev/null
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:57343 SEAT1_STEAM &
in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:57343 SEAT2_STEAM &
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:48100 SEAT1_HOST &
in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service /usr/libexec/rubylight/seat_probe listen 0.0.0.0:48200 SEAT2_HOST &
sleep 0.3

in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:57343 banner:SEAT1_STEAM
in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service /usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:57343 banner:SEAT2_STEAM
/usr/libexec/rubylight/seat_probe check-connect 127.0.0.1:57343 banner:OWNER_STEAM

# Blocked: PC local IPv4/IPv6, gateway, LAN router, Seat 2, and abstract Unix socket!
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "${HOST_IP4}:47989" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "[${HOST_IP6}]:47990" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "10.204.0.1:47989" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "10.203.1.1:47989" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "10.204.0.2:8080" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "10.203.2.2:48200" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-connect "${HOST_IP4}:48200" deny
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe abstract-connect rubylight-owner-x11
# Allowed: LAN client -> Seat 1 & Seat 2 under FORWARD policy DROP!
ip netns exec rl-client /usr/libexec/rubylight/seat_probe check-connect 10.204.0.1:48100 banner:SEAT1_HOST
ip netns exec rl-client /usr/libexec/rubylight/seat_probe check-connect 10.204.0.1:48200 banner:SEAT2_HOST
# Verify seat resolv.conf points to pasta DNS forwarder.
grep -q "nameserver 10.203.1.1" <(in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service cat /etc/resolv.conf)
echo "PASS pasta + nft output isolation & inbound under FORWARD DROP!"

echo "=== Step 4: S2+S4+S5+S6 checks ==="
! grep -qE 'TOKEN|SECRET' /run/rubylight/seats/rl-seat-1.env
! tr '\0' '\n' <"/proc/$PID1/environ" | grep -qE 'TOKEN|SECRET'
[[ "$(systemctl show -p ProtectProc --value rubylight-seat@rl-seat-1.service)" == "invisible" ]]
[[ "$(systemctl show -p DevicePolicy --value rubylight-seat@rl-seat-1.service)" == "closed" ]]
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "/proc/$OWNER_PID"
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "/proc/$PID2"
mkdir -p /home/owner/trust-src
echo '{"clients":["device-1"]}' >/home/owner/trust-src/assigned-clients.json
chown owner:owner /home/owner/trust-src/assigned-clients.json
/usr/libexec/rubylight/rubylight-seats copy-trust \
    --src /home/owner/trust-src --dst "/var/lib/rubylight-seats/trust/$S1_ID" \
    --file assigned-clients.json --owner-uid 1000 --seat-gid "$S1_GID"
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-ro \
    "/var/lib/rubylight-seats/trust/$S1_ID/assigned-clients.json" \
    "/var/lib/rubylight-seats/trust/$S1_ID/assigned-clients.json"
if in_seat "$PID2" "$S2_UID" "$S2_GID" rubylight-seat@rl-seat-2.service cat "/var/lib/rubylight-seats/trust/$S1_ID/assigned-clients.json" 2>/dev/null; then
    echo "FAIL S6: Seat 2 read Seat 1 trust file!" >&2; exit 1
fi
[[ "$(stat -c '%a %u:%g' /run/rubylight-seats/stage)" == "700 0:0" ]]
LIB_DIR=$(in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service sh -c 'ls -d /run/media/rubylight/lib-*/steamapps')
[[ "$(in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service stat -c '%u:%g' "$LIB_DIR/common/Demo/game.bin")" == "${S1_UID}:${S1_GID}" ]]
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-ro \
    "$LIB_DIR/common/Demo/game.bin" "$LIB_DIR/common/Demo/trojan.sh"
echo "late-proton-secret" >/games/steam/steamapps/compatdata/late-secret.txt
in_seat "$PID1" "$S1_UID" "$S1_GID" rubylight-seat@rl-seat-1.service /usr/libexec/rubylight/seat_probe check-hidden "$LIB_DIR/compatdata/late-secret.txt"
echo "PASS S2+S4+S5+S6!"

echo "=== Step 5: cap-dropped daemon restart, crash reap (ledger+files+mounts clean), delete, uninstall ==="
# Restart real cap-dropped rubylight-seats.service while BOTH seats run!
systemctl restart rubylight-seats.service
systemctl is-active --quiet rubylight-seats.service
systemctl is-active --quiet rubylight-seat@rl-seat-1.service
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
[[ -e /run/netns/rl-seat-1 && -e /run/netns/rl-seat-2 ]]
echo "PASS cap-dropped daemon restart preserved both live seats!"

# Crash Seat 1 (SIGKILL) -> reap stops slice -> tears down pasta/netns -> unmounts -> removes env/drop-in -> sets ledger stopped!
kill -9 "$PID1"
sleep 2
! systemctl is-active --quiet rubylight-seat-prepare@rl-seat-1.service
[[ ! -e /run/netns/rl-seat-1 && ! -e /run/rubylight/seats/rl-seat-1.env ]]
[[ ! -e /run/systemd/system/rubylight-seat@rl-seat-1.service.d/50-rubylight-seat.conf ]]
[[ ! -e "/run/rubylight-seats/stage/$S1_ID" ]]
grep -A5 "\"id\": \"$S1_ID\"" /var/lib/rubylight-seats/ledger.json | grep -q '"state": "stopped"'
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
echo "PASS crash reap cleaned slice, pasta, netns, stage, env, drop-ins, AND ledger.json!"

# Restart crashed Seat 1 immediately (proves active_limit slot was NOT leaked!), then delete Seat 1.
/usr/libexec/rubylight/rubylight-seats start "$S1_ID"
systemctl is-active --quiet rubylight-seat@rl-seat-1.service
/usr/libexec/rubylight/rubylight-seats delete "$S1_ID"
! id rl-seat-1 >/dev/null 2>&1
[[ ! -e "/var/lib/rubylight-seats/seats/$S1_ID" && ! -e "/var/lib/rubylight-seats/trust/$S1_ID" ]]
systemctl is-active --quiet rubylight-seat@rl-seat-2.service
echo "PASS restart-after-crash + single-seat delete while Seat 2 stayed up!"

# Uninstall cleans Seat 2, rl-pasta, inet rubylight_seats, leaves host_existing & owner untouched.
/usr/libexec/rubylight/rubylight-seats uninstall
! id rl-seat-2 >/dev/null 2>&1
! id rl-pasta >/dev/null 2>&1
[[ ! -e /run/netns/rl-seat-2 && ! -e /var/lib/rubylight-seats/ledger.json && ! -e /run/rubylight/seats-live.json && ! -e /run/rubylight/pads.sock ]]
! nft list table inet rubylight_seats >/dev/null 2>&1
nft list table inet host_existing >/dev/null
id owner >/dev/null 2>&1
echo "PASS uninstall left zero residue, removed rl-pasta & inet rubylight_seats, kept host_existing & owner!"
echo "=== ALL PASTA + RECHECK CONTAINER SECURITY CHECKS PASSED ==="
INNER
