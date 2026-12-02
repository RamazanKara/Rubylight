"""Isolated 4K120/240 virtual-display A/B throughput benchmark (host fallback vs in-driver encode).

Stages the test driver and host under C:\\src\\butterpollo-release\\vdd-bench\\, delegates driver
installation and isolated SYSTEM host launch to ButterpolloReleaseElevated (vdd-bench-elevated.ps1),
and runs moonlight-client.exe + motion_probe.exe on WinSta0\\Default.

Never touches the installed Rubylight service (isolated ports on 127.0.0.1:48523).
Exit code 3 indicates an AMD video-engine hang: investigate, never retry.
"""
import argparse
import csv
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time
import uuid

REPO = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "rust" / "release"))

import requests
from e2e_host import installed_idle, receiver_path
from gpu_hang import EXIT_GPU_HANG, Guard

ELEVATION_TASK = "ButterpolloReleaseElevated"
STAGE_ROOT = pathlib.Path(r"C:\src\butterpollo-release\vdd-bench")
WEBRTC_REQ_DIR = pathlib.Path(r"C:\src\butterpollo-release\webrtc-e2e")
HOST_STAGE = pathlib.Path(r"C:\tests\webrtc-host")
HOST_TASK = "RubylightWebrtcE2eHost"
LAUNCHER = r"C:\ProgramData\ButterpolloRelease\system_launch.exe"
DEFAULT_SOURCE_HOST = pathlib.Path(r"D:\CodexArtifacts\vdd-bench\host")
DEFAULT_SOURCE_DRIVER = pathlib.Path(r"D:\CodexArtifacts\vdd-bench\driver")
DEFAULT_CLIENT = pathlib.Path(r"C:\src\butterpollo-release\fixtures\moonlight-client.exe")


def copy_tree(src: pathlib.Path, dst: pathlib.Path):
    dst.mkdir(parents=True, exist_ok=True)
    res = subprocess.run(
        ["robocopy", str(src), str(dst), "/MIR", "/R:2", "/W:1", "/NFL", "/NDL", "/NJH", "/NJS", "/NP"],
        capture_output=True,
        text=True,
    )
    if res.returncode >= 8:
        raise RuntimeError(f"robocopy {src} -> {dst} failed ({res.returncode}): {res.stdout} {res.stderr}")


def wait_elevation_ready(timeout_s=30):
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        res = subprocess.run(
            ["schtasks", "/Query", "/TN", ELEVATION_TASK, "/FO", "LIST"],
            capture_output=True, text=True, errors="replace",
        )
        out = res.stdout
        if "Running" not in out and "Wird ausgef" not in out:
            return
        time.sleep(0.3)


def elevate(steps, req_dir=STAGE_ROOT, timeout_s=120):
    wait_elevation_ready(30)
    req_dir.mkdir(parents=True, exist_ok=True)
    req_path = req_dir / "request.json"
    ans_path = req_dir / "result.json"
    token = uuid.uuid4().hex
    ans_path.unlink(missing_ok=True)
    req_path.write_text(json.dumps({"id": token, "steps": steps}), encoding="utf-8")
    subprocess.run(["schtasks", "/Run", "/TN", ELEVATION_TASK], check=True, capture_output=True)
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        time.sleep(0.5)
        if ans_path.exists():
            try:
                got = json.loads(ans_path.read_text(encoding="utf-8-sig"))
            except ValueError:
                continue
            if got.get("id") == token:
                results = got.get("results", [])
                if not isinstance(results, list):
                    results = [results]
                wait_elevation_ready(15)
                return results
    req_path.unlink(missing_ok=True)
    raise RuntimeError(
        "ButterpolloReleaseElevated did not answer within timeout; "
        "ensure rust/release/elevation.ps1 has been run elevated"
    )


def stop_system_host():
    return elevate(
        [
            {"args": ["/End", "/TN", HOST_TASK]},
            {"args": ["/Delete", "/TN", HOST_TASK, "/F"]},
            {"kill": True},
        ],
        req_dir=WEBRTC_REQ_DIR,
    )


def start_system_host(profile: pathlib.Path, host_dir: pathlib.Path):
    tr = (
        f"{LAUNCHER} {host_dir / 'butterpollo.exe'} "
        f"--config-dir {profile} --assets {host_dir / 'assets' / 'web'} "
        f"--bind 127.0.0.1 --no-tray"
    )
    return elevate(
        [
            {
                "args": [
                    "/Create", "/TN", HOST_TASK, "/TR", tr,
                    "/SC", "ONCE", "/ST", "23:59", "/RU", "SYSTEM", "/RL", "HIGHEST", "/F",
                ]
            },
            {"args": ["/Run", "/TN", HOST_TASK]},
        ],
        req_dir=WEBRTC_REQ_DIR,
    )


