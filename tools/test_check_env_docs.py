"""Unit tests for tools/check_env_docs.py."""

from pathlib import Path
import tempfile
import unittest
from unittest import mock

from tools import check_env_docs


class CheckEnvDocsTests(unittest.TestCase):
    def test_strip_cfg_test_removes_test_module(self):
        src = (
            'fn prod() { let _ = std::env::var("NIGHTJAR_PROD_VAR"); }\n'
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    #[test]\n"
            '    fn t() { let _ = std::env::var("NIGHTJAR_TEST_ONLY"); }\n'
            "}\n"
        )
        stripped = check_env_docs.strip_cfg_test(src)
        self.assertIn("NIGHTJAR_PROD_VAR", stripped)
        self.assertNotIn("NIGHTJAR_TEST_ONLY", stripped)

    def test_detects_undocumented_env_var(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rs = root / "rust/host/src/lib.rs"
            rs.parent.mkdir(parents=True)
            rs.write_text(
                'pub fn run() { let _ = std::env::var("RUBYLIGHT_MYSTERY_KNOB"); }\n',
                encoding="utf-8",
            )
            doc = root / "docs/environment.md"
            doc.parent.mkdir(parents=True)
            doc.write_text("# Environment\n", encoding="utf-8")
            with mock.patch.dict(check_env_docs.INTERNAL_ENV_VARS, {}, clear=True):
                errors = check_env_docs.check_repo(root)
            self.assertEqual(len(errors), 1)
            self.assertIn("RUBYLIGHT_MYSTERY_KNOB", errors[0])

    def test_documented_var_and_const_env_pass(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rs = root / "client/protocol/foo/src/lib.rs"
            rs.parent.mkdir(parents=True)
            rs.write_text(
                'pub const MODE_ENV: &str = "NIGHTJAR_MODE_SWITCH";\n'
                'pub fn on() -> bool { std::env::var_os("NIGHTJAR_EXTRA").is_some() }\n',
                encoding="utf-8",
            )
            doc = root / "docs/environment.md"
            doc.parent.mkdir(parents=True)
            doc.write_text(
                "NIGHTJAR_MODE_SWITCH\nNIGHTJAR_EXTRA\n",
                encoding="utf-8",
            )
            with mock.patch.dict(check_env_docs.INTERNAL_ENV_VARS, {}, clear=True):
                self.assertEqual(check_env_docs.check_repo(root), [])

    def test_internal_allowlist_accepts_reason_and_flags_stale_entry(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rs = root / "rust/host/src/lib.rs"
            rs.parent.mkdir(parents=True)
            rs.write_text(
                'pub fn f() { let _ = std::env::var("RUBYLIGHT_INTERNAL_ONE"); }\n',
                encoding="utf-8",
            )
            doc = root / "docs/environment.md"
            doc.parent.mkdir(parents=True)
            doc.write_text("# Environment\n", encoding="utf-8")
            with mock.patch.dict(
                check_env_docs.INTERNAL_ENV_VARS,
                {"RUBYLIGHT_INTERNAL_ONE": "internal test hook"},
                clear=True,
            ):
                self.assertEqual(check_env_docs.check_repo(root), [])
            # Now document it and ensure stale allowlist entry is flagged.
            doc.write_text("RUBYLIGHT_INTERNAL_ONE\n", encoding="utf-8")
            with mock.patch.dict(
                check_env_docs.INTERNAL_ENV_VARS,
                {"RUBYLIGHT_INTERNAL_ONE": "internal test hook"},
                clear=True,
            ):
                errors = check_env_docs.check_repo(root)
            self.assertTrue(any("now documented" in e for e in errors), errors)

    def test_repository_passes(self):
        self.assertEqual(check_env_docs.check_repo(check_env_docs.ROOT), [])


if __name__ == "__main__":
    unittest.main()
