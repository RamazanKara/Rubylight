import importlib.util, json, os, pathlib, subprocess, unittest
from unittest import mock

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('trim_caches', ROOT / '.github/scripts/trim_caches.py')
trim = importlib.util.module_from_spec(spec)
spec.loader.exec_module(trim)

MB = 1024 * 1024
RUST = 'v0-rust-570c4dcd10d2a9aaf2fc92cf4336d07b6d51baac2dd17abb9097d090a390ff5c'


def cache(number, key, created, ref=trim.MAIN, size=400):
    return dict(id=number, key=key, created_at=f'2026-12-{created:02}T08:00:00Z', ref=ref, size_in_bytes=size * MB)


class TrimCaches(unittest.TestCase):
    def gone(self, *caches, refs=(trim.MAIN,)):
        return sorted(c['id'] for c, _ in trim.superfluous(list(caches), set(refs)))

    def test_a_key_keeps_everything_but_its_hashes(self):
        same = [(f'{RUST}-desktop-Linux-x64-da8640fb-92521f22', f'{RUST}-desktop-Linux-x64-da8640fb-a0500a67'),
                (f'gradle-buildcache-v2-{"9a" * 32}-{"0f" * 20}', f'gradle-buildcache-v2-{"9a" * 32}-{"1f" * 20}'),
                ('v0-rust-profile-c859caff9e9889ec-lint-Windows_NT-x64-282cfe39-8ff171c0',
                 'v0-rust-profile-d859caff9e9889ec-lint-Windows_NT-x64-282cfe39-10c23f72')]
        for a, b in same:
            self.assertEqual(trim.kind(a), trim.kind(b))
        other = [(f'{RUST}-desktop-Linux-x64-da8640fb-92521f22', f'{RUST}-desktop-Darwin-arm64-3f426817-92521f22'),
                 (f'{RUST}-windows-checks-Windows_NT-x64-900501c5-92521f22', f'{RUST}-windows-package-Windows_NT-x64-900501c5-92521f22'),
                 (f'macos-media-arm64-regular-{"6c" * 32}', f'macos-media-arm64-metal-{"6c" * 32}'),
                 (f'macos-media-arm64-regular-{"6c" * 32}', f'macos-media-x86_64-regular-{"6c" * 32}'),
                 (f'v0-rust-profile-c859caff9e9889ec-{"ff" * 32}-windows-Windows_NT-x64-b02ca6ff-08835d2c',
                  'v0-rust-profile-c859caff9e9889ec-test-Windows_NT-x64-12dca7fe-8ff171c0')]
        for a, b in other:
            self.assertNotEqual(trim.kind(a), trim.kind(b))

    def test_budget_evicts_only_cold_large_cargo_after_deduplication(self):
        cold = cache(1, 'v0-rust-linux', 2, size=600)
        warm = cache(2, 'v0-rust-test', 1, size=600)
        warm['last_accessed_at'] = '2026-12-10'
        sdk = cache(3, 'pinned-sdk', 1, size=100)
        small = cache(4, 'v0-rust-small', 1, size=20)
        stale = cache(5, 'v0-rust-linux', 1, size=600)
        with mock.patch.object(trim, 'BUDGET', 800 * MB):
            self.assertEqual(self.gone(warm, cold, sdk, small, stale), [1, 5])
            self.assertEqual(self.gone(cold, sdk, small, stale), [5])
            tag = cache(6, 'v0-rust-tag', 1, ref='refs/tags/v1', size=350)
            self.assertEqual(self.gone(cold, tag), [1])

    def test_only_what_main_replaced_goes(self):
        old, new = (cache(n, f'{RUST}-desktop-Linux-x64-da8640fb-{lock}', n) for n, lock in ((1, '92521f22'), (2, 'a0500a67')))
        self.assertEqual(self.gone(old, new), [1])
        self.assertEqual(self.gone(new), [])
        # Small ones stay: an older branch may ask for exactly that key, and they take 10 minutes to rebuild.
        shaders = [cache(n, f'rust-shaders-v2-{n:016x}', n, size=1) for n in (1, 2)]
        self.assertEqual(self.gone(*shaders), [])

    def test_a_branch_keeps_its_cache_until_main_has_a_newer_one(self):
        branch = 'refs/heads/wip/x'
        mine = cache(5, f'{RUST}-windows-checks-Windows_NT-x64-900501c5-92521f22', 5, ref=branch)
        older, newer = (cache(n, f'{RUST}-windows-checks-Windows_NT-x64-900501c5-a0500a67', n) for n in (4, 6))
        refs = (trim.MAIN, branch)
        self.assertEqual(self.gone(mine, refs=refs), [])
        self.assertEqual(self.gone(mine, older, refs=refs), [])
        self.assertEqual(self.gone(mine, newer, refs=refs), [5])
        # A newer cache of a branch never replaces main's, which every other branch restores.
        self.assertEqual(self.gone(mine), [5])
        small = cache(7, 'setup-python-Linux-x64', 7, ref='refs/pull/3/merge', size=1)
        self.assertEqual(self.gone(small, refs=(trim.MAIN, 'refs/pull/3/merge')), [])
        self.assertEqual(self.gone(small), [7])

    def run_main(self, argv, refs, delete=None):
        caches = [cache(1, f'{RUST}-a-Linux-x64-da8640fb-92521f22', 1), cache(2, f'{RUST}-a-Linux-x64-da8640fb-a0500a67', 2),
                  cache(3, f'{RUST}-a-Linux-x64-da8640fb-a0500a67', 3, ref='refs/tags/v1')]
        deleted = []

        def fake(command, **_):
            path = command[2]
            if 'DELETE' in command:
                deleted.append(path)
                if delete:
                    raise delete
                out = []
            elif 'matching-refs' in path:
                out = refs
            else:
                out = [] if 'pulls?' in path else caches
            return mock.Mock(stdout='\n'.join(json.dumps(value) for value in out))

        with mock.patch.object(trim.subprocess, 'run', fake), mock.patch.dict(os.environ, GITHUB_REPOSITORY='o/r'), \
                mock.patch('builtins.print'):
            trim.main(argv)
        return deleted

    def test_it_deletes_by_id_and_only_with_a_list_of_branches(self):
        self.assertEqual(self.run_main([], [trim.MAIN]), ['repos/o/r/actions/caches/1'])
        self.assertEqual(self.run_main(['--dry-run'], [trim.MAIN]), [])
        with self.assertRaises(SystemExit):
            self.run_main([], [])
        gone = subprocess.CalledProcessError(1, 'gh', stderr='HTTP 404: Not Found')
        self.assertEqual(len(self.run_main([], [trim.MAIN], delete=gone)), 1)

    def test_no_other_workflow_may_delete_caches_and_this_one_builds_nothing(self):
        job = yaml.safe_load((ROOT / '.github/workflows/trim-caches.yml').read_text(encoding='utf-8'))
        self.assertEqual(job['permissions'], {})
        watched = set(job[True]['workflow_run']['workflows'])
        self.assertEqual(job[True]['workflow_run']['branches'], ['main'])
        job = job['jobs']['trim']
        self.assertEqual(job['steps'][0]['with']['ref'], 'main')
        self.assertEqual([s['run'] for s in job['steps'] if 'run' in s],
                         ['python3 .github/scripts/trim_caches.py $([ "$DRY_RUN" != true ] || echo --dry-run)'])
        for path in (ROOT / '.github/workflows').glob('*.yml'):
            text = path.read_text(encoding='utf-8')
            workflow = yaml.safe_load(text)
            if path.name != 'trim-caches.yml':
                self.assertNotIn('gh cache delete', text, path.name)
            # Whoever saves a large cache is watched.
            if 'Swatinem/rust-cache@' in text:
                self.assertIn(workflow['name'], watched, path.name)


if __name__ == '__main__':
    unittest.main()
