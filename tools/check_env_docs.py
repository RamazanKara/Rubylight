#!/usr/bin/env python3
"""Check that project-prefixed environment variables read by programs are documented.

Scans production Rust and C/C++/ObjC sources for runtime environment variable
reads and `const *_ENV` / `*_ENVIRONMENT` declarations using project prefixes
(`RUBYLIGHT_`, `BUTTERPOLLO_`, `NIGHTJAR_`, `NJ_`, `RL_`, `APOLLO_`). Each
variable must either appear in repository Markdown documentation or be listed
in `INTERNAL_ENV_VARS` with a short reason.

Usage:
    python3 tools/check_env_docs.py [--root PATH] [--list]
"""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parent.parent

SCAN_DIRS = (
    "rust",
    "client/protocol",
    "client/app/src/main/jni",
)

DOC_DIRS = (
    "docs",
    "client/docs",
)

DOC_FILES = (
    "README.md",
    "client/README.md",
)

SOURCE_SUFFIXES = (".rs", ".c", ".cpp", ".m", ".mm")

SKIP_PATH_PARTS = (
    "/tests/",
    "/vendor/",
    "/examples/",
    "/benches/",
)

SKIP_FILENAMES = (
    "build.rs",
    "build_shaders.rs",
    "tests.rs",
    "interactive_shots.rs",
)

SKIP_SUFFIXES = (
    "_test.rs",
    "_tests.rs",
    "test.rs",
)

# Short list of internal, test-hook, probe, and harness variables that are not
# intended as user-facing or developer-facing runtime options.
INTERNAL_ENV_VARS: dict[str, str] = {
    "BUTTERPOLLO_DISPLAY_WATCH_GEN": "internal display-recovery watcher generation marker",
    "BUTTERPOLLO_TEST_FAIL_DISPLAY_TARGET": "internal fault-injection hook for display topology tests",
    "BUTTERPOLLO_TEST_FAULT_DIR": "internal fault-injection directory for soak tests",
    "BUTTERPOLLO_TEST_MOTION_FOREGROUND": "internal test hook for motion_probe binary",
    "BUTTERPOLLO_TEST_MOTION_REPAINTER": "internal test hook for motion_probe binary",
    "BUTTERPOLLO_TEST_PRESENT_STATS": "internal test hook for motion_probe binary",
    "BUTTERPOLLO_TEST_TONE_PATTERN": "internal test hook for audio_probe binary",
    "NIGHTJAR_FLATPAK_SAVED_PRELOAD": "internal handoff variable set by Flatpak launcher script",
    "NIGHTJAR_MAC_AWAKE": "developer override for the Mac app's steadier-frames setting, described in client/protocol/desktop/README.md",
    "NIGHTJAR_MCP_SESSION_ID": "internal IPC session identifier passed to MCP bridge",
    "NIGHTJAR_SCREENSHOT_DIR": "internal screenshot output directory for desktop UI captures",
    "NIGHTJAR_SHOTS_BEHIND": "internal screenshot harness option in desktop-ui/src/shot.rs",
    "NIGHTJAR_SHOTS_SCALE": "internal screenshot harness scale in desktop-ui/src/shot.rs",
    "NIGHTJAR_TEST_COMMAND_OWNER": "internal test hook for client command ownership",
    "RUBYLIGHT_LIMITER_FILE": "internal path passed to the Linux limiter helper process",
    "RUBYLIGHT_MENU": "internal macOS tray menu mode switch",
    "RUBYLIGHT_CONFIG_DIR": "internal profile folder handed to a managed seat's host by rubylight-seats",
    "RUBYLIGHT_SEAT_BASE_PORT": "internal port handed to a managed seat's host by rubylight-seats",
    "RUBYLIGHT_SEAT_NAME": "internal name handed to a managed seat's host by rubylight-seats",
    "RUBYLIGHT_SIGNED_APP": "internal macOS updater path override for signed app tests",
    "RUBYLIGHT_TEST_APPROVAL_REVEAL_OUT": "internal output path handed to the approval window's child test process",
    "RUBYLIGHT_WORKSTATION_IDLE": "internal workstation probe idle setting",
    "RUBYLIGHT_WORKSTATION_INPUT_SETTINGS": "internal workstation probe input setting",
    "RUBYLIGHT_WORKSTATION_ITERATIONS": "internal workstation endurance probe iteration count",
    "RUBYLIGHT_WORKSTATION_SOAK_SECONDS": "internal workstation endurance probe duration",
    "RUBYLIGHT_WORKSTATION_TRIAL": "internal workstation probe trial identifier",
}

_PREFIX = r"(?:RUBYLIGHT|BUTTERPOLLO|NIGHTJAR|NJ|RL|APOLLO)_[A-Z0-9_]+"
_READ_RE = re.compile(
    rf"(?:(?:std::)?env::var(?:_os)?|getenv|env_flag|env_bool|env_on|env_switch"
    rf"|env_enabled|env_value|env_parse|read_env)\s*\(\s*(?:c)?\"({_PREFIX})\""
)
_CONST_RE = re.compile(
    rf"const\s+[A-Z0-9_]*(?:ENV|ENVIRONMENT)[A-Z0-9_]*\s*:\s*&str\s*=\s*\"({_PREFIX})\""
)
_CFG_TEST_RE = re.compile(r"^\s*#\[cfg\([^)]*\btest\b[^)]*\)\]")


