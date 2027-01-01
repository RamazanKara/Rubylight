"""Unit tests for tools/release_prep.py."""

from __future__ import annotations

import importlib.util
import json
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import release_prep  # noqa: E402


def _git(cwd: pathlib.Path, *args: str) -> str:
    res = subprocess.run(
        ["git", *args],
        cwd=str(cwd),
        check=True,
        capture_output=True,
        text=True,
        encoding="utf-8",
    )
    return res.stdout.strip()


def _init_fixture_repo(dest: pathlib.Path, source: pathlib.Path = ROOT) -> tuple[str, int]:
    """Copy the minimal release files from a checkout into a temporary git repo."""
    files_to_copy = [
        "Cargo.toml",
        "Cargo.lock",
        "README.md",
        "NOTICE",
        "docs/README.md",
        "docs/getting-started.md",
        "rust/README.md",
        "rust/RELEASE_NOTES.md",
        "rust/release/bump.py",
        "rust/release/fragments.py",
        "rust/release/notes.d/README.md",
        "rust/release/service_inputs.py",
        "rust/service/Cargo.toml",
        "rust/service/inputs.txt",
        "rust/service/build.ps1",
        "rust/service/src/main.rs",
        "rust/core/src/update_recovery.rs",
        "rust/core/src/update_files.rs",
        "rust/core/src/state/file.rs",
        "rust/assets/version_info.rs",
        "rust/assets/butterpollo.ico",
        "rust/web/package.json",
        "rust/web/package-lock.json",
        "tools/nightjar_notes.py",
        "client/app/build.gradle",
        "client/notes.d/README.md",
        "client/protocol/desktop/packaging/linux/io.github.ramazankara.nightjar.metainfo.xml",
        "client/scripts/extract_release_notes.py",
    ]
    # Copy all rust/service files so service_inputs.digest matches inputs.txt cleanly.
    for p in (source / "rust/service").rglob("*"):
        if p.is_file() and "target" not in p.relative_to(source / "rust/service").parts[:-1]:
            rel = p.relative_to(source).as_posix()
            if rel not in files_to_copy:
                files_to_copy.append(rel)

    for rel in files_to_copy:
        src = source / rel
        if not src.exists():
            continue
        dst = dest / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dst)

    # Copy workspace member Cargo.toml files needed by bump.py.
    ws = tomllib.loads((source / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["members"]
    for rel in ws:
        src = source / rel / "Cargo.toml"
        dst = dest / rel / "Cargo.toml"
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dst)

    # Ensure clean notes.d directories (keep README.md only).
    for d in (dest / "rust/release/notes.d", dest / "client/notes.d"):
        for f in d.glob("*.md"):
            if f.name.lower() != "readme.md":
                f.unlink()

    # Remove any ## Unreleased block in RELEASE_NOTES.md for clean deterministic baseline.
    rn = dest / "rust/RELEASE_NOTES.md"
    rn_text = re.sub(
        r"(?ms)^## Unreleased\n.*?(?=^## )", "", rn.read_text(encoding="utf-8")
    )
    rn.write_text(rn_text, encoding="utf-8", newline="\n")

    # Stable fixtures still start at the last public release when main already carries the next beta.
    # Normalize the fixture's Nightjar versionName to match cur_ver so client-only hotfix releases
    # (where client/app/build.gradle is ahead of Cargo.toml) keep the synthetic baseline clean.
    cur_ver = release_prep.read_cargo_version(dest)
    if "-beta." in cur_ver:
        stable = re.search(r"\d+\.\d+\.\d+", rn_text.splitlines()[0])[0]
        for name in ("Cargo.toml", "Cargo.lock", "rust/web/package.json", "rust/web/package-lock.json"):
            path = dest / name
            path.write_text(path.read_text(encoding="utf-8").replace(cur_ver, stable), encoding="utf-8", newline="\n")
        cur_ver = stable
    gradle_ver, cur_code = release_prep.read_gradle_version(dest)
    if gradle_ver != cur_ver:
        gradle = dest / "client/app/build.gradle"
        gradle.write_text(
            re.sub(
                r'^(\s*versionName\s+")[^"]+(")',
                rf'\g<1>{cur_ver}\2',
                gradle.read_text(encoding="utf-8"),
                count=1,
                flags=re.MULTILINE,
            ),
            encoding="utf-8",
            newline="\n",
        )
    _git(dest, "init", "-q")
    _git(dest, "config", "user.name", "RamazanKara")
    _git(dest, "config", "user.email", "mail@r-kara.de")
    _git(dest, "add", "-A")
    _git(dest, "commit", "-q", "-m", f"Release {cur_ver}")
    _git(dest, "tag", f"v{cur_ver}")
    return cur_ver, cur_code


def _next_patch(version: str) -> str:
    major, minor, patch = map(int, version.split("-", 1)[0].split("."))
    return f"{major}.{minor}.{patch + 1}"


def _ok_gates(_root: pathlib.Path) -> list[dict]:
    return [
        {"name": "i18n", "command": ["python3", "tools/i18n.py", "check", "--cut"], "ok": True, "returncode": 0, "duration_s": 0.01, "output_tail": []},
        {"name": "git_diff_check", "command": ["git", "diff", "--check"], "ok": True, "returncode": 0, "duration_s": 0.01, "output_tail": []},
    ]


class ReleasePrepUnitTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = pathlib.Path(self.temp.name) / "repo"
        self.root.mkdir()
        self.scratch = pathlib.Path(self.temp.name) / "scratch"
        self.scratch.mkdir()
        self.manifest = self.scratch / "manifest.json"
        self.cur_ver, self.cur_code = _init_fixture_repo(self.root)
        self.next_ver = _next_patch(self.cur_ver)

    def _add_commit(
        self,
        rel_path: str,
        content: str,
        message: str,
        *,
        author_name: str = "RamazanKara",
        author_email: str = "mail@r-kara.de",
    ) -> str:
        p = self.root / rel_path
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8", newline="\n")
        _git(self.root, "add", rel_path)
        _git(
            self.root,
            "-c",
            f"user.name={author_name}",
            "-c",
            f"user.email={author_email}",
            "commit",
            "-q",
            "-m",
            message,
        )
        return _git(self.root, "rev-parse", "HEAD")

    def test_numbered_main_can_be_released_as_stable(self):
        beta = self.next_ver + "-beta.2"
        subprocess.run([sys.executable, "rust/release/bump.py", beta, "--beta-number"],
                       cwd=self.root, check=True, capture_output=True)
        self.assertEqual(release_prep.read_cargo_version(self.root), beta)
        self.assertEqual(release_prep.read_gradle_version(self.root), (beta, self.cur_code))
        # Status and release tests must still start at the public stable tag on numbered main.
        baseline = self.scratch / "baseline"
        self.assertEqual(_init_fixture_repo(baseline, self.root), (self.cur_ver, self.cur_code))
        self.assertEqual(_git(baseline, "tag"), f"v{self.cur_ver}")
        self.assertEqual(release_prep.read_gradle_version(baseline), (self.cur_ver, self.cur_code))
        _git(self.root, "commit", "-qam", f"beta-number: {beta}")
        self._add_commit("rust/release/notes.d/fix.md", "- **Video.** Fix playback.\n", "Fix playback")
        self._add_commit("client/notes.d/fix.md", "## en\n- Fix playback.\n", "Fix playback on Android")
        result = release_prep.run_release_prep(root=self.root, version=self.next_ver, manifest_path=self.manifest,
                                               no_gh=True, gate_runner=_ok_gates)
        self.assertTrue(result["ok"], result["errors"])
        self.assertEqual(release_prep.read_cargo_version(self.root), self.next_ver)
        self.assertEqual(release_prep.read_gradle_version(self.root), (self.next_ver, self.cur_code + 1))
        packet = json.loads((self.scratch / "review-packet.json").read_text(encoding="utf-8"))
        self.assertEqual(packet["prev_tag"], f"v{self.cur_ver}")

    def test_idempotent_full_prep_and_rerun_after_fragments_consumed(self):
        self._add_commit(
            "rust/release/notes.d/a-fix.md",
            "- **Virtual display.** Fixes stale scale on reconnect (#301).\n",
            "Fix virtual display scale on reconnect (#301)",
        )
        self._add_commit(
            "client/notes.d/a-ui.md",
            "## en\n- Faster game list scrolling on Android TV (nightjar#412).\n## desktop\n- Smoother cursor warping on Wayland.\n",
            "Speed up game list scrolling (nightjar#412)",
        )

        # First run: mutates Cargo.toml, RELEASE_NOTES.md, build.gradle, fastlane changelog, deletes fragments.
        res1 = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            no_gh=True,
            gate_runner=_ok_gates,
        )
        self.assertTrue(res1["ok"], res1["errors"])
        self.assertEqual(res1["steps"]["host_bump"]["status"], "bumped")
        self.assertEqual(res1["steps"]["nightjar_bump"]["status"], "bumped")
        self.assertEqual(res1["steps"]["nightjar_bump"]["to_code"], self.cur_code + 1)
        self.assertEqual(res1["steps"]["notes"]["nightjar_status"], "assembled")
        self.assertEqual(release_prep.read_cargo_version(self.root), self.next_ver)
        self.assertEqual(
            release_prep.read_gradle_version(self.root),
            (self.next_ver, self.cur_code + 1),
        )
        metainfo = next(self.root.glob("client/protocol/desktop/packaging/linux/*.metainfo.xml"))
        self.assertEqual(
            metainfo.read_text(encoding="utf-8").count(f'<release version="{self.next_ver}"'), 1
        )
        # Fragments consumed.
        self.assertEqual(
            [p.name for p in (self.root / "rust/release/notes.d").glob("*.md")],
            ["README.md"],
        )
        self.assertEqual(
            [p.name for p in (self.root / "client/notes.d").glob("*.md")],
            ["README.md"],
        )
        # Play changelog written and within 500 chars.
        play_file = (
            self.root
            / f"client/fastlane/metadata/android/en-US/changelogs/{self.cur_code + 1}.txt"
        )
        self.assertTrue(play_file.is_file())
        self.assertIn("Faster game list scrolling", play_file.read_text(encoding="utf-8"))
        # Manifest and review packet exist beside each other.
        self.assertTrue(self.manifest.is_file())
        packet_path = self.manifest.parent / "review-packet.json"
        self.assertTrue(packet_path.is_file())
        packet = json.loads(packet_path.read_text(encoding="utf-8"))
        self.assertEqual(packet["prev_tag"], f"v{self.cur_ver}")
        self.assertEqual(packet["commit_count"], 2)
        issue_keys = {(i["repo"], i["number"]) for i in packet["referenced_issues"]}
        self.assertIn(("Rubylight", 301), issue_keys)
        self.assertIn(("nightjar", 412), issue_keys)

        # Second run with the same manifest: 100% idempotent!
        res2 = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            no_gh=True,
            gate_runner=_ok_gates,
        )
        self.assertTrue(res2["ok"], res2["errors"])
        self.assertEqual(res2["steps"]["host_bump"]["status"], "skipped_already_bumped")
        self.assertEqual(res2["steps"]["nightjar_bump"]["status"], "skipped_already_bumped")
        # versionCode MUST NOT double-increment!
        self.assertEqual(
            release_prep.read_gradle_version(self.root),
            (self.next_ver, self.cur_code + 1),
        )
        self.assertEqual(res2["steps"]["notes"]["nightjar_status"], "skipped_already_assembled")
        # Nothing writes Nightjar's section by itself, and only the tag's build would stop without it.
        unwritten = f"client/RELEASE_NOTES.md has no `## New in {self.next_ver}` yet"
        self.assertTrue(any(w.startswith(unwritten) for w in res2["warnings"]), res2["warnings"])
        notes = self.root / "client/RELEASE_NOTES.md"
        notes.write_text(f"# Notes\n\n## New in {self.next_ver}\n\n- Faster game lists.\n", encoding="utf-8")
        res3 = release_prep.run_release_prep(
            root=self.root, version=self.next_ver, manifest_path=self.manifest, no_gh=True, gate_runner=_ok_gates
        )
        self.assertFalse(any(w.startswith(unwritten) for w in res3["warnings"]), res3["warnings"])

    def test_a_pre_release_with_a_fragment_stays_out_of_the_linux_version_list(self):
        self._add_commit("client/notes.d/a-ui.md", "## en\n- Faster game list.\n", "Speed up the game list")
        metainfo = next(self.root.glob("client/protocol/desktop/packaging/linux/*.metainfo.xml"))
        before = metainfo.read_bytes()
        version = f"{self.next_ver}-rc.1"
        res = release_prep.run_release_prep(
            root=self.root, version=version, manifest_path=self.manifest, no_gh=True, gate_runner=_ok_gates
        )
        self.assertTrue(res["ok"], res["errors"])
        self.assertEqual(res["steps"]["notes"]["nightjar_status"], "assembled")
        self.assertEqual(release_prep.read_gradle_version(self.root), (version, self.cur_code + 1))
        self.assertEqual(metainfo.read_bytes(), before)

    def test_partial_failure_recovery_is_idempotent(self):
        self._add_commit(
            "rust/release/notes.d/a-feature.md",
            "- **New overlay.** Adds live FPS indicator.\n",
            "Add live FPS indicator",
        )

        def failing_gates(_root: pathlib.Path):
            return [
                {"name": "arch_check", "command": ["python3", "tools/arch_check.py"], "ok": False, "returncode": 1, "duration_s": 0.05, "output_tail": ["violation"]},
            ]

        res1 = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            no_gh=True,
            gate_runner=failing_gates,
        )
        self.assertFalse(res1["ok"])
        self.assertIn("gate arch_check failed", res1["errors"][0])
        # Fragments were consumed during bump.py, manifest recorded it.
        self.assertEqual(release_prep.read_cargo_version(self.root), self.next_ver)

        # Re-run after fixing the gate failure -> succeeds cleanly!
        res2 = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            no_gh=True,
            gate_runner=_ok_gates,
        )
        self.assertTrue(res2["ok"], res2["errors"])
        self.assertEqual(res2["steps"]["host_bump"]["status"], "skipped_already_bumped")
        self.assertEqual(
            release_prep.read_gradle_version(self.root),
            (self.next_ver, self.cur_code + 1),
        )

    def test_explicit_nightjar_code_override(self):
        explicit_code = self.cur_code + 5
        self._add_commit(
            "client/notes.d/a.md",
            "## en\n- Explicit code test.\n",
            "Add client note",
        )
        res = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            nightjar_code=explicit_code,
            manifest_path=self.manifest,
            no_gh=True,
            gate_runner=_ok_gates,
        )
        self.assertTrue(res["ok"], res["errors"])
        self.assertEqual(
            release_prep.read_gradle_version(self.root),
            (self.next_ver, explicit_code),
        )
        play_file = (
            self.root
            / f"client/fastlane/metadata/android/en-US/changelogs/{explicit_code}.txt"
        )
        self.assertTrue(play_file.is_file())

    def test_dry_run_and_audit_only_mutate_nothing(self):
        self._add_commit(
            "rust/release/notes.d/a.md",
            "- **Quick fix.** Fixes audio drift.\n",
            "Fix audio drift",
        )
        cargo_before = (self.root / "Cargo.toml").read_text(encoding="utf-8")
        gradle_before = (self.root / "client/app/build.gradle").read_text(encoding="utf-8")
        rn_before = (self.root / "rust/RELEASE_NOTES.md").read_text(encoding="utf-8")

        res_dry = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            dry_run=True,
            no_gh=True,
            gate_runner=_ok_gates,
        )
        self.assertTrue(res_dry["ok"], res_dry["errors"])
        self.assertEqual(res_dry["steps"]["host_bump"]["status"], "would_bump")
        self.assertEqual(res_dry["steps"]["nightjar_bump"]["status"], "would_bump")
        self.assertFalse(self.manifest.exists())
        self.assertEqual((self.root / "Cargo.toml").read_text(encoding="utf-8"), cargo_before)
        self.assertEqual((self.root / "client/app/build.gradle").read_text(encoding="utf-8"), gradle_before)
        self.assertEqual((self.root / "rust/RELEASE_NOTES.md").read_text(encoding="utf-8"), rn_before)
        self.assertTrue((self.root / "rust/release/notes.d/a.md").is_file())

        # Combining --audit-only and --dry-run must also write neither manifest nor review packet.
        res_both = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            dry_run=True,
            audit_only=True,
            no_gh=True,
            gate_runner=_ok_gates,
        )
        self.assertTrue(res_both["ok"], res_both["errors"])
        self.assertFalse(self.manifest.exists())
        self.assertFalse((self.manifest.parent / "review-packet.json").exists())
        self.assertIsNone(res_both["review_packet_path"])
        self.assertEqual((self.root / "Cargo.toml").read_text(encoding="utf-8"), cargo_before)

        res_audit = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            audit_only=True,
            no_gh=True,
            gate_runner=_ok_gates,
        )
        self.assertTrue(res_audit["ok"], res_audit["errors"])
        self.assertTrue((self.manifest.parent / "review-packet.json").is_file())
        self.assertEqual((self.root / "Cargo.toml").read_text(encoding="utf-8"), cargo_before)
        self.assertEqual((self.root / "client/app/build.gradle").read_text(encoding="utf-8"), gradle_before)
        self.assertTrue((self.root / "rust/release/notes.d/a.md").is_file())

    def test_service_inputs_invariant_violation_flags_error_and_risk(self):
        main_rs = self.root / "rust/service/src/main.rs"
        self._add_commit(
            "rust/service/src/main.rs",
            main_rs.read_text(encoding="utf-8") + "\n// touched without bump\n",
            "Modify service without version bump",
        )
        res = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            audit_only=True,
            no_gh=True,
            skip_gates=True,
        )
        self.assertFalse(res["ok"])
        self.assertFalse(res["steps"]["service_inputs"]["ok"])
        self.assertTrue(
            any("service_inputs:" in e and "did not" in e for e in res["errors"]),
            res["errors"],
        )
        risk_codes = {r["code"] for r in res["review_summary"]["risk_flags"]}
        self.assertIn("service_inputs_changed", risk_codes)

    def test_contributor_credit_audit_above_fold_vs_missing_vs_inside_details(self):
        sha = self._add_commit(
            "rust/core/media-policy/src/dummy.rs",
            "//! Dummy\n",
            "Improve encoder defaults (#310)",
            author_name="Alice Example",
            author_email="alice@example.test",
        )

        def fake_pr_fetcher(_root, _shas, _nums, _iso):
            return (
                True,
                [
                    {
                        "number": 310,
                        "title": "Improve encoder defaults",
                        "author_login": "alice",
                        "author_name": "Alice Example",
                        "merged_at": "2026-12-13T00:00:00Z",
                        "merge_commit": sha,
                        "is_external": True,
                        "source": "gh",
                    },
                    {
                        "number": 311,
                        "title": "Maintainer PR",
                        "author_login": "RamazanKara",
                        "author_name": "RamazanKara",
                        "merged_at": "2026-12-13T00:00:00Z",
                        "merge_commit": sha,
                        "is_external": False,
                        "source": "gh",
                    },
                ],
                None,
            )

        # Case 1: Missing credit -> FAIL.
        (self.root / "rust/release/notes.d/a.md").write_text(
            "- Improved encoder defaults.\n", encoding="utf-8"
        )
        res_missing = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            audit_only=True,
            skip_gates=True,
            pr_fetcher=fake_pr_fetcher,
        )
        self.assertFalse(res_missing["ok"])
        self.assertEqual(len(res_missing["steps"]["audit"]["contributor_credits"]["missing"]), 1)

        # Case 2: Credit placed inside <details> -> FAIL.
        audit_inside = release_prep.audit_contributor_credits(
            fake_pr_fetcher(self.root, set(), set(), None)[1],
            "#### Fixes\n\n- Something else.\n\n<details><summary>Under the hood</summary>\n\n"
            "- Improved defaults. Thanks to **Alice Example** (@alice, #310).\n\n</details>\n",
        )
        self.assertFalse(audit_inside["ok"])
        self.assertEqual(len(audit_inside["inside_details"]), 1)
        self.assertEqual(audit_inside["missing"], [])

        # Case 3: Credit above the fold -> PASS.
        (self.root / "rust/release/notes.d/a.md").write_text(
            "- Improved encoder defaults. Thanks to **Alice Example** (@alice, #310).\n",
            encoding="utf-8",
        )
        res_ok = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            audit_only=True,
            skip_gates=True,
            pr_fetcher=fake_pr_fetcher,
        )
        self.assertTrue(res_ok["ok"], res_ok["errors"])
        self.assertEqual(res_ok["steps"]["audit"]["contributor_credits"]["credited_above_fold"], [310])

    def test_cherry_picked_contributor_must_be_thanked_in_the_notes_of_the_app_they_changed(self):
        self._add_commit(
            "client/protocol/dummy.rs",
            "//! Dummy\n",
            "Keep hosts apart\n\nCo-authored-by: Claude Opus 5.6 <noreply@anthropic.com>",
            author_name="Bob Example",
            author_email="42+bob@users.noreply.github.com",
        )
        host_note = self.root / "rust/release/notes.d/a.md"
        client_note = self.root / "client/notes.d/a.md"
        thanks = "Thanks to **Bob Example** (@bob, https://github.com/RamazanKara/nightjar/pull/7)."

        def audit():
            return release_prep.run_release_prep(
                root=self.root,
                version=self.next_ver,
                manifest_path=self.manifest,
                audit_only=True,
                skip_gates=True,
                pr_fetcher=lambda *_: (True, [], None),
            )

        # Thanked for a Nightjar change in the host's notes only.
        host_note.write_text(f"- Companion Nightjar. {thanks}\n", encoding="utf-8")
        client_note.write_text("## en\n- Hosts stay apart.\n", encoding="utf-8")
        res = audit()
        self.assertFalse(res["ok"])
        self.assertEqual(
            [(a["author_name"], a["author_login"], a["product"])
             for a in res["steps"]["audit"]["uncredited_commit_authors"]],
            [("Bob Example", "bob", "Nightjar")],
        )

        client_note.write_text(f"## en\n- Hosts stay apart. {thanks}\n", encoding="utf-8")
        res = audit()
        self.assertTrue(res["ok"], res["errors"])

    def test_a_contributor_who_merged_main_into_a_nightjar_branch_did_not_change_the_host(self):
        # As in the split screen of 8.1.1: Git lists no files for a merge, which looked like a host change.
        main = _git(self.root, "rev-parse", "--abbrev-ref", "HEAD").strip()
        bob = dict(author_name="Bob Example", author_email="42+bob@users.noreply.github.com")
        _git(self.root, "checkout", "-q", "-b", "split-screen")
        self._add_commit("client/protocol/dummy.rs", "//! Dummy\n", "Two PCs on one screen", **bob)
        _git(self.root, "checkout", "-q", main)
        self._add_commit("rust/dummy.rs", "//! Dummy\n", "Host work of the maintainer")
        _git(self.root, "checkout", "-q", "split-screen")
        _git(self.root, "-c", "user.name=Bob Example", "-c", "user.email=42+bob@users.noreply.github.com",
             "merge", "-q", "--no-ff", "-m", "Merge upstream main into split screen", main)
        _, _, commits = release_prep.collect_git_range(self.root, f"v{self.cur_ver}")
        self.assertEqual([c["subject"] for c in commits if c["is_merge"]], ["Merge upstream main into split screen"])
        self.assertEqual(
            [(a["author_name"], a["product"], len(a["commits"]))
             for a in release_prep.external_commit_authors(commits, [])],
            [("Bob Example", "Nightjar", 1)],
        )

    def test_offline_pr_inference_keeps_human_coauthors_after_an_assistant(self):
        assistant = "Co-authored-by: Claude Opus 5.6 <noreply@anthropic.com>"
        human = "Co-authored-by: Alice Example <alice@example.invalid>"

        def commit(number, body, name="RamazanKara", email="mail@r-kara.de"):
            return dict(sha=str(number), date="2026-12-26", subject=f"Fix (#{number})",
                        author_name=name, author_email=email, body=body)

        inferred = release_prep.infer_merged_prs_from_commits([
            commit(315, assistant),
            commit(341, assistant + "\n" + human),
            commit(385, "", "Don", "63401186+donny110@users.noreply.github.com"),
        ])
        self.assertEqual([(pr["number"], pr["author_name"]) for pr in inferred if pr["is_external"]],
                         [(341, "Alice Example"), (385, "Don")])

    def test_commit_authors_leave_out_assistants_and_find_co_authors_in_outside_prs(self):
        def found(body="", files=("rust/a.rs",), author=("RamazanKara", "mail@r-kara.de"), prs=(), numbers=(), sha="c1"):
            commit = dict(sha=sha, short_sha=sha, author_name=author[0], author_email=author[1], body=body,
                          files=list(files), pr_numbers=list(numbers))
            return [(a["author_name"], a["product"]) for a in release_prep.external_commit_authors([commit], list(prs))]

        bob = ("Bob Example", "bob@example.invalid")
        # A Nightjar port has to list its source in rust/THIRD_PARTY.md: still no host change.
        self.assertEqual(found(files=("client/a.rs", "rust/THIRD_PARTY.md"), author=bob), [("Bob Example", "Nightjar")])
        self.assertEqual(found(files=("client/a.rs", "rust/a.rs"), author=bob),
                         [("Bob Example", "Nightjar"), ("Bob Example", "Rubylight")])
        for assistant in ("Copilot <223556219+Copilot@users.noreply.github.com>", "Codex <codex@openai.com>",
                          "GPT-6.3 Astra <noreply@openai.com>",
                          "GPT-6.2 Sol <noreply@openai.com>",
                          "GPT-6.3-Astra <gpt-6.3-astra@users.noreply.github.com>",
                          "DeepSeek V4.1 Flash <noreply@deepseek.com>",
                          "Cursor <cursoragent@cursor.com>", "Claude <noreply@anthropic.com>",
                          "Connector <199175422+chatgpt-codex-connector[bot]@users.noreply.github.com>"):
            self.assertEqual(found(f"Co-authored-by: {assistant}"), [], assistant)
        # Working there, or being called that, is not enough.
        self.assertEqual(found("Co-authored-by: Ann Example <ann@openai.com>"), [("Ann Example", "Rubylight")])
        self.assertEqual(found("Co-authored-by: Ann Example <ann@deepseek.com>"), [("Ann Example", "Rubylight")])
        self.assertEqual(found("Co-authored-by: GPT-6.3-Astra <another@example.org>"), [("GPT-6.3-Astra", "Rubylight")])
        self.assertEqual(found("Co-authored-by: Codex <7+codexfan@users.noreply.github.com>"), [("Codex", "Rubylight")])

        # The audit of merged PRs asks for the PR's author, and only for them.
        pr = dict(number=9, is_external=True, author_login="bob", author_name="Bob Example", merge_commit="c1")
        eve = "Co-authored-by: Eve Example <eve@example.invalid>"
        self.assertEqual(found(eve, author=("bobby", "b@example.invalid"), prs=[pr]), [("Eve Example", "Rubylight")])
        self.assertEqual(found("Co-authored-by: B <42+bob@users.noreply.github.com>", prs=[pr]), [])
        self.assertEqual(found(author=bob, prs=[pr], numbers=[9], sha="c2"), [])
        self.assertEqual(found(author=("Eve Example", "eve@example.invalid"), prs=[pr], numbers=[9], sha="c2"),
                         [("Eve Example", "Rubylight")])

    def test_every_fragment_in_the_repository_can_be_read(self):
        # Otherwise a wrong heading stops the release on the day of the bump.
        root = pathlib.Path(__file__).resolve().parents[1]
        for script, notes in (("tools/nightjar_notes.py", "client/notes.d"), ("rust/release/fragments.py", "rust/release/notes.d")):
            spec = importlib.util.spec_from_file_location(pathlib.Path(script).stem + "_reader", root / script)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            module.read(root / notes)

    def test_one_sentence_can_thank_several_people(self):
        authors = [dict(author_name=name, author_login="", product="Rubylight") for name in ("Ann", "Bob", "Eve")]

        def missing(notes):
            return [a["author_name"] for a in release_prep.audit_commit_author_credits(authors, {"Rubylight": notes})]

        ann, bob, eve = "**Ann** (@ann, #1)", "**Bob** (@bob, https://github.com/RamazanKara/nightjar/pull/2)", "**Eve** (@eve, #3)"
        self.assertEqual(missing(f"- Faster. Thanks to {ann}, {bob} and {eve}."), [])
        self.assertEqual(missing(f"- Faster. Thanks to {ann}, {bob}, and {eve}."), [])
        self.assertEqual(missing(f"- Faster. Thanks to {ann} and {bob}."), ["Eve"])
        self.assertEqual(missing(f"- Faster. Written with {ann} and {bob}, {eve}"), ["Ann", "Bob", "Eve"])
        prs = [dict(number=n, is_external=True, author_login=login, repo="Rubylight") for n, login in ((1, "ann"), (3, "eve"))]
        self.assertTrue(release_prep.audit_contributor_credits(prs, f"- Faster. Thanks to {ann} and {eve}.")["ok"])

    def test_port_credit_leak_audit_catches_leaks_and_passes_clean_repo_notes(self):
        # Real recent sections of rust/RELEASE_NOTES.md must have zero false positives.
        rn = (ROOT / "rust/RELEASE_NOTES.md").read_text(encoding="utf-8")
        for ver in ("7.8.9", "7.8.8", "7.8.7", "7.8.6"):
            sec = release_prep.extract_release_section(rn, ver)
            self.assertIsNotNone(sec, ver)
            leaks = release_prep.audit_port_credits({f"New in {ver}": sec}, ROOT)
            self.assertEqual(leaks, [], f"unexpected false positive in {ver}: {leaks}")

        # Leaked port credits MUST be caught.
        dirty = (
            "#### What's new\n\n"
            "- Added statistical FEC ported from AlkaidLab/foundation-sunshine.\n"
            "- Improved HDR metadata via Foundation Sunshine and dovi_tool.\n"
        )
        leaks = release_prep.audit_port_credits({"draft": dirty}, ROOT)
        matches = {leak["match"].lower() for leak in leaks}
        self.assertIn("ported from", matches)
        self.assertIn("alkaidlab/foundation-sunshine", matches)
        self.assertIn("foundation sunshine", matches)
        self.assertIn("dovi_tool", matches)

    def test_a_port_author_can_also_send_a_pull_request_here(self):
        credit = "Thanks to **Jane Doe** (@jlobue10, [#80](https://github.com/RamazanKara/Rubylight/pull/80))."
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / "CONTRIBUTORS.md").write_text(
                "## Pull requests\n\n[Jane Doe](https://github.com/jlobue10)\n", encoding="utf-8"
            )
            author = {"author_name": "Jane Doe", "author_login": "", "product": "Rubylight"}

            def leaks(line, authors=(author,)):
                return release_prep.audit_port_credits({"draft": line}, root, list(authors))

            self.assertEqual(leaks(credit), [])
            self.assertTrue(leaks(credit, ()))
            self.assertTrue(leaks(credit, [dict(author, author_login="someone-else")]))
            self.assertTrue(leaks(credit.replace("Jane Doe", "Jo Doe")))
            self.assertTrue(leaks(credit.replace("/pull/", "/issues/")))
            self.assertTrue(leaks(credit + " Ported from jlobue10/moonlight-android."))
            self.assertTrue(leaks("@jlobue10. " + credit))
            self.assertTrue(leaks(credit + " @jlobue10"))
            (root / "CONTRIBUTORS.md").write_text("## Testers\n[Jane Doe](https://github.com/jlobue10)\n")
            self.assertTrue(leaks(credit))

    def test_direct_contributor_credit_survives_a_regular_merge_as_well_as_a_cherry_pick(self):
        sha = self._add_commit("rust/gamepad.rs", "//! Input\n", "Fix input (#80)", author_name="Jane Doe",
                               author_email="jane@example.test")
        pr = {"number": 80, "title": "Fix input", "author_name": "Jane Doe", "author_login": "jlobue10",
              "merge_commit": sha, "is_external": True, "source": "gh"}
        (self.root / "CONTRIBUTORS.md").write_text(
            "## Pull requests\n\n[Jane Doe](https://github.com/jlobue10)\n", encoding="utf-8"
        )
        (self.root / "rust/release/notes.d/a.md").write_text(
            "- Fix input. Thanks to **Jane Doe** (@jlobue10, https://github.com/RamazanKara/Rubylight/pull/80).\n",
            encoding="utf-8",
        )
        result = release_prep.run_release_prep(
            root=self.root, version=self.next_ver, manifest_path=self.manifest, audit_only=True,
            skip_gates=True, pr_fetcher=lambda *_: (True, [pr], None),
        )
        self.assertTrue(result["steps"]["audit"]["ok"], result["errors"])

    def test_three_tier_draft_never_hides_contributor_credit_in_details(self):
        bullets = [
            "New protocol opcode 0x5599 for low-latency sync. Thanks to **Jane Doe** (@janedoe, #404).",
            "Refactored internal ring buffer pacing for lower jitter.",
            "Fixes crash on display reconnect.",
        ]
        draft = release_prep.build_three_tier_draft(bullets, "7.9.0", product="Rubylight", heading_level=4)
        above, below = release_prep.split_above_and_below_fold(draft)
        self.assertIn("Thanks to **Jane Doe** (@janedoe, #404).", above)
        self.assertNotIn("@janedoe", below)
        self.assertIn("ring buffer pacing", below)
        self.assertIn("#### Fixes", above)

    def test_play_changelog_over_500_chars_fails_safely_and_accepts_override(self):
        long_bullets = "## en\n" + "- A very long release note describing a streaming improvement.\n" * 15
        self._add_commit("client/notes.d/a-long.md", long_bullets, "Add long client notes")
        res = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            no_gh=True,
            gate_runner=_ok_gates,
        )
        self.assertFalse(res["ok"])
        self.assertEqual(res["steps"]["notes"]["nightjar_status"], "play_changelog_over_limit")
        # Fragments are preserved when over 500 chars!
        self.assertTrue((self.root / "client/notes.d/a-long.md").is_file())
        draft_play = self.manifest.parent / "play-changelog-en-draft.txt"
        self.assertTrue(draft_play.is_file())
        self.assertLessEqual(len(draft_play.read_text(encoding="utf-8").rstrip("\n")), 500)

        # Re-running with explicit --changelog-en succeeds idempotently!
        short_file = self.scratch / "short-play.txt"
        short_file.write_text("• Streaming improvements and bug fixes.\n", encoding="utf-8")
        res2 = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            changelog_en=short_file,
            no_gh=True,
            gate_runner=_ok_gates,
        )
        self.assertTrue(res2["ok"], res2["errors"])
        self.assertEqual(res2["steps"]["notes"]["nightjar_status"], "assembled")
        self.assertFalse((self.root / "client/notes.d/a-long.md").exists())

    def test_review_packet_risk_flags_and_cli_json(self):
        self._add_commit(
            "client/protocol/core/src/new_msg.rs",
            "//! msg\n",
            "Add protocol message (#320)",
        )
        self._add_commit(
            "rust/drivers/rubylight-vdisplay/src/lib.rs",
            "//! drv\n",
            "Update driver",
        )
        proc = subprocess.run(
            [
                sys.executable,
                str(ROOT / "tools/release_prep.py"),
                self.next_ver,
                "--root",
                str(self.root),
                "--manifest",
                str(self.manifest),
                "--audit-only",
                "--skip-gates",
                "--no-gh",
                "--json",
            ],
            capture_output=True,
            text=True,
            encoding="utf-8",
        )
        self.assertEqual(proc.returncode, 0, proc.stderr + proc.stdout)
        data = json.loads(proc.stdout)
        self.assertTrue(data["ok"])
        self.assertTrue(data["audit_only"])
        self.assertTrue(data["steps"]["gates"]["skipped"])
        risk_codes = {r["code"] for r in data["review_summary"]["risk_flags"]}
        self.assertIn("protocol_changed", risk_codes)
        self.assertIn("drivers_changed", risk_codes)

    def test_merge_pull_request_commit_subject_is_parsed_without_crashing(self):
        self._add_commit(
            "rust/core/media-policy/src/merged_pr.rs",
            "//! merged pr\n",
            "Merge pull request #456 from bobdev/fix-audio",
        )
        self._add_commit(
            "rust/release/notes.d/a-bob.md",
            "- Fixes audio clipping. Thanks to **Bob Dev** (@bobdev, #456).\n",
            "Add release note for #456",
        )
        res = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            audit_only=True,
            dry_run=True,
            no_gh=True,
            skip_gates=True,
        )
        self.assertTrue(res["ok"], res["errors"])
        self.assertEqual(res["steps"]["audit"]["contributor_credits"]["external_pr_count"], 1)
        self.assertEqual(res["steps"]["audit"]["contributor_credits"]["credited_above_fold"], [456])
        self.assertFalse(self.manifest.exists())

    def test_client_release_notes_are_audited_for_credits_and_port_leaks(self):
        self._add_commit(
            "client/protocol/policy/src/fix.rs",
            "//! fix\n",
            "fix(nightjar): tweak (#789)",
            author_name="Alice Example",
            author_email="alice@example.com",
        )
        # Full cross-repo URL credit after a `## 5.1 surround` heading must be seen and pass.
        self._add_commit(
            "client/RELEASE_NOTES.md",
            (
                f"# Nightjar release notes\n\n## New in {self.next_ver}\n\n"
                "Summary.\n\n### Thank you!\n\nAlice fixed a tweak.\n\n## 5.1 surround\n\n"
                "- Fixed tweak. Thanks to **Alice Example** "
                "(@alice, https://github.com/RamazanKara/Rubylight/pull/789).\n"
            ),
            "Add Nightjar release notes",
        )
        res = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            audit_only=True,
            dry_run=True,
            no_gh=True,
            skip_gates=True,
        )
        self.assertTrue(res["ok"], res["errors"])
        self.assertEqual(res["steps"]["audit"]["contributor_credits"]["credited_above_fold"], [789])
        risk_codes = {r["code"] for r in res["review_summary"]["risk_flags"]}
        self.assertNotIn("missing_nightjar_notes", risk_codes)

        # The audit stops without a thank-you, and when the notes say what we tested with.
        finished = self.root / "client/RELEASE_NOTES.md"
        text = finished.read_text(encoding="utf-8")
        for changed, problem in (
            (text.replace("### Thank you!\n\nAlice fixed a tweak.\n\n", ""), "no `Thank you!` section"),
            (text.replace("Fixed tweak.", "Fixed tweak, measured on a Radeon."), "what we tested with"),
        ):
            finished.write_text(changed, encoding="utf-8")
            stopped = release_prep.run_release_prep(
                root=self.root,
                version=self.next_ver,
                manifest_path=self.manifest,
                audit_only=True,
                dry_run=True,
                no_gh=True,
                skip_gates=True,
            )
            self.assertFalse(stopped["ok"])
            self.assertTrue(any(problem in e for e in stopped["errors"]), stopped["errors"])
        finished.write_text(text, encoding="utf-8")

        # Retained draft / Play text must NOT mask a missing credit in finalized client/RELEASE_NOTES.md.
        self._add_commit(
            "client/notes.d/a-alice.md",
            "## en\n- Fixed tweak. Thanks to **Alice Example** (@alice, #789).\n",
            "Add fragment",
        )
        (self.root / "client/RELEASE_NOTES.md").write_text(
            f"# Nightjar release notes\n\n## New in {self.next_ver}\n\n"
            "- Fixed tweak without contributor credit.\n",
            encoding="utf-8",
        )
        res_uncredited = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            audit_only=True,
            dry_run=True,
            no_gh=True,
            skip_gates=True,
        )
        self.assertFalse(res_uncredited["ok"])
        self.assertEqual(len(res_uncredited["steps"]["audit"]["contributor_credits"]["missing"]), 1)

        # Explicit wrong-repo credit (`nightjar#789` or nightjar URL) must NOT satisfy a Rubylight PR.
        for wrong_ref in ("nightjar#789", "https://github.com/RamazanKara/nightjar/pull/789"):
            (self.root / "client/RELEASE_NOTES.md").write_text(
                f"# Nightjar release notes\n\n## New in {self.next_ver}\n\n"
                f"- Fixed tweak. Thanks to **Alice Example** (@alice, {wrong_ref}).\n",
                encoding="utf-8",
            )
            res_wrong_repo = release_prep.run_release_prep(
                root=self.root,
                version=self.next_ver,
                manifest_path=self.manifest,
                audit_only=True,
                dry_run=True,
                no_gh=True,
                skip_gates=True,
            )
            self.assertFalse(res_wrong_repo["ok"], wrong_ref)
            self.assertEqual(len(res_wrong_repo["steps"]["audit"]["contributor_credits"]["missing"]), 1, wrong_ref)

        # Port credit leaked into client/RELEASE_NOTES.md must fail audit.
        (self.root / "client/RELEASE_NOTES.md").write_text(
            f"# Nightjar release notes\n\n## New in {self.next_ver}\n\n"
            "- Ported from LizardByte Sunshine. Thanks to **Alice Example** "
            "(@alice, [Rubylight#789](https://github.com/RamazanKara/Rubylight/pull/789)).\n",
            encoding="utf-8",
        )
        res_leak = release_prep.run_release_prep(
            root=self.root,
            version=self.next_ver,
            manifest_path=self.manifest,
            audit_only=True,
            dry_run=True,
            no_gh=True,
            skip_gates=True,
        )
        self.assertFalse(res_leak["ok"])
        self.assertTrue(any("client/RELEASE_NOTES.md" in e for e in res_leak["errors"]))


if __name__ == "__main__":
    unittest.main()
