"""Network-free checks of the Nightjar main-to-tag handoff."""
import hashlib, io, json, os, pathlib, tempfile, unittest, zipfile
from unittest.mock import patch

from nightjar_beta import beta_packages as packages

SHA = 'a' * 40


def archive(**files):
    data = io.BytesIO()
    with zipfile.ZipFile(data, 'w') as out:
        for name, value in files.items():
            out.writestr(name, value)
    return data.getvalue()


class Prepared(unittest.TestCase):
    def setUp(self):
        self.run = dict(id=19, head_sha=SHA, event='push', head_branch='main', repository=dict(id=7),
                        head_repository=dict(id=7), status='completed', conclusion='success', run_attempt=1,
                        path='.github/workflows/release.yml')
        self.jobs = [dict(name=name, conclusion='success') for name in [
            'preflight', 'desktop-linux (x86_64)', 'desktop-linux (aarch64)', 'desktop-windows (x86_64)',
            'desktop-windows (arm64)', 'android', 'webos (root)', 'webos (standard)', 'tv-packages']]
        self.data = archive(**{'nightjar.apk': 'app'})
        self.files = [dict(name=name, id=i, expired=False, digest='sha256:' + hashlib.sha256(self.data).hexdigest())
                      for i, name in enumerate(sorted(packages.ARTIFACTS))]
        self.enterContext(patch.object(packages, 'api', lambda path: dict(workflow_runs=[self.run], jobs=self.jobs,
                                                                          artifacts=self.files)))

    def test_only_completed_owned_push_with_all_jobs_and_packages(self):
        self.assertEqual(packages.candidate(SHA)['run'], 19)
        for bad in [dict(head_repository=dict(id=17)), dict(event='pull_request'), dict(head_branch='other'),
                    dict(head_sha='f' * 40), dict(status='queued'), dict(path='.github/workflows/other.yml')]:
            with patch.dict(self.run, bad):
                self.assertIsNone(packages.candidate(SHA))
        for item, bad in [(self.run, dict(conclusion='cancelled')), (self.jobs[1], dict(conclusion='skipped')),
                          (self.files[0], dict(expired=True)), (self.files[0], dict(digest=None))]:
            with patch.dict(item, bad), self.assertRaises(ValueError):
                packages.candidate(SHA)
        self.files.append(self.files[0])
        with self.assertRaises(ValueError):
            packages.candidate(SHA)
        self.files.pop()
        self.files.pop()
        with self.assertRaises(ValueError):
            packages.candidate(SHA)

    def test_pin_only_the_matching_preparation_and_a_notes_only_child(self):
        version = '9.0.0-beta.3'
        receipt = packages.candidate(SHA)
        git = {('log', '-1', '--format=%s'): packages.subject(version, receipt),
               ('rev-parse', 'HEAD^'): SHA, ('log', '-1', '--format=%P'): SHA,
               ('diff', '--name-only', SHA, 'HEAD'): 'RELEASE_NOTES.md'}
        with (tempfile.TemporaryDirectory() as work,
              patch.dict(os.environ, GITHUB_OUTPUT=str(pathlib.Path(work) / 'out')),
              patch.object(packages.subprocess, 'check_output', lambda cmd, text: git[tuple(cmd[1:])])):
            out = pathlib.Path(work) / 'out'
            for args, bad in [(('log', '-1', '--format=%P'), SHA + ' ' + 'b' * 40),
                              (('diff', '--name-only', SHA, 'HEAD'), 'RELEASE_NOTES.md\napp/build.gradle')]:
                with patch.dict(git, {args: bad}), self.assertRaisesRegex(ValueError, 'only its release notes'):
                    packages.pin(version)
            for changed in [dict(run_attempt=2), dict(status='queued')]:
                with patch.dict(self.run, changed), self.assertRaisesRegex(ValueError, 'no longer matches'):
                    packages.pin(version)
            self.assertFalse(out.exists())
            packages.pin(version)
            self.assertEqual(json.loads(out.read_text().removeprefix('prepared=')), receipt)

    def test_recheck_pinned_run_and_hash_before_unpacking(self):
        def download(*args, stdout, **kwargs):
            stdout.write(self.data)
        with (tempfile.TemporaryDirectory() as folder, patch.object(packages.subprocess, 'run', download),
              patch.dict(os.environ, PREPARED=json.dumps(packages.candidate(SHA)))):
            with patch.dict(self.run, run_attempt=2), self.assertRaisesRegex(ValueError, 'changed'):
                packages.fetch('android-candidate', folder)
            with patch.object(self, 'data', b'bad'), self.assertRaisesRegex(ValueError, 'digest'):
                packages.fetch('android-candidate', folder)
            self.assertEqual(list(pathlib.Path(folder).iterdir()), [])
            packages.fetch('android-candidate', folder)
            self.assertEqual((pathlib.Path(folder) / 'nightjar.apk').read_bytes(), b'app')

    def test_only_android_signatures_may_change(self):
        def payload(dex, signature):
            return packages.payload(io.BytesIO(archive(**{'classes.dex': dex, 'META-INF/KEY.RSA': signature})))
        self.assertEqual(payload('app', 'test'), payload('app', 'signed'))
        self.assertNotEqual(payload('app', 'test'), payload('different', 'signed'))
