import contextlib, hashlib, http.server, io, json, os, pathlib, re, shlex, shutil, subprocess, sys, tempfile, threading, tomllib, unittest, zipfile
from unittest import mock

import yaml

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import ci  # noqa: E402
import release_nightjar  # noqa: E402

from ci_tests.common import CACHE_KEYS, _expression, _git, cache_key  # noqa: E402
from ci_tests.workflows import PullRequestRunners  # noqa: E402


class Filters(unittest.TestCase):
    def test_glob_syntax_matches_githubs(self):
        self.assertTrue(ci.glob_regex('rust/**').match('rust/core/session/src/lib.rs'))
        self.assertTrue(ci.glob_regex('Cargo.*').match('Cargo.lock'))
        self.assertFalse(ci.glob_regex('Cargo.*').match('rust/Cargo.lock'))
        self.assertTrue(ci.glob_regex('!rust/**/*.md'.lstrip('!')).match('rust/core/README.md'))
        self.assertTrue(ci.glob_regex('wip/**').match('wip/faster-checks'))
        self.assertFalse(ci.glob_regex('wip/**').match('main'))

    def test_workflow_inventory_matches_the_push_triggers_and_names(self):
        workflows, tags_only = {}, {}
        for path in (ci.ROOT / '.github/workflows').glob('*.yml'):
            data = yaml.safe_load(path.read_text(encoding='utf-8'))
            if 'push' in data[True]:
                (workflows if 'branches' in data[True]['push'] else tags_only)[path.name] = data['name']
        self.assertEqual(workflows, {v: ci.WORKFLOW_NAMES[k] for k, v in ci.WORKFLOWS.items()})
        # The optional Gamescope workflow is called by the release workflow instead.
        self.assertEqual(tags_only, {})
        self.assertEqual(ci.CHECKS.keys(), ci.WORKFLOWS.keys())
        self.assertNotIn('mirror', ci.DISPATCH)
        self.assertEqual(ci.DISPATCH_ALL, ['host', 'android', 'macos', 'ios', 'webos', 'windows', 'tools'])
        mirror = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-mirror.yml').read_text(encoding='utf-8'))
        steps = mirror['jobs']['mirror']['steps']
        app = next(i for i, step in enumerate(steps) if 'actions/create-github-app-token@' in step.get('uses', ''))
        self.assertEqual(steps[app + 1]['id'], 'push')

    def test_the_release_attaches_gamescope_packages_after_publishing(self):
        gs = yaml.safe_load((ci.ROOT / '.github/workflows/linux-gamescope.yml').read_text(encoding='utf-8'))
        on = gs.get('on', gs.get(True))
        self.assertIn('workflow_call', on)
        self.assertIn('workflow_dispatch', on)
        self.assertNotIn('push', on)
        self.assertEqual(gs['permissions'], {'contents': 'read'})
        rw = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))
        jobs = rw['jobs']
        gamescope = jobs['gamescope']
        self.assertEqual(gamescope['needs'], ['tag'])
        self.assertEqual(gamescope['uses'], './.github/workflows/linux-gamescope.yml')
        self.assertIn("needs.tag.result == 'success'", gamescope['if'])
        self.assertIn("!contains(needs.tag.outputs.version, '-')", gamescope['if'])
        publish = jobs['publish']
        self.assertNotIn('gamescope', publish['needs'])
        self.assertNotIn('gamescope', publish['if'])
        step = next(s for s in publish['steps'] if s.get('name') == 'Publish the release')
        self.assertNotIn('rubylight-gamescope', step['run'])
        assets = jobs['gamescope-assets']
        self.assertEqual(assets['needs'], ['tag', 'gamescope', 'publish'])
        self.assertIn("needs.publish.result == 'success'", assets['if'])
        self.assertIn("!contains(needs.tag.outputs.version, '-')", assets['if'])
        self.assertNotIn("needs.gamescope.result == 'success'", assets['if'])
        self.assertEqual(assets['permissions'], {'contents': 'write', 'actions': 'read'})
        attach = next(s for s in assets['steps'] if s.get('name') == 'Attach the Gamescope packages')
        self.assertIn('for distro in ubuntu debian fedora opensuse arch; do', attach['run'])
        self.assertIn('rubylight-gamescope-$distro-x86_64', attach['run'])
        self.assertIn('sha256sum --strict --quiet -c', attach['run'])
        self.assertIn('SHA256SUMS-gamescope', attach['run'])
        self.assertIn('--clobber', attach['run'])
        self.assertIn('::error::Optional Linux Gamescope packages missing or damaged', attach['run'])
        self.assertLess(
            attach['run'].index('gh release upload'),
            attach['run'].index('::error::Optional Linux Gamescope packages missing or damaged'),
        )

    def test_failed_fetch_does_not_use_a_stale_comparison_base(self):
        with mock.patch.object(ci, 'run', side_effect=SystemExit('unavailable')) as run:
            self.assertIsNone(ci.branch_files('abc'))
        run.assert_called_once_with('git', 'fetch', '-q', 'origin', 'main')

    def test_wip_branches_run_what_main_runs_except_macs_and_the_mirror(self):
        for key in ci.WORKFLOWS:
            branches, _ = ci.path_filter(ci.WORKFLOWS[key])
            self.assertEqual(branches[0], 'main', key)
            # Macs are scarce: a working branch gets its Mac runs by hand, once per batch.
            self.assertEqual(ci.branch_matches(branches, 'wip/x'), key not in ('macos', 'ios', 'mirror', 'macos-host'), key)
            self.assertFalse(ci.branch_matches(branches, 'RamazanKara/nj-redesign'), key)
        self.assertEqual(ci.expected('wip/x', ['docs/building.md', 'rust/RELEASE_NOTES.md', 'client/docs/settings.md']), ['www'])
        self.assertEqual(ci.expected('main', ['client/docs/settings.md']), ['www', 'mirror'])
        self.assertEqual(ci.expected('main', ['client/LICENSE.txt']), ['mirror'])
        self.assertEqual(ci.expected('wip/x', ['client/LICENSE.txt']), [])
        self.assertEqual(ci.expected('wip/x', ['.github/workflows/nightjar-windows-arm64.yml']), ['tools', 'windows-arm64'])
        self.assertEqual(ci.expected('wip/x', ['rust/core/session/src/lib.rs']), ['host', 'tools'])
        common = ['windows', 'tools', 'windows-arm64']
        self.assertEqual(ci.expected('wip/x', ['client/protocol/core/src/lib.rs']), ['host', 'android', 'webos', *common])
        self.assertEqual(ci.expected('wip/x', ['client/protocol/desktop-ui/src/lib.rs']), ['android', 'webos', *common])
        self.assertEqual(ci.expected('wip/x', ['client/protocol/android/src/lib.rs']), ['android', *common])
        self.assertEqual(ci.expected('wip/x', ['client/protocol/build-android.sh']), ['android', *common])
        self.assertEqual(ci.expected('wip/x', ['client/.github/actions/webos-package/action.yml']), ['webos', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['client/.github/actions/windows-package/action.yml']), ['windows', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['client/app/src/main/java/A.java']), ['android', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['tools/dev.py']), ['tools'])
        self.assertEqual(ci.expected('wip/x', ['.github/actions/setup-windows-rust/cache_keys.py']), ['host', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['.github/scripts/trim_caches.py']), ['tools'])
        self.assertEqual(ci.expected('wip/x', ['AGENTS.md']), ['tools', 'www'])
        self.assertEqual(ci.expected('wip/x', ['client/AGENTS.md']), ['tools', 'www'])
        self.assertEqual(ci.expected('wip/x', ['.agents/skills/merge-pr/SKILL.md']), ['tools', 'www'])
        self.assertEqual(ci.expected('main', ['client/protocol/android/src/lib.rs']), ['android', 'macos', 'ios', *common, 'mirror'])
        self.assertEqual(ci.expected('feature/x', ['rust/core/session/src/lib.rs']), [])

    def test_main_keeps_its_triggers(self):
        # The lane adds wip/**; main, tags and the path filters stay as they were.
        branches, paths = ci.path_filter('rust-windows.yml')
        self.assertEqual(branches, ['main', 'wip/**'])
        self.assertIn('!rust/**/*.md', paths)
        self.assertIn('!client/docs/**', ci.path_filter('nightjar-android.yml')[1])

    def test_rust_windows_and_macos_cache_keys_stay_aligned(self):
        rw = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))
        for job_name in ('test-build', 'lint', 'windows'):
            job = rw['jobs'][job_name]
            self.assertIn('-fuse-ld=lld', job['env']['CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS'], job_name)
            steps = job['steps']
            key_idx, key_step = next((i, s) for i, s in enumerate(steps) if s.get('id') == 'rust-cache-key')
            rc_idx, rc_step = next((i, s) for i, s in enumerate(steps) if str(s.get('uses', '')).startswith('Swatinem/rust-cache@'))
            self.assertLess(key_idx, rc_idx, job_name)
            rc_with = rc_step['with']
            self.assertNotIn('restore-keys', rc_with, job_name)
            self.assertNotIn("hashFiles('Cargo.toml')", rc_with['key'], job_name)
            self.assertIn('steps.rust-cache-key.outputs.key', rc_with['key'], job_name)
            self.assertEqual(key_step['run'], f'python {CACHE_KEYS} rust', job_name)
            if job_name == 'lint':
                # Clippy checks against stand-ins; only code that runs needs the compiled shaders.
                self.assertEqual(job['env']['BUTTERPOLLO_SHADER_PLACEHOLDERS'], 1)
                self.assertFalse(any(s.get('id') == 'shader-cache' for s in steps))
                continue
            self.assertNotIn('BUTTERPOLLO_SHADER_PLACEHOLDERS', str(job), job_name)
            sh_key_idx, sh_key_step = next((i, s) for i, s in enumerate(steps) if s.get('id') == 'shader-cache-key')
            sh_idx, sh_restore = next((i, s) for i, s in enumerate(steps) if s.get('id') == 'shader-cache')
            self.assertLess(sh_key_idx, sh_idx, job_name)
            self.assertIn('shader-cache', sh_restore['with']['path'], job_name)
            self.assertEqual(sh_restore['with']['key'], 'rust-shaders-v2-${{ steps.shader-cache-key.outputs.key }}', job_name)
            if job_name == 'windows':
                self.assertIn("SIGNPATH_ENABLED != 'true'", key_step['if'])
                self.assertIn("SIGNPATH_ENABLED != 'true'", rc_step['if'])
                self.assertIn("SIGNPATH_ENABLED != 'true'", sh_key_step['if'])
                self.assertIn("SIGNPATH_ENABLED != 'true'", sh_restore['if'])
        with tempfile.TemporaryDirectory() as td:
            tmp = pathlib.Path(td)
            cargo_text = (ci.ROOT / 'Cargo.toml').read_text(encoding='utf-8')
            toolchain_text = (ci.ROOT / 'rust-toolchain.toml').read_text(encoding='utf-8')
            (tmp / 'Cargo.toml').write_text(cargo_text, encoding='utf-8')
            (tmp / 'rust-toolchain.toml').write_text(toolchain_text, encoding='utf-8')

            def run_key():
                return cache_key('rust', tmp, os.environ)

            base = run_key()
            # Version bumps (bump.py) must not invalidate the Swatinem/rust-cache restore prefix.
            bumped = re.sub(r'(?m)^version = "[^"]+"$', 'version = "99.0.0-rc.1"', cargo_text, count=1)
            self.assertNotEqual(bumped, cargo_text)
            (tmp / 'Cargo.toml').write_text(bumped, encoding='utf-8')
            self.assertEqual(run_key(), base)
            # Profile edits must rotate the cache prefix.
            profile_changed = cargo_text.replace('lto = "thin"', 'lto = "fat"', 1)
            self.assertNotEqual(profile_changed, cargo_text)
            (tmp / 'Cargo.toml').write_text(profile_changed, encoding='utf-8')
            self.assertNotEqual(run_key(), base)
            # Toolchain edits must also rotate the cache prefix.
            (tmp / 'Cargo.toml').write_text(cargo_text, encoding='utf-8')
            (tmp / 'rust-toolchain.toml').write_text(toolchain_text.replace('1.98.1', '1.99.0', 1), encoding='utf-8')
            self.assertNotEqual(run_key(), base)
        # A patch missing from the key would leave the cached SDL without it.
        deps = (ci.ROOT / 'client/protocol/desktop-media/ios-deps.sh').read_text(encoding='utf-8')
        common, variants = deps.split('if [[ "$cmake_sys" == iOS ]]; then', 1)
        ios, tvos = variants.split('\nfi', 1)[0].split('\nelse\n')
        shared, ios_only, tvos_only = (re.findall(r'sdl3-src/patches/([\w-]+\.patch)', part)
                                       for part in (common, ios, tvos))
        self.assertIn('metal-command-queue.patch', shared)
        self.assertIn('mfi-back-buttons.patch', shared)
        self.assertIn('tvos-pq-present.patch', tvos_only)
        self.assertIn('tvos-back-leaves.patch', tvos_only)
        self.assertTrue(ios_only)
        for wf_path in ('.github/workflows/nightjar-ios.yml', 'client/.github/workflows/ios.yml',
                        'client/.github/workflows/release-apple.yml'):
            text = (ci.ROOT / wf_path).read_text(encoding='utf-8')
            for line in text.splitlines():
                if 'key: ios-media-' in line or 'key: tvos-media-' in line:
                    own, other = (ios_only, tvos_only) if 'key: ios-' in line else (tvos_only, ios_only)
                    for name in ('ios-deps.sh', *shared, *own):
                        self.assertIn(name, line, f'{wf_path}: {line}')
                    for name in other:
                        self.assertNotIn(name, line, f'{wf_path}: {line}')

    @unittest.skipUnless(os.name == 'posix' and shutil.which('bash'), 'runs the script with stand-ins for its tools')
    def test_the_mac_media_libraries_answer_with_their_folder_alone_also_when_they_are_built(self):
        # nightjar-macos.yml takes the folder from the script's output. Only a run without the cache builds here.
        with tempfile.TemporaryDirectory() as td:
            tmp = pathlib.Path(td)
            tools = {name: 'echo "$0 $*"; echo progress >&2' for name in
                     ('cmake', 'meson', 'ninja', 'pkg-config', 'make', 'patch', 'curl', 'clang')}
            tools['shasum'] = 'cat >/dev/null; case "$*" in *--check*) ;; *) echo 0123456789abcdef ;; esac'
            tools['tar'] = """echo unpacking
while [ "$1" != -C ]; do shift; done
for name in LICENSE.txt LICENSE.md COPYING COPYING.LGPLv2.1; do : > "$2/$name"; done
printf '#!/bin/sh\necho configuring\n' > "$2/configure"
chmod +x "$2"/configure"""
            (tmp / 'bin').mkdir()
            for name, body in tools.items():
                (tmp / 'bin' / name).write_text(f'#!/bin/sh\n{body}\n', encoding='utf-8')
                (tmp / 'bin' / name).chmod(0o755)
            env = {**os.environ, 'PATH': f'{tmp / "bin"}{os.pathsep}{os.environ["PATH"]}', 'JOBS': '1'}
            env.pop('NIGHTJAR_PYROWAVE_METAL', None)
            script = ci.ROOT / 'client/protocol/desktop-media/macos-deps.sh'
            run = lambda: subprocess.run(['bash', str(script), str(tmp / 'cache'), 'arm64'], env=env,
                                         capture_output=True, text=True, check=True)
            built, kept = run(), run()
            self.assertIn('configuring', built.stderr)
            self.assertEqual(kept.stderr, '')
            for answer in (built, kept):
                self.assertTrue((pathlib.Path(answer.stdout.removesuffix('\n')) / '.complete').is_file(), answer.stdout)

    def test_a_nightjar_release_shares_its_apple_library_caches(self):
        # Only a pull request, a manual run of ios.yml or macos.yml, and an earlier dry run fill these in
        # the nightjar repository. One key per library set lets release-apple.yml use what any of them built.
        def media_keys(name):
            workflow = yaml.safe_load((ci.ROOT / f'client/.github/workflows/{name}.yml').read_text(encoding='utf-8'))
            steps = [step for job in workflow['jobs'].values() for step in job.get('steps', [])]
            return {step['with']['key'] for step in steps
                    if str(step.get('uses', '')).startswith('actions/cache') and '-deps.sh' in step['with']['key']}

        built = media_keys('ios') | {key.replace('${{ env.MEDIA_ARCH }}', 'x86_64') for key in media_keys('macos')}
        released = media_keys('release-apple')
        self.assertEqual({key.split('-media-')[0] for key in released}, {'ios', 'macos', 'tvos'})
        self.assertEqual(released - built, set())

    @unittest.skipUnless(os.name == 'posix' and shutil.which('gzip'), 'runs the Android workflow with bash')
    def test_android_shards_share_one_complete_timing_snapshot_or_the_checked_in_plan(self):
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-android.yml').read_text(encoding='utf-8'))['jobs']
        shards = jobs['unit-tests']['steps']
        collect = next(s for s in shards if s.get('name') == 'Collect class times')
        snapshot = next(s for s in jobs['gate']['steps'] if s.get('id') == 'weights')
        load = next(s for s in shards if 'TIMINGS' in s.get('env', {}))
        self.assertEqual(load['env']['TIMINGS'], "${{ needs.gate.outputs.timings }}")
        self.assertEqual(load['if'], "needs.gate.outputs.timings != ''")
        self.assertIn('${SHARD_TIMINGS:+-PtestShardTimings=', next(s['run'] for s in shards if '-PtestShard=' in s.get('run', '')))
        self.assertIn("needs.unit-tests.result == 'success'", jobs['timings']['if'])
        merge = next(s for s in jobs['timings']['steps'] if 'run' in s)
        save = next(s for s in jobs['timings']['steps'] if 'cache/save@' in s.get('uses', ''))
        self.assertEqual(save['if'], "github.ref == 'refs/heads/main'")
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            client = root / 'client'
            (client / 'scripts').mkdir(parents=True)
            shutil.copy(ci.ROOT / 'client/scripts/update_test_shard_timings.py', client / 'scripts')
            def run(step, cwd=client, **env):
                return subprocess.run(['bash', '-eo', 'pipefail', '-c', step['run']], cwd=cwd,
                                      env={**os.environ, **env}, check=True, capture_output=True)
            out = root / 'output'
            run(snapshot, root, GITHUB_OUTPUT=str(out))
            self.assertFalse(out.exists())
            source = client / 'app/src/test/java'
            report = client / 'app/build/test-results/testDebugUnitTest/TEST-case.xml'
            source.mkdir(parents=True)
            report.parent.mkdir(parents=True)
            for i in range(1, 5):
                (source / f'Case{i}Test.java').touch()
                report.write_text(f'<testsuite name="Case{i}Test" time="{i}" failures="0" errors="0"><system-out>log</system-out></testsuite>')
                run(collect)
                shard = root / f'testDebugShard{i}UnitTest'
                (client / 'suite-times').rename(shard)
                self.assertNotIn('system-out', (shard / 'TEST-0.xml').read_text())
            (client / 'suite-times').mkdir()
            for shard in root.glob('testDebug*UnitTest'):
                shard.rename(client / 'suite-times' / shard.name)
            run(merge)
            run(snapshot, root, GITHUB_OUTPUT=str(out))
            run(load, TIMINGS=out.read_text().strip().split('=', 1)[1], GITHUB_ENV=str(root / 'env'))
            weights = (client / 'android-times.properties').read_text()
            self.assertEqual(weights, (root / 'android-times.properties').read_text())
            self.assertIn('Case4Test=4000', weights)

    def test_desktop_lint_caches_both_clippy_targets_on_main(self):
        # rust-cache names a cache v0-rust-<key>-<job id>, or v0-rust-<shared-key>.
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-android.yml').read_text(encoding='utf-8'))['jobs']
        cache = {name: next(s['with'] for s in jobs[name]['steps'] if s.get('uses', '').startswith('Swatinem/rust-cache@'))
                 for name in ('desktop', 'desktop-lint')}
        self.assertNotIn('shared-key', cache['desktop-lint'])
        self.assertEqual(cache['desktop-lint']['workspaces'].splitlines(),
                         ['client/protocol -> target', 'client/protocol -> ../maccheck'])
        self.assertEqual(cache['desktop-lint']['save-if'], "${{ github.ref == 'refs/heads/main' }}")
        self.assertEqual(jobs['desktop-lint']['runs-on'], jobs['desktop']['runs-on'])

    def test_nightjar_dependency_caches_survive_manifest_edits(self):
        for name in ('android', 'ios', 'macos', 'webos', 'windows'):
            workflow = yaml.safe_load((ci.ROOT / f'.github/workflows/nightjar-{name}.yml').read_text(encoding='utf-8'))
            self.assertRegex(workflow['env']['DEPENDENCY_CACHE'], r'^[0-9a-f]{64}$')
            for job_name, job in workflow['jobs'].items():
                for step in job['steps']:
                    if str(step.get('uses', '')).startswith('Swatinem/rust-cache@'):
                        cache = step['with'].get('key', step['with'].get('shared-key'))
                        self.assertIn('${{ env.DEPENDENCY_CACHE }}', cache, f'{name}/{job_name}')
                        self.assertNotIn('hashFiles', cache, f'{name}/{job_name}')

    def test_weekly_ucrt_toolchain_only_feeds_checks(self):
        action = yaml.safe_load((ci.ROOT / '.github/actions/setup-windows-rust/action.yml').read_text(encoding='utf-8'))
        steps = action['runs']['steps']
        restore = next(s for s in steps if s.get('id') == 'tools-cache')
        save = next(s for s in steps if 'cache/save@' in s.get('uses', ''))
        self.assertEqual(save['with']['path'], restore['with']['path'])
        self.assertIn('steps.week.outputs.key', restore['with']['key'])
        self.assertLess(next(i for i, s in enumerate(steps) if s.get('id') == 'tools'), steps.index(save))
        main = PullRequestRunners.PUSH | {'github.job': 'windows', 'env.SIGNPATH_ENABLED': 'false'}
        self.assertFalse(_expression(restore['if'], main))
        self.assertTrue(_expression(restore['if'], main | {'github.job': 'test-build'}))
        self.assertTrue(_expression(save['if'], main | {'github.job': 'test-build'}))
        self.assertFalse(_expression(save['if'], main | {'github.job': 'test-build', 'github.ref': 'refs/heads/wip/a'}))
        build = (ci.ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        self.assertEqual([line.split('--profile fixture ')[1] for line in build.splitlines() if '--profile fixture ' in line],
                         ['-p butterpollo-probes --bin installed_driver_probe'])

    def test_promotable_host_packages_do_not_restore_compiled_output(self):
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))['jobs']
        for name in ('linux-package', 'windows', 'nvidia'):
            for step in jobs[name]['steps']:
                action = step.get('uses', '').split('@')[0]
                if action not in ('actions/cache', 'actions/cache/restore', 'Swatinem/rust-cache'):
                    continue
                cache = step.get('id', action)
                for event in ({}, {'inputs.beta': 'version-commit'}, {'inputs.publish': True},
                              {'github.ref_type': 'tag', 'github.ref': 'refs/tags/v1'}):
                    values = PullRequestRunners.PUSH | {'github.ref_type': 'branch', 'env.SIGNPATH_ENABLED': 'false'} | event
                    with self.subTest(job=name, cache=cache, event=event):
                        if _expression(str(step.get('if', 'true')), values):
                            self.assertTrue(_expression(str(step['with'].get('lookup-only', 'false')), values))

    def test_source_cache_save_and_lookup_are_limited_to_the_main_seed(self):
        path = ci.ROOT / '.github/actions/network-inputs/action.yml'
        lookup, seed, prepare, save = yaml.safe_load(path.read_text(encoding='utf-8'))['runs']['steps']
        self.assertRegex(seed['run'], r'/releases/download/v\d+\.\d+\.\d+/rubylight-network-sdk-sources.tar.gz')
        self.assertNotIn('|| exit 0', seed['run'])
        for ref, job in [('refs/heads/main', 'linux-package'), ('refs/heads/wip/x', 'linux-package'),
                         ('refs/pull/42/merge', 'linux-package'), ('refs/heads/main', 'ios-device')]:
            values = {'github.ref': ref, 'github.job': job}
            writer = ref == 'refs/heads/main' and job == 'linux-package'
            self.assertEqual(_expression(lookup['with']['lookup-only'], values), writer)
            self.assertEqual(_expression(seed['if'], values), writer)
            hit = values | {'steps.sources.outputs.cache-hit': 'true'}
            self.assertFalse(_expression(seed['if'], hit))
            self.assertEqual(_expression(prepare['if'], hit), not writer)
            self.assertFalse(_expression(save['if'], values))
            complete = values | {'steps.seed.outputs.complete': 'true'}
            self.assertTrue(_expression(prepare['if'], complete))
            self.assertEqual(_expression(save['if'], complete), ref == 'refs/heads/main')

    def test_network_archive_is_verified_and_never_used_by_a_promotable_linux_package(self):
        import importlib.util
        import tarfile
        spec = importlib.util.spec_from_file_location('prepare', ci.ROOT / '.github/actions/network-inputs/prepare.py')
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as work, contextlib.chdir(work):
            downloads = pathlib.Path('.network-inputs')
            downloads.mkdir()
            source = downloads / 'sources.tar.gz'
            with tarfile.open(source, 'w:gz') as archive:
                for name, body in [('upstream/REVISIONS', b'revision'), ('build.py', b'REVISION = "abc"')]:
                    info = tarfile.TarInfo('network-sdk-sources/libzt/' + name)
                    info.size = len(body)
                    archive.addfile(info, io.BytesIO(body))
            with self.assertRaisesRegex(ValueError, 'Wrong network source'):
                module.prepare(downloads, pathlib.Path(work), io.StringIO())
            env = pathlib.Path(work) / 'environment'
            env.touch()
            with (mock.patch.object(module, 'SOURCE_SHA256', hashlib.sha256(source.read_bytes()).hexdigest()),
                  mock.patch.dict(os.environ, GITHUB_JOB='linux-package', GITHUB_REF='refs/heads/main',
                                  GITHUB_ENV=str(env), RUNNER_TEMP=work)):
                module.main()
                self.assertEqual(env.read_text(), '')
                os.environ['GITHUB_REF'] = 'refs/heads/wip/test'
                module.main()
                self.assertIn('RUBYLIGHT_CI_LIBZT_REVISION=abc', env.read_text())
                self.assertIn('GOPROXY=file:', env.read_text())

    def test_network_input_cache_is_limited_to_validation_jobs(self):
        action = './.github/actions/network-inputs'
        users = set()
        for folder in ('.github/workflows', 'client/.github/workflows'):
            for path in (ci.ROOT / folder).glob('*.yml'):
                workflow = yaml.safe_load(path.read_text(encoding='utf-8'))
                for name, job in workflow['jobs'].items():
                    for step in job.get('steps', []):
                        if step.get('uses') == action:
                            users.add((folder, path.stem, name))
                            if name == 'linux-package':
                                for guard in ('!inputs.beta', '!inputs.publish', "github.ref_type != 'tag'"):
                                    self.assertIn(guard, step['if'])
                self.assertNotIn('RUBYLIGHT_CI_LIBZT', str(workflow))
        self.assertEqual(users, {('.github/workflows', 'nightjar-ios', job)
                                 for job in ('ios-device', 'ios-simulator', 'tvos')} |
                         {('.github/workflows', 'rust-windows', 'linux-package'),
                          ('.github/workflows', 'nightjar-webos', 'package')})
        setup = yaml.safe_load((ci.ROOT / '.github/actions/setup-windows-rust/action.yml').read_text(encoding='utf-8'))
        [use] = [step for step in setup['runs']['steps'] if step.get('uses') == action]
        self.assertIn("env.SIGNPATH_ENABLED == 'false'", use['if'])
        self.assertIn("startsWith(github.ref, 'refs/heads/wip/')", use['if'])
        self.assertNotIn('main', use['if'])

    def test_only_host_package_jobs_enable_private_networks(self):
        rw = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))
        self.assertNotIn('private_networks', rw[True]['workflow_dispatch']['inputs'])
        key = 'RUBYLIGHT_NETWORK_SDKS'
        self.assertEqual(rw['env'][key], '0')
        for name, job in rw['jobs'].items():
            # The same literal settings apply to WIP branches, main and release tags.
            expected = '1' if name in ('windows', 'linux-package') else '0'
            self.assertEqual(job.get('env', {}).get(key, rw['env'][key]), expected, name)

    def test_archived_tests_ask_nextest_for_the_program(self):
        # CARGO_BIN_EXE_ is a path on the PC that built the tests; the split jobs run them on others.
        for path in sorted((ci.ROOT / 'rust').glob('**/tests/**/*.rs')):
            text = path.read_text(encoding='utf-8')
            for name in set(re.findall(r'CARGO_BIN_EXE_([\w-]+)', text)):
                with self.subTest(path=path.relative_to(ci.ROOT).as_posix()):
                    self.assertIn(f'var_os("NEXTEST_BIN_EXE_{name}")', text)
                    self.assertEqual(text.count(f'CARGO_BIN_EXE_{name}'), 1)

    def test_archive_reports_must_cover_each_runnable_test_once(self):
        import runpy
        verify = runpy.run_path(str(ci.ROOT / CACHE_KEYS).replace('cache_keys.py', 'check_shards.py'))['verify']
        with tempfile.TemporaryDirectory() as tmp:
            directory = pathlib.Path(tmp)
            tests = {name: {'testcases': {'test': {'ignored': False}, 'manual': {'ignored': True}}}
                     for name in ('one', 'two')}
            (directory / 'list.json').write_text(json.dumps({'rust-suites': tests}), encoding='utf-8')

            def report(shard, binary, result=''):
                xml = f'<testcase classname="{binary}" name="test">{result}</testcase>'
                (directory / f'shard-{shard}.xml').write_text(
                    f'<testsuites><testsuite>{xml}</testsuite></testsuites>', encoding='utf-8')

            report(1, 'one')
            with self.assertRaises(FileNotFoundError):
                verify(directory)
            report(2, 'one')
            with self.assertRaises(ValueError):
                verify(directory)
            report(2, 'two', '<skipped/>')
            with self.assertRaises(ValueError):
                verify(directory)
            report(2, 'two')
            self.assertEqual(verify(directory), 2)

    def test_rust_windows_web_lint_job_is_parallel_and_blocks_publish(self):
        rw = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))
        jobs = rw['jobs']
        self.assertIn('test', jobs)
        self.assertIn('lint', jobs)
        self.assertIn('web-lint', jobs)

        lint_job = jobs['lint']
        web_job = jobs['web-lint']
        self.assertEqual(lint_job['runs-on'], 'windows-2022')
        self.assertEqual(web_job['runs-on'], 'ubuntu-24.04')
        self.assertEqual(web_job['needs'], lint_job['needs'])
        # A pull request runs lint only when asked.
        self.assertEqual(web_job['if'].split(' && (github.')[0], lint_job['if'].split(' && (github.')[0])

        # Windows-only release tests remain in lint; web console checks moved to web-lint.
        lint_runs = '\n'.join(s.get('run', '') for s in lint_job['steps'])
        self.assertIn('python tools/dev.py test-suite rust/release', lint_runs)
        self.assertFalse(any(str(s.get('uses', '')).startswith('actions/setup-node@') for s in lint_job['steps']))
        self.assertFalse(any(s.get('name') == 'Check the web console' for s in lint_job['steps']))

        node_step = next(s for s in web_job['steps'] if str(s.get('uses', '')).startswith('actions/setup-node@'))
        self.assertEqual(node_step['with']['cache-dependency-path'], 'rust/web/package-lock.json')
        web_step = next(s for s in web_job['steps'] if s.get('name') == 'Check the web console')
        self.assertEqual(web_step['working-directory'], 'rust/web')
        for cmd in ('npm ci --no-audit --no-fund', 'npm run check', 'node --test "*.test.mjs"', 'npm run build'):
            self.assertIn(cmd, web_step['run'])

        # SignPath wait loop still watches exact job names test and lint.
        wait_step = next(s for s in jobs['windows']['steps'] if s.get('name') == 'Wait for tests and clippy')
        self.assertIn('.name == "test" or .name == "lint"', wait_step['run'])

        # publish requires checks, which requires all three to pass. certum takes files of a main build
        # only that passed them (signed_files.py).
        self.assertLessEqual({'test', 'lint', 'web-lint'}, set(jobs['checks']['needs']))
        self.assertIn('checks', jobs['publish']['needs'])
        self.assertIn("needs.checks.result == 'success' && needs.windows.result == 'success'", jobs['publish']['if'])

    def test_the_host_run_takes_over_only_tests_that_passed_on_this_commit(self):
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))
        self.assertIn('schedule', jobs[True])
        self.assertIn("github.event_name == 'schedule' && 'weekly'", jobs['concurrency']['group'])
        jobs = jobs['jobs']
        # Only a push to main asks; a tag, a release by hand and the weekly run always test.
        self.assertEqual(jobs['gate']['if'], "github.event_name == 'push' && github.ref == 'refs/heads/main'")
        look = next(s for s in jobs['gate']['steps'] if s.get('id') == 'green')
        self.assertEqual(look['with']['jobs'].split(), ['test', 'lint', 'web-lint', 'linux'])
        self.assertEqual(look['with']['jobs'].split(), list(ci.CHECKS['host']))
        self.assertEqual({name for name, job in jobs.items() if 'needs.gate.outputs' in job.get('if', '')},
                         {'wincheck', 'test-build', 'lint', 'web-lint', 'linux'})
        # main's own package is always built here: a branch's is for validation only.
        self.assertNotIn('gate', jobs['windows']['needs'])
        checks = jobs['checks']
        self.assertEqual(checks['if'], '${{ !cancelled() && !needs.tag.outputs.run && !inputs.notes && !inputs.beta }}')
        for job in ('test', 'lint', 'web-lint', 'linux'):
            self.assertNotIn('continue-on-error', jobs[job])

    def test_the_linux_check_of_the_windows_code_holds_nothing_up(self):
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))['jobs']
        check = jobs['wincheck']
        self.assertEqual(check['runs-on'], 'ubuntu-24.04')
        self.assertNotIn('continue-on-error', check)
        self.assertIn('python3 tools/dev.py wincheck', [step.get('run') for step in check['steps']])
        # It starts with lint, which covers the same on Windows and which checks asks for instead.
        self.assertEqual(check['needs'], jobs['lint']['needs'])
        self.assertEqual(check['if'], jobs['lint']['if'])
        self.assertIn('lint', jobs['checks']['needs'])
        for name, job in jobs.items():
            self.assertNotIn('wincheck', job.get('needs', []), name)
            self.assertNotIn('wincheck', job.get('if', ''), name)

    # On Windows, bash may be the WSL starter without a Linux behind it.
    @unittest.skipUnless(os.name == 'posix' and shutil.which('bash'), 'runs the step with bash')
    def test_a_host_run_with_skipped_tests_ends_red(self):
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))['jobs']
        step = jobs['checks']['steps'][0]
        self.assertEqual(step['env']['RESULTS'],
                         '${{ needs.test.result }} ${{ needs.lint.result }} ${{ needs.web-lint.result }} ${{ needs.linux.result }}')

        def passes(results, green='', earlier='', event='push', ref='refs/heads/main'):
            env = dict(os.environ, RESULTS=results, GREEN=green, EARLIER=earlier, GITHUB_EVENT_NAME=event,
                       GITHUB_REF=ref, GITHUB_SHA='abc')
            return subprocess.run(['bash', '-e', '-c', step['run']], env=env, capture_output=True, timeout=30).returncode == 0

        run = 'https://example.org/1'
        self.assertTrue(passes('success success success success'))
        self.assertTrue(passes('success success success success', event='workflow_dispatch', ref='refs/heads/wip/a'))
        self.assertTrue(passes('skipped skipped skipped skipped', 'true', run))
        self.assertFalse(passes('skipped skipped skipped skipped'))
        self.assertFalse(passes('skipped skipped skipped skipped', 'false', run))
        self.assertFalse(passes('skipped skipped skipped skipped', 'true'))
        self.assertFalse(passes('skipped skipped skipped skipped', 'true', run, ref='refs/tags/v8.0.3'))
        self.assertFalse(passes('skipped skipped skipped skipped', 'true', run, event='workflow_dispatch'))
        self.assertFalse(passes('skipped skipped skipped skipped', 'true', run, event='pull_request'))
        self.assertFalse(passes('success skipped success success', 'true', run))
        for bad in ('failure', 'cancelled', 'skipped', ''):
            self.assertFalse(passes(f'success success success {bad}', 'true', run), bad)

    def test_rust_windows_skips_package_job_on_code_only_wip(self):
        rw = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))
        jobs = rw['jobs']
        self.assertIn('changes', jobs)
        changes = jobs['changes']
        self.assertEqual(changes['runs-on'], 'ubuntu-24.04')
        self.assertEqual(changes['permissions'], {'contents': 'read'})
        # Only a release commit on a full release branch opts out of classifying a WIP push.
        self.assertEqual(' '.join(changes['if'].split()),
                         "${{ !inputs.notes && "
                         "github.event_name == 'push' && startsWith(github.ref, 'refs/heads/wip/') && "
                         "!(startsWith(github.ref, 'refs/heads/wip/release-') && "
                         "startsWith(github.event.head_commit.message, 'release(')) }}")
        self.assertEqual(changes['outputs']['package'], '${{ steps.detect.outputs.package }}')

        # Compile immediately. The required test job waits for both the build and every shard.
        self.assertEqual(jobs['test']['needs'], ['test-build', 'test-run'])
        self.assertEqual(jobs['test-run']['needs'], 'test-build')
        self.assertEqual(jobs['test-run']['strategy']['matrix']['shard'], [1, 2])
        self.assertIn('check_shards.py', str(jobs['test']['steps']))
        for fast_job in ('test-build', 'lint', 'web-lint'):
            self.assertEqual(jobs[fast_job]['needs'], ['tag', 'gate'], fast_job)

        # A skipped or failed classifier must start both packages, just as on main.
        windows = jobs['windows']
        self.assertEqual(windows['needs'], ['tag', 'changes'])
        self.assertEqual(jobs['linux-package']['needs'], windows['needs'])
        self.assertEqual(jobs['linux-package']['if'], windows['if'])
        for clause in (
            '!cancelled()',
            "needs.tag.result != 'failure'",
            '!needs.tag.outputs.run',
            '!inputs.notes',
            "needs.changes.result != 'success' || needs.changes.outputs.package == 'true'",
        ):
            self.assertIn(clause, windows['if'])

        # Downstream release/signing jobs remain properly gated.
        self.assertIn("vars.CERTUM_SIGNING == 'true'", jobs['certum']['if'])
        self.assertIn("needs.certum.result == 'success'", jobs['publish']['if'])

        detect = next(s for s in changes['steps'] if s.get('id') == 'detect')
        script = detect['run'].split("python3 - <<'PY'\n", 1)[1].rsplit('\nPY', 1)[0]
        detect_code = compile(script, '<rust-windows-detect>', 'exec')
        with tempfile.TemporaryDirectory() as td:
            repo = pathlib.Path(td) / 'repo'
            repo.mkdir()
            out_file = pathlib.Path(td) / 'github_output.txt'
            _git(repo, 'init', '-q', '-b', 'main')
            (repo / 'rust/core/session/src').mkdir(parents=True)
            (repo / 'rust/core/session/src/lib.rs').write_text('pub fn a() {}\n', encoding='utf-8')
            _git(repo, 'add', '-A')
            _git(repo, 'commit', '-q', '-m', 'base')
            main_sha = _git(repo, 'rev-parse', 'HEAD')
            _git(repo, 'update-ref', 'refs/remotes/origin/main', main_sha)

            def run_detect(push_before='', via_subprocess=False):
                out_file.write_text('', encoding='utf-8')
                env = dict(os.environ, PUSH_BEFORE=push_before, GITHUB_OUTPUT=str(out_file))
                if via_subprocess:
                    res = subprocess.run([sys.executable, '-c', script], cwd=repo,
                                         env=env, capture_output=True, text=True, check=True)
                    stdout = res.stdout
                else:
                    buf = io.StringIO()
                    prev_cwd = pathlib.Path.cwd()
                    try:
                        os.chdir(repo)
                        with mock.patch.dict(os.environ, env, clear=True), contextlib.redirect_stdout(buf):
                            exec(detect_code, {'__name__': '__main__'})
                    finally:
                        os.chdir(prev_cwd)
                    stdout = buf.getvalue()
                data = dict(line.split('=', 1) for line in out_file.read_text(encoding='utf-8').splitlines() if '=' in line)
                return data['package'], stdout

            # Code-only wip push skips windows (run one case via subprocess to verify script startup too).
            _git(repo, 'checkout', '-q', '-b', 'wip/code')
            for rel in ('rust/core/session/src/lib.rs', 'rust/host/src/app.rs',
                        'rust/web/src/App.tsx', 'client/protocol/core/src/lib.rs'):
                p = repo / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text('// code change\n', encoding='utf-8')
            _git(repo, 'add', '-A')
            _git(repo, 'commit', '-q', '-m', 'code only')
            code_sha = _git(repo, 'rev-parse', 'HEAD')
            self.assertEqual(run_detect(push_before=main_sha, via_subprocess=True)[0], 'false')
            # Brand-new wip branch (all-zero before SHA) falls back to origin/main merge-base.
            self.assertEqual(run_detect(push_before='0' * 40)[0], 'false')

            # Packaging/driver/setup/service/release/asset/workflow paths all trigger windows.
            outer_paths = (rw.get('on') or rw[True])['push']['paths']
            for rel in (
                'rust/setup/src/main.rs',
                'rust/service/src/main.rs',
                'rust/service.ps1',
                'rust/drivers/rubylight-vdisplay/lib.rs',
                'rust/build.ps1',
                'rust/release/check.ps1',
                'rust/assets/package/icon.ico',
                'rust/vulkan-layer/src/lib.rs',
                'rust/mcp/src/main.rs',
                'rust/tools/build_ffmpeg.sh',
                'rust/tests/collect_environment.ps1',
                'rust/windows/abi/include/nvEncodeAPI.h',
                'rust/codec-patches/pyrowave/0001.patch',
                'rust/compatibility/list.json',
                'third-party/foo.h',
                '.cargo/config.toml',
                '.signpath/binaries.xml',
                '.github/actions/setup-windows-rust/action.yml',
                '.github/actions/network-inputs/action.yml',
                '.github/workflows/rust-windows.yml',
                'Cargo.toml',
                'Cargo.lock',
                'rust-toolchain.toml',
            ):
                # Every packaging input must also pass the outer push path filter.
                self.assertTrue(ci.triggers(outer_paths, [rel]), f'push paths miss packaging input {rel}')
                with self.subTest(path=rel):
                    _git(repo, 'checkout', '-q', '-B', 'wip/pkg', code_sha)
                    p = repo / rel
                    p.parent.mkdir(parents=True, exist_ok=True)
                    p.write_text('changed\n', encoding='utf-8')
                    _git(repo, 'add', '-A')
                    _git(repo, 'commit', '-q', '-m', f'touch {rel}')
                    pkg_sha = _git(repo, 'rev-parse', 'HEAD')
                    self.assertEqual(run_detect(push_before=code_sha)[0], 'true')
                    self.assertEqual(run_detect(push_before='0' * 40)[0], 'true')
                    if rel == 'rust/setup/src/main.rs':
                        # Multi-commit wip/** push: follow-up code-only commit after cancel-in-progress
                        # still diffs against merge-base(origin/main, HEAD), so packaging stays detected.
                        followup = repo / 'rust/core/session/src/lib.rs'
                        followup.write_text('// followup code-only edit\n', encoding='utf-8')
                        _git(repo, 'add', '-A')
                        _git(repo, 'commit', '-q', '-m', 'followup code only')
                        self.assertEqual(run_detect(push_before=pkg_sha)[0], 'true')
                        # Fallback to push_before when origin/main is absent; missing base fails safe.
                        _git(repo, 'update-ref', '-d', 'refs/remotes/origin/main')
                        self.assertEqual(run_detect(push_before=pkg_sha)[0], 'false')
                        self.assertEqual(run_detect(push_before=code_sha)[0], 'true')
                        self.assertEqual(run_detect(push_before='0' * 40)[0], 'true')
                        self.assertEqual(run_detect(push_before='deadbeef' * 5)[0], 'true')
                        _git(repo, 'update-ref', 'refs/remotes/origin/main', main_sha)

    def test_package_only_cuts_get_both_required_main_checks(self):
        for path in ('packaging/linux/a', 'packaging/debian/a', 'packaging/dkms/a', 'kernel/rubylight-vdisplay/a',
                     'third-party/a', '.signpath/a', 'rust/drivers/a'):
            self.assertLessEqual({'host', 'tools'}, set(ci.expected('main', [path])), path)

    def test_developer_tools_watches_workflows_and_caches_pip(self):
        dt = yaml.safe_load((ci.ROOT / '.github/workflows/developer-tools.yml').read_text(encoding='utf-8'))
        on = dt.get('on') or dt[True]
        self.assertIn('.github/workflows/*.yml', on['push']['paths'])
        py_step = next(s for s in dt['jobs']['checks']['steps']
                       if str(s.get('uses', '')).startswith('actions/setup-python@'))
        self.assertEqual(py_step['with']['cache'], 'pip')
        self.assertEqual(py_step['with']['cache-dependency-path'], 'tools/requirements-test.txt')

    def test_nightjar_macos_outer_triggers_and_large_diff_kosmickrisp_filter(self):
        mac = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-macos.yml').read_text(encoding='utf-8'))
        on = mac.get('on') or mac[True]
        self.assertIn('rust/codec-patches/pyrowave/**', on['push']['paths'])
        filter_step = next(s for s in mac['jobs']['changes']['steps'] if s.get('id') == 'filter')
        run_script = filter_step['run']
        # Must never pipe `echo "$changed" | grep -Eq` under `set -euo pipefail` (SIGPIPE 141 on >64KB diffs).
        self.assertNotIn('echo "$changed" | grep', run_script)
        self.assertIn('<<< "$changed"', run_script)
        m = re.search(r"if (grep -Eq '[^']+' <<< \"\$changed\"); then", run_script)
        self.assertIsNotNone(m, 'missing here-string grep check in nightjar-macos.yml')
        bash = shutil.which('bash')
        if os.name == 'nt':
            # Avoid Windows System32\bash.exe (WSL launcher) which lacks stdin/path parity with CI Bash.
            git_bash = pathlib.Path(os.environ.get('ProgramFiles', r'C:\Program Files')) / 'Git/bin/bash.exe'
            bash = str(git_bash) if git_bash.is_file() else None
        if bash:
            # Reproduce Astra's >160 KB changed-file list with a matching path on line 1.
            big_changed = '\n'.join(
                ['rust/codec-patches/pyrowave/0001-metal.patch']
                + [f'client/app/src/main/java/com/limelight/pkg{i:04d}/SomeLongFileName{i:04d}.java' for i in range(2500)]
            )
            self.assertGreater(len(big_changed.encode('utf-8')), 160_000)
            res = subprocess.run(
                [bash, '-c', f'set -euo pipefail; changed="$(cat)"; if {m.group(1)}; then echo true; else echo false; fi'],
                input=big_changed, capture_output=True, text=True, timeout=15,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertEqual(res.stdout.strip(), 'true')
            # The bundle check reads the icon with macos_icns.py. The unit tests run in another job.
            for name, runs in (('verify_macos_bundle.py', 'true'), ('macos_icns.py', 'true'),
                               ('test_package_macos_universal.py', 'false')):
                res = subprocess.run(
                    [bash, '-c', f'changed="$(cat)"; if {m.group(1)}; then echo true; else echo false; fi'],
                    input=f'client/protocol/desktop/tests/{name}', capture_output=True, text=True, timeout=15,
                )
                self.assertEqual(res.stdout.strip(), runs, name)

    def test_rust_windows_shader_cache_key_tracks_d3dcompiler_metadata(self):
        rw = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))
        for job_name in ('test-build', 'windows'):
            steps = rw['jobs'][job_name]['steps']
            key_idx, key_step = next((i, s) for i, s in enumerate(steps) if s.get('id') == 'shader-cache-key')
            restore_idx, restore_step = next((i, s) for i, s in enumerate(steps) if s.get('id') == 'shader-cache')
            self.assertLess(key_idx, restore_idx, job_name)
            self.assertEqual(restore_step['with']['key'], 'rust-shaders-v2-${{ steps.shader-cache-key.outputs.key }}', job_name)
            self.assertEqual(key_step['run'], f'python {CACHE_KEYS} shaders', job_name)
            if job_name == 'windows':
                self.assertEqual(key_step['if'], "env.SIGNPATH_ENABLED != 'true'")
                self.assertEqual(restore_step['if'], "env.SIGNPATH_ENABLED != 'true'")
        with tempfile.TemporaryDirectory() as td:
            tmp = pathlib.Path(td)
            files = (
                'rust/windows/abi/src/shaders/color.hlsl',
                'rust/windows/abi/src/shaders/rtx_video.hlsl',
                'rust/windows/abi/src/shaders/fixed.rs',
                'rust/windows/abi/build_shaders.rs',
            )
            for rel in files:
                p = tmp / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(f'// {rel}\n', encoding='utf-8')
            sysroot = tmp / 'Windows'
            dll = sysroot / 'System32' / 'd3dcompiler_47.dll'
            dll.parent.mkdir(parents=True)
            dll.write_bytes(b'dll-v1')
            os.utime(dll, ns=(1_700_000_000_000_000_000, 1_700_000_000_000_000_000))

            def run_key(system_root):
                # Strip case-insensitive SystemRoot/SYSTEMROOT before applying override on Windows.
                env = {k: v for k, v in os.environ.items() if k.lower() != 'systemroot'}
                if system_root is not None:
                    env['SystemRoot'] = str(system_root)
                return cache_key('shaders', tmp, env)

            base = run_key(sysroot)
            for rel in files:
                p = tmp / rel
                orig = p.read_text(encoding='utf-8')
                p.write_text(orig + '// edit\n', encoding='utf-8')
                self.assertNotEqual(run_key(sysroot), base, rel)
                p.write_text(orig, encoding='utf-8')
            # Same contents/size, different mtime -> cache key must rotate.
            os.utime(dll, ns=(1_700_000_000_000_000_000, 1_700_000_001_000_000_000))
            self.assertNotEqual(run_key(sysroot), base)
            # Same mtime, different size -> cache key must rotate.
            dll.write_bytes(b'dll-v1-longer')
            os.utime(dll, ns=(1_700_000_000_000_000_000, 1_700_000_000_000_000_000))
            self.assertNotEqual(run_key(sysroot), base)
            # Missing DLL falls back to unavailable marker without error.
            dll.unlink()
            missing = run_key(sysroot)
            self.assertNotEqual(missing, base)
            # Empty SystemRoot falls back to C:\Windows (matches explicit C:\Windows when present, else unavailable).
            expected_default = (
                run_key(r'C:\Windows')
                if pathlib.Path(r'C:\Windows\System32\d3dcompiler_47.dll').is_file()
                else missing
            )
            self.assertEqual(run_key(''), expected_default)

    def test_only_complete_shaders_are_kept_and_never_by_a_signpath_build(self):
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))['jobs']
        for name in ('test-build', 'windows'):
            steps = jobs[name]['steps']
            check = next(s for s in steps if s.get('id') == 'new-shaders')
            save = steps[steps.index(check) + 1]
            self.assertEqual(check['run'], f'python {CACHE_KEYS} shaders-complete', name)
            self.assertIn("github.ref == 'refs/heads/main'", check['if'], name)
            self.assertEqual("env.SIGNPATH_ENABLED != 'true'" in check['if'], name == 'windows', name)
            self.assertEqual(save['if'], "${{ always() && steps.new-shaders.outputs.complete == 'true' }}", name)
            self.assertEqual(save['with']['key'], '${{ steps.shader-cache.outputs.cache-primary-key }}', name)
        with tempfile.TemporaryDirectory() as td:
            local = pathlib.Path(td)
            output = local / 'output'

            def complete():
                output.write_text('', encoding='utf-8')
                subprocess.run([sys.executable, str(ci.ROOT / CACHE_KEYS), 'shaders-complete'], cwd=ci.ROOT, check=True,
                               env={**os.environ, 'LOCALAPPDATA': td, 'GITHUB_OUTPUT': str(output)}, capture_output=True)
                return output.read_text(encoding='utf-8').strip()

            self.assertEqual(complete(), 'complete=false')
            source = (ci.ROOT / 'rust/windows/abi/build_shaders.rs').read_text(encoding='utf-8')
            production = source.split('#[cfg(all(windows, not(test)))]\npub fn compile', 1)[0]
            entries = re.findall(r'\("(\w+)", "[vpc]s_5_0"\)', production)
            rtx = ('vertex', 'prepare', 'resolve')
            blobs = [f'rtx_video_{e}' if e in rtx else e for e in entries]
            self.assertEqual(len(blobs), 25)
            # Each kind of stream and capture in fixed.rs, at the capture's own size and scaled.
            kinds = (ci.ROOT / 'rust/windows/abi/src/shaders/fixed.rs').read_text(encoding='utf-8')
            kinds = re.findall(r'^ +"(\w+)": \d', kinds, re.M)
            self.assertEqual(len(kinds), 13)
            blobs += [f'yuv420_{kind}{size}_cs' for kind in kinds for size in ('', '_scaled')]
            cache = local / 'ButterpolloRust/shader-cache'
            for blob in blobs:
                self.assertEqual(complete(), 'complete=false', blob)
                (cache / f'key-of-{blob}').mkdir(parents=True)
                (cache / f'key-of-{blob}' / f'{blob}.dxbc').write_bytes(b'DXBC')
            self.assertEqual(complete(), 'complete=true')
            (cache / f'key-of-{blobs[0]}' / f'{blobs[0]}.dxbc').write_bytes(b'')
            self.assertEqual(complete(), 'complete=false')

    def test_android_and_macos_workflows_avoid_redundant_rust_builds(self):
        build_android = (ci.ROOT / 'client/protocol/build-android.sh').read_text(encoding='utf-8')
        cargo_lines = [
            line.strip() for line in build_android.splitlines()
            if line.strip().startswith(('cargo nextest run', 'cargo test --doc', 'cargo test '))
        ]
        self.assertEqual(len(cargo_lines), 3, cargo_lines)
        for line in cargo_lines:
            self.assertIn('--exclude nightjar-webos', line)
            self.assertIn('--exclude nightjar-desktop-usb', line)

        def pkg_list(cmd):
            tokens = shlex.split(cmd)
            return [tokens[i + 1] for i, tok in enumerate(tokens[:-1]) if tok == '-p']

        for wf_path in ('.github/workflows/nightjar-android.yml', 'client/.github/workflows/android.yml'):
            wf = yaml.safe_load((ci.ROOT / wf_path).read_text(encoding='utf-8'))
            desktop_steps = wf['jobs']['desktop']['steps']
            first = next(s for s in desktop_steps if s.get('name') in ('Test the desktop client', 'Test and lint the desktop client'))
            # Clippy covers the workspace in one of the jobs: the C library apart, which has no std to unwind with.
            runs = '\n'.join(s.get('run', '') for job in wf['jobs'].values() for s in job['steps'])
            for command in ('cargo clippy --workspace --exclude rubylight-protocol-ffi --all-targets --keep-going',
                            'CARGO_PROFILE_DEV_PANIC=abort cargo clippy -p rubylight-protocol-ffi --all-targets'):
                self.assertIn(f'{command} --locked -- -D warnings', runs, wf_path)
            pq = next(s for s in desktop_steps if s.get('name') == 'Test the PQ present pass')
            self.assertEqual(first['env']['NIGHTJAR_REQUIRE_GLSLANG'], '1', wf_path)
            first_line = next(l for l in first['run'].splitlines() if 'cargo nextest run' in l)
            pq_line = next(l for l in pq['run'].splitlines() if 'cargo nextest run' in l)
            for line in (first_line, pq_line):
                # Level 1 saved 20 s of building and doubled the time of the screen tests.
                self.assertNotIn('nightjar-desktop-ui.opt-level', line, wf_path)
            first_pkgs = pkg_list(first_line)
            pq_pkgs = pkg_list(pq_line)
            self.assertIn('nightjar-webos', first_pkgs, wf_path)
            self.assertIn('nightjar-desktop-usb', first_pkgs, wf_path)
            self.assertEqual(pq_pkgs, first_pkgs, wf_path)
            self.assertIn('--run-ignored ignored-only', pq_line, wf_path)
            self.assertIn("package(nightjar-desktop-media) & test(pq_present)", pq_line, wf_path)

        for wf_path in ('.github/workflows/nightjar-macos.yml', 'client/.github/workflows/macos.yml'):
            wf = yaml.safe_load((ci.ROOT / wf_path).read_text(encoding='utf-8'))
            step = next(s for s in wf['jobs']['desktop']['steps']
                        if s.get('name') == 'Test and lint against the bundled media libraries')
            darwin_line = next(l for l in step['run'].splitlines()
                               if 'cargo nextest run' in l and '-p nightjar-core' in l and '-p rubylight-traverse' in l)
            self.assertIn('--lib', shlex.split(darwin_line), wf_path)
            for package in ('nightjar-engine', 'nightjar-gamestream'):
                self.assertIn(f'-p {package}', darwin_line, wf_path)
                self.assertIn(f'package({package})', darwin_line, wf_path)

    def test_ci_checkouts_skip_unused_submodules_and_use_blobless_change_detection(self):
        for wf_path in ('.github/workflows/nightjar-android.yml', 'client/.github/workflows/android.yml'):
            wf = yaml.safe_load((ci.ROOT / wf_path).read_text(encoding='utf-8'))
            for job_name in ('build', 'lint', 'unit-tests', 'native'):
                checkout = next(s for s in wf['jobs'][job_name]['steps']
                                if str(s.get('uses', '')).startswith('actions/checkout@'))
                self.assertNotIn('submodules', checkout.get('with', {}), f'{wf_path}:{job_name}')
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        android_checkout = next(s for s in release['jobs']['android']['steps']
                                if str(s.get('uses', '')).startswith('actions/checkout@'))
        self.assertNotIn('submodules', android_checkout.get('with', {}))

        for wf_path in ('.github/workflows/rust-windows.yml', '.github/workflows/nightjar-macos.yml'):
            wf = yaml.safe_load((ci.ROOT / wf_path).read_text(encoding='utf-8'))
            checkout = next(s for s in wf['jobs']['changes']['steps']
                            if str(s.get('uses', '')).startswith('actions/checkout@'))
            self.assertEqual(checkout['with']['fetch-depth'], 0, wf_path)
            self.assertEqual(checkout['with']['filter'], 'blob:none', wf_path)


