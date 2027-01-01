"""Offline repository migration inventory and grouping checks."""

import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import repo_references as refs

OWNER = "RamazanKara"
HOST = OWNER + "/Rubylight"
CLIENT = OWNER + "/nightjar"


class References(unittest.TestCase):
    def test_exact_slugs_pages_and_shared_owner_templates(self):
        for text, projects in [
            ("git@github.com:" + CLIENT + ".git", ["nightjar"]),
            (r"/github\.com\/" + OWNER + r"\/Rubylight\/issues/", ["rubylight"]),
            ("https://raw.githubusercontent.com/" + HOST.lower() + "/main/a", ["rubylight"]),
            ("https://api.github.com/repos/" + CLIENT + "/releases/latest", ["nightjar"]),
            (OWNER.lower() + ".github.io/Nightjar/flatpak/repo", ["nightjar"]),
            (f"Compare {HOST} with {CLIENT} and {HOST}.", ["nightjar", "rubylight"]),
            ("owner: " + OWNER, ["owner"]),
            ("repos/" + OWNER + "/{repo}/actions", ["owner"]),
            (f'url.starts_with("https://github.com/{OWNER}/")', ["owner"]),
            ("github.com/" + OWNER + "/(?P<repo>Rubylight|nightjar)", ["owner"]),
        ]:
            with self.subTest(text=text):
                self.assertEqual(refs.targets(".github/workflows/release.yml", text), projects)

    def test_unrelated_names_and_fixed_application_ids(self):
        for text in [HOST + "-fork", CLIENT + "_copy", HOST + ".tools", "other-" + HOST, "abc" + CLIENT,
                     OWNER + "/homebrew-tap", OWNER + ".github.io/another", OWNER + ".Nightjar",
                     "io.github." + OWNER.lower() + ".nightjar", "https://github.com/" + OWNER, "owner: " + OWNER,
                     f'"https://github.com/{OWNER}/"']:
            with self.subTest(text=text):
                self.assertEqual(refs.targets("README.md", text), [])

    def test_groups_distinguish_automation_delivery_and_attribution(self):
        for path, group in [
            ("client/.github/actions/build/action.yml", "workflows"),
            (".github/workflows/nightjar.yml", "workflows"),
            ("client/protocol/engine/src/update.rs", "delivery"),
            ("rust/host/stream/src/updater/release.rs", "delivery"),
            ("packaging/linux/install.sh", "delivery"),
            ("rust/release/body.md", "delivery"),
            ("tools/ci.py", "code"),
            ("docs/README.md", "docs"),
            ("rust/release/test_release.py", "tests"),
            ("client/protocol/engine/src/update/tests.rs", "tests"),
            ("client/RELEASE_NOTES.md", "history"),
            ("rust/RELEASE_NOTES_OLD.md", "history"),
            ("NOTICE", "credits"),
            ("rust/THIRD_PARTY.md", "credits"),
        ]:
            with self.subTest(path=path):
                self.assertEqual(refs.group(path, HOST), group)
        self.assertEqual(refs.group("src/lib.rs", "// Adapted for " + HOST), "credits")

    def test_tracked_working_tree_only_with_group_filter_and_no_source_text(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            subprocess.run(["git", "config", "grep.column", "true"], cwd=root, check=True)
            file = root / "file with spaces.md"
            file.write_text("before\n", encoding="utf-8")
            (root / "image.bin").write_bytes(b"\x00" + HOST.encode())
            (root / "NOTICE").write_text(HOST, encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            (root / "untracked.md").write_text(HOST, encoding="utf-8")
            file.write_text(f"before\nprivate {HOST} {CLIENT} {HOST}\n", encoding="utf-8")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(refs.main(["--json"], root), 0)
            report = json.loads(out.getvalue())
            self.assertEqual(report["counts"], {"credits": 1, "docs": 1})
            self.assertIn({"path": file.name, "line": 2, "group": "docs", "targets": ["nightjar", "rubylight"]},
                          report["locations"])
            self.assertNotIn("private", out.getvalue())
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(refs.main(["--group", "docs"], root), 0)
            self.assertIn(file.name + ":2", out.getvalue())
            self.assertNotIn("NOTICE", out.getvalue())
            self.assertNotIn("private", out.getvalue())
            file.write_text("clear", encoding="utf-8")
            (root / "NOTICE").unlink()
            self.assertEqual(refs.scan(root), [])


if __name__ == "__main__":
    unittest.main()