def percentile(values, p):
    if not values:
        return None
    s = sorted(values)
    idx = min(len(s) - 1, max(0, int(round((p / 100.0) * (len(s) - 1)))))
    return s[idx]


def parse_frames_csv(path: pathlib.Path):
    if not path.is_file():
        return {"frames_total": 0}
    with path.open(newline="", encoding="utf-8", errors="replace") as f:
        rows = list(csv.DictReader(f))
    if len(rows) < 2:
        return {"frames_total": len(rows)}
    cols = list(rows[0].keys())
    ts_col = next(
        (c for c in ("receive_ms", "complete_ms", "decoded_ms", "present_ms", "arrival_ms") if c in cols),
        None,
    )
    intervals_ms = []
    duration_s = None
    steady_count = len(rows)
    if ts_col:
        ts = []
        for r in rows:
            try:
                ts.append(float(r[ts_col]))
            except (TypeError, ValueError):
                pass
        if len(ts) >= 2:
            t0 = ts[0]
            steady = [t for t in ts if (t - t0) >= 3000.0]
            if len(steady) >= 2:
                ts = steady
            steady_count = len(ts)
            duration_s = max(0.001, (ts[-1] - ts[0]) / 1000.0)
            intervals_ms = [ts[i] - ts[i - 1] for i in range(1, len(ts)) if ts[i] >= ts[i - 1]]
    return {
        "frames_total": len(rows),
        "frames_steady": steady_count,
        "duration_s": round(duration_s, 2) if duration_s else None,
        "fps": round(steady_count / duration_s, 2) if duration_s else None,
        "gap_p50_ms": round(percentile(intervals_ms, 50), 2) if intervals_ms else None,
        "gap_p95_ms": round(percentile(intervals_ms, 95), 2) if intervals_ms else None,
        "gap_p99_ms": round(percentile(intervals_ms, 99), 2) if intervals_ms else None,
        "gap_max_ms": round(max(intervals_ms), 2) if intervals_ms else None,
        "ts_col": ts_col,
    }


def parse_host_log(log_text: str):
    direct_lines = [l for l in log_text.splitlines() if "vdd in-driver encode timings" in l]
    host_lines = [l for l in log_text.splitlines() if "stream timings" in l]
    fallback_lines = [
        l for l in log_text.splitlines()
        if "transitioning from in-driver" in l
        or "in-driver virtual display encode unavailable" in l
        or "in-driver virtual display encode not selected" in l
    ]
    return {
        "in_driver_opened": "in-driver virtual display encoder opened" in log_text,
        "last_vdd_timings": direct_lines[-1] if direct_lines else None,
        "last_host_timings": host_lines[-1] if host_lines else None,
        "fallback_notes": fallback_lines[-5:],
    }


