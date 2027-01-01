"""Checks of the release steps that need neither a Mac nor the signing certificate."""
import io
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import package
import release


class MacRelease(unittest.TestCase):
    def problems(self, **changed):
        wanted = package.info("8.4.0")
        values = dict(info=wanted, wanted=wanted, certificate=release.CERTIFICATE, team=None, private=[])
        return release.problems(**values | changed)

    def test_only_the_release_certificate_is_published(self):
        self.assertEqual(self.problems(), [])
        for other in ("none", "00" * 32):
            self.assertIn(other, self.problems(certificate=other)[0])
        self.assertEqual(self.problems(certificate="00" * 32, team="ABCDE12345"), [])

    def test_wrong_version_and_test_identifier_are_refused(self):
        self.assertEqual(len(self.problems(info=package.info("8.3.0"))), 1)
        self.assertEqual(len(self.problems(info=package.info("8.4.0", package.bundle_id("-")))), 1)

    def test_the_builders_home_folder_is_refused(self):
        self.assertIn("rubylight-host", self.problems(private=["rubylight-host"])[0])

    def test_only_a_matching_install_can_be_reused(self):
        with TemporaryDirectory() as work, patch.object(release, "run") as run:
            web = Path(work)
            (web / "node_modules").mkdir()
            lock = web / "package-lock.json"
            lock.write_text("first lock")
            release.console(web)
            release.console(web, checked=True)
            run.assert_called_once_with("npm", "ci", cwd=web)
            lock.write_text("changed")
            release.console(web, checked=True)
            release.console(web)
            self.assertEqual(run.call_count, 3)

    def test_only_validation_uses_cached_opus_and_more_codegen_units(self):
        with (TemporaryDirectory() as work, patch.object(release, "run") as run,
              patch.object(release, "console"), patch.object(release, "public_paths", return_value=[]),
              patch.object(release, "cargo") as cargo):
            prefix = Path(work)
            (prefix / "lib").mkdir()
            (prefix / "lib/libopus.0.dylib").write_bytes(b"library")
            for validation, complete in [(True, False), (True, True), (False, True)]:
                if complete:
                    (prefix / "COPYING").write_text("license")
                run.reset_mock()
                release.build(prefix, prefix, validation=validation)
                self.assertEqual(any(c.args[0] == "bash" for c in run.call_args_list), not validation or not complete)
                self.assertEqual('profile.release.package."butterpollo".codegen-units=16' in cargo.call_args.args,
                                 validation)
                self.assertIn("--release", cargo.call_args.args)
                self.assertIn("--locked", cargo.call_args.args)

    def test_secrets_need_both_lines(self):
        self.assertEqual(release.read_secrets(io.StringIO("word\nY2VydA==\n")),
                         {"MACOS_CERTIFICATE_PASSWORD": "word", "MACOS_CERTIFICATE_P12": "Y2VydA=="})
        for incomplete in ("", "word\n", "\nY2VydA==\n"):
            with self.assertRaises(ValueError):
                release.read_secrets(io.StringIO(incomplete))


if __name__ == "__main__":
    unittest.main()