def strip_cfg_test(text: str) -> str:
    """Remove `#[cfg(test)]` items from Rust source so test-only reads are excluded."""
    lines = text.splitlines()
    out: list[str] = []
    i = 0
    while i < len(lines):
        if _CFG_TEST_RE.match(lines[i]):
            j = i + 1
            while j < len(lines) and "{" not in lines[j] and not lines[j].rstrip().endswith(";"):
                j += 1
            if j < len(lines) and "{" in lines[j]:
                depth = 0
                while j < len(lines):
                    depth += lines[j].count("{") - lines[j].count("}")
                    j += 1
                    if depth <= 0:
                        break
                i = j
                continue
            i = j + 1
            continue
        out.append(lines[i])
        i += 1
    return "\n".join(out)


def _should_skip_source(rel_posix: str, name: str) -> bool:
    padded = f"/{rel_posix}"
    if any(part in padded for part in SKIP_PATH_PARTS):
        return True
    if name in SKIP_FILENAMES:
        return True
    if any(name.endswith(sfx) for sfx in SKIP_SUFFIXES):
        return True
    return False


SKIP_DIRS = frozenset({
    "target",
    "vendor",
    "tests",
    "examples",
    "benches",
    "node_modules",
    ".git",
    "__pycache__",
})


def find_env_reads(root: Path) -> dict[str, list[str]]:
    """Return mapping of env var name -> sorted list of relative source files reading it."""
    found: dict[str, set[str]] = {}
    for top in SCAN_DIRS:
        top_dir = root / top
        if not top_dir.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(top_dir):
            dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
            for filename in sorted(filenames):
                if not filename.endswith(SOURCE_SUFFIXES):
                    continue
                path = Path(dirpath) / filename
                rel = path.relative_to(root).as_posix()
                if _should_skip_source(rel, filename):
                    continue
                text = path.read_text(encoding="utf-8", errors="ignore")
                if filename.endswith(".rs"):
                    text = strip_cfg_test(text)
                for pattern in (_READ_RE, _CONST_RE):
                    for match in pattern.finditer(text):
                        found.setdefault(match.group(1), set()).add(rel)
    return {name: sorted(paths) for name, paths in sorted(found.items())}


def read_doc_corpus(root: Path) -> str:
    """Concatenate repository Markdown docs searched for documented env var names."""
    chunks: list[str] = []
    for doc_dir in DOC_DIRS:
        d = root / doc_dir
        if not d.is_dir():
            continue
        for path in sorted(d.rglob("*.md")):
            if path.is_file():
                chunks.append(path.read_text(encoding="utf-8", errors="ignore"))
    for doc_file in DOC_FILES:
        p = root / doc_file
        if p.is_file():
            chunks.append(p.read_text(encoding="utf-8", errors="ignore"))
    return "\n".join(chunks)


def check_repo(root: Path) -> list[str]:
    """Return a list of documentation errors for environment variables in `root`."""
    reads = find_env_reads(root)
    docs = read_doc_corpus(root)
    errors: list[str] = []

    for name, files in reads.items():
        if name in docs:
            continue
        if name in INTERNAL_ENV_VARS:
            continue
        where = ", ".join(files[:2])
        if len(files) > 2:
            where += f" (+{len(files) - 2} more)"
        errors.append(
            f"{name}: undocumented environment variable read in {where} "
            f"(document it in docs/environment.md or add it to INTERNAL_ENV_VARS with a reason)"
        )

    for name in sorted(INTERNAL_ENV_VARS):
        if name in docs:
            errors.append(
                f"{name}: listed in INTERNAL_ENV_VARS but now documented; remove it from INTERNAL_ENV_VARS"
            )
        elif name not in reads:
            errors.append(
                f"{name}: listed in INTERNAL_ENV_VARS but no longer read in scanned sources; remove it"
            )

    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Verify project-prefixed environment variables are documented."
    )
    parser.add_argument("--root", type=Path, default=ROOT, help="Repository root to check.")
    parser.add_argument("--list", action="store_true", help="Print all discovered env vars.")
    args = parser.parse_args(argv)
    root = args.root.resolve()

    if args.list:
        reads = find_env_reads(root)
        docs = read_doc_corpus(root)
        for name, files in reads.items():
            status = "doc" if name in docs else ("internal" if name in INTERNAL_ENV_VARS else "MISSING")
            print(f"{status:8s} {name}  ({files[0]})")
        return 0

    errors = check_repo(root)
    if errors:
        for err in errors:
            print(err, file=sys.stderr)
        print(f"check_env_docs: {len(errors)} issue(s) found", file=sys.stderr)
        return 1
    print("check_env_docs: OK")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