def run_case(host_dir: pathlib.Path, out_dir: pathlib.Path, client: pathlib.Path,
             codec: str, mode: str, seconds: int, bitrate_kbps: int,
             in_driver: bool, case_idx: int = 0, port: int = 48523):
    installed_idle()
    width, height, fps = mode.split("x")
    tag = "in-driver" if in_driver else "host-fallback"
    name = f"{codec}-{mode}-{tag}"
    case = out_dir / name
    if case.exists():
        shutil.rmtree(case)
    # Keep the live profile path short (<261 char schtasks /TR limit) and unique per case
    # because the SYSTEM host creates SYSTEM-only ACLs under `credentials/`.
    profile = STAGE_ROOT / f"c{case_idx}_{int(time.time()) % 10000}"
    (profile / "logs").mkdir(parents=True, exist_ok=True)
    (case / "receiver").mkdir(parents=True)

    conf_lines = [
        f"port = {port}",
        "encoder = amf",
        "capture = auto",
        "virtual_display_mode = shared",
        "virtual_display_layout = extended",
        f"vdd_in_driver_encode = {'true' if in_driver else 'false'}",
        f"minimum_fps_target = {fps}",
        "dd_configuration_option = disabled",
        "dd_resolution_option = disabled",
        "dd_refresh_rate_option = disabled",
        "dd_hdr_option = disabled",
        "dd_always_restore_from_golden = false",
        "dd_config_revert_on_disconnect = false",
        "frame_limiter_enable = false",
        "install_steam_audio_drivers = false",
        "stream_audio = false",
        "upnp = false",
        "enable_discovery = false",
        "vulkan_hdr_layer = false",
        "system_tray = false",
        "updates = off",
    ]
    (profile / "sunshine.conf").write_text("\n".join(conf_lines) + "\n", encoding="utf-8")
    (profile / "apps.json").write_text(
        json.dumps({"apps": [{"name": "Desktop", "cmd": "", "virtual-display": True}]}),
        encoding="utf-8",
    )
    salt = os.urandom(8).hex()
    pw_hash = hashlib.sha256(("rust-smoke-only" + salt).encode()).digest()[::-1].hex().upper()
    (profile / "sunshine_state.json").write_text(
        json.dumps({"username": "test", "salt": salt, "password": pw_hash}),
        encoding="utf-8",
    )

    log = profile / "logs" / "butterpollo.log"
    guard = Guard(log)
    plain = requests.Session()
    plain.trust_env = False
    interop = REPO / "rust" / "tests" / "interop.py"
    motion_probe = client.parent / "motion_probe.exe"

    owned = []

    def spawn(cmd, log_name, **kw):
        f = (case / log_name).open("w", encoding="utf-8", errors="replace")
        p = subprocess.Popen(
            cmd, stdout=f, stderr=subprocess.STDOUT,
            creationflags=subprocess.CREATE_NO_WINDOW, **kw,
        )
        owned.append((p, f))
        return p

    hang = None
    rc = -1
    vdd_display_name = None
    try:
        stop_system_host()
        started = start_system_host(profile, host_dir)
        if any(r["exit"] != 0 for r in started):
            raise RuntimeError(f"start-host failed: {started}")

        deadline = time.monotonic() + 60
        while True:
            ev = guard.check()
            if ev:
                raise RuntimeError(f"GPU_HANG:{ev}")
            if log.exists() and "encoder capability probe completed" in log.read_text(errors="replace"):
                try:
                    if plain.get(f"http://127.0.0.1:{port}/serverinfo", timeout=1).ok:
                        break
                except requests.RequestException:
                    pass
            assert time.monotonic() < deadline, "isolated SYSTEM host did not become ready within 60 s"
            time.sleep(0.25)

        client_env = os.environ.copy()
        client_env["PATH"] = receiver_path(str(host_dir) + os.pathsep + client_env["PATH"])
        client_env["NO_PROXY"] = "*"
        client_env.update(
            BUTTERPOLLO_TEST_HOST="127.0.0.1",
            BUTTERPOLLO_TEST_PORT=str(port),
            BUTTERPOLLO_TEST_CLIENT_EXE=str(client),
            BUTTERPOLLO_TEST_WARMUP_SECONDS="3",
            BUTTERPOLLO_TEST_MIN_FPS="1",
            BUTTERPOLLO_TEST_HW_DECODER="d3d11va",
            BUTTERPOLLO_TEST_TIMING_CSV=str(case / "frames.csv"),
        )
        receiver = spawn(
            [sys.executable, str(interop), str(case / "receiver"),
             codec, width, height, fps, str(seconds), str(bitrate_kbps), "4"],
            "client.log", cwd=case / "receiver", env=client_env,
        )

        motion_started = False
        run_deadline = time.monotonic() + seconds + 120
        while receiver.poll() is None:
            ev = guard.check()
            if ev:
                raise RuntimeError(f"GPU_HANG:{ev}")
            if time.monotonic() > run_deadline:
                raise subprocess.TimeoutExpired(receiver.args, seconds + 120)
            if not motion_started and log.exists() and motion_probe.is_file():
                txt = log.read_text(errors="replace")
                m = re.search(
                    rf"virtual display mode applied output=(\\\\\.\\DISPLAY\d+) stage=\"after layout\" requested={width}x{height}@",
                    txt,
                )
                if m:
                    vdd_display_name = m.group(1)
                    spawn(
                        [str(motion_probe), vdd_display_name, str(seconds + 20),
                         str(case / "motion.json"), str(fps), "256", "noise"],
                        "motion.log", env=os.environ.copy(),
                    )
                    motion_started = True
            time.sleep(0.2)
        rc = receiver.returncode
    except RuntimeError as err:
        if str(err).startswith("GPU_HANG:"):
            hang = str(err)[9:]
        else:
            raise
    finally:
        for p, f in reversed(owned):
            if p.poll() is None:
                p.terminate()
            try:
                p.wait(timeout=10)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait(timeout=30)
            f.close()
        try:
            stop_system_host()
        except Exception as err:
            print(f"WARN: stop-host failed during cleanup: {err}", file=sys.stderr)

    hang = hang or guard.check()
    if hang:
        print(f"FATAL: AMD video-engine hang detected in {name}: {hang}", file=sys.stderr)
        sys.exit(EXIT_GPU_HANG)

    log_text = log.read_text(errors="replace") if log.exists() else ""
    if log.exists():
        (case / "butterpollo.log").write_text(log_text, encoding="utf-8", errors="replace")
    summary = {
        "case": name,
        "codec": codec,
        "mode": mode,
        "bitrate_kbps": bitrate_kbps,
        "vdd_in_driver_encode": in_driver,
        "receiver_rc": rc,
        "vdd_display": vdd_display_name,
        "csv": parse_frames_csv(case / "frames.csv"),
        "host": parse_host_log(log_text),
    }
    (case / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    return summary


def driver_already_installed(inf_path: pathlib.Path) -> bool:
    if not inf_path.is_file():
        return False
    m = re.search(r"DriverVer\s*=\s*[^,\r\n]+,\s*([0-9.]+)", inf_path.read_text(encoding="utf-8", errors="replace"))
    if not m:
        return False
    want_ver = m.group(1).strip()
    out = subprocess.run(
        ["pnputil", "/enum-devices", "/deviceid", r"Root\RubylightVDisplay", "/drivers"],
        capture_output=True, text=True, errors="replace",
    ).stdout
    return want_ver in out


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--source-host", type=pathlib.Path, default=DEFAULT_SOURCE_HOST)
    p.add_argument("--source-driver", type=pathlib.Path, default=DEFAULT_SOURCE_DRIVER)
    p.add_argument("--out", type=pathlib.Path, default=pathlib.Path(r"D:\CodexArtifacts\vdd-bench\results"))
    p.add_argument("--client", type=pathlib.Path, default=DEFAULT_CLIENT)
    p.add_argument("--seconds", type=int, default=15)
    p.add_argument("--bitrate", type=int, default=120000)
    p.add_argument("--skip-install", action="store_true")
    args = p.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)

    staged_host = HOST_STAGE
    staged_driver = STAGE_ROOT / "driver"

    stop_system_host()
    copy_tree(args.source_host, staged_host)
    if not args.skip_install and args.source_driver.is_dir():
        if driver_already_installed(args.source_driver / "rubylight_vdisplay.inf"):
            print("=== rubylight-vdisplay already at staged version; skipping install ===", flush=True)
        else:
            copy_tree(args.source_driver, staged_driver)
            print("=== Installing staged rubylight-vdisplay driver ===", flush=True)
            res = elevate([{"action": "install-driver"}], timeout_s=180)
            print(res[0]["output"], flush=True)
            if res[0]["exit"] not in (0, 259, 3010):
                raise SystemExit(f"install-driver failed (exit {res[0]['exit']})")

    matrix = [
        ("hevc", "3840x2160x120", False),
        ("hevc", "3840x2160x120", True),
        ("av1", "3840x2160x120", False),
        ("av1", "3840x2160x120", True),
        ("hevc", "3840x2160x240", False),
        ("hevc", "3840x2160x240", True),
        ("av1", "3840x2160x240", False),
        ("av1", "3840x2160x240", True),
    ]
    results = []
    for idx, (codec, mode, in_driver) in enumerate(matrix):
        print(f"\n=== Running {codec} {mode} (in_driver={in_driver}) ===", flush=True)
        res = run_case(staged_host, args.out, args.client, codec, mode, args.seconds, args.bitrate, in_driver, case_idx=idx)
        results.append(res)
        c = res["csv"]
        print(
            f"  rc={res['receiver_rc']} in_driver_opened={res['host']['in_driver_opened']} "
            f"fps={c.get('fps')} p50={c.get('gap_p50_ms')}ms p95={c.get('gap_p95_ms')}ms "
            f"p99={c.get('gap_p99_ms')}ms max={c.get('gap_max_ms')}ms",
            flush=True,
        )
        if res["host"]["last_vdd_timings"]:
            print(f"  vdd:  {res['host']['last_vdd_timings']}", flush=True)
        if res["host"]["last_host_timings"]:
            print(f"  host: {res['host']['last_host_timings']}", flush=True)
        for note in res["host"]["fallback_notes"]:
            print(f"  note: {note}", flush=True)

    (args.out / "summary-all.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
    print(f"\nSaved full summary to {args.out / 'summary-all.json'}", flush=True)


if __name__ == "__main__":
    main()
