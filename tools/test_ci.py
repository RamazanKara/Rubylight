import hashlib
import contextlib, http.server, io, json, os, pathlib, re, shlex, shutil, subprocess, sys, tempfile, threading, tomllib, unittest, zipfile
from unittest import mock

import yaml

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import ci  # noqa: E402
import release_nightjar  # noqa: E402

CACHE_KEYS = '.github/actions/setup-windows-rust/cache_keys.py'



def cache_key(kind, cwd, env):
    """The step output a workflow gets from cache_keys.py, run in cwd."""
    with tempfile.TemporaryDirectory() as td:
        output = pathlib.Path(td) / 'output'
        subprocess.run([sys.executable, str(ci.ROOT / CACHE_KEYS), kind], cwd=cwd,
                       env={**env, 'GITHUB_OUTPUT': str(output)}, capture_output=True, text=True, check=True)
        match = re.fullmatch(r'key=([0-9a-f]{16})\n', output.read_text(encoding='utf-8'))
    assert match, f'{kind}: no 16-digit key'
    return match[1]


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
        self.assertEqual(checks['if'], '${{ !cancelled() && !needs.tag.outputs.run && !inputs.notes && !inputs.beta && '
                                       "(github.event_name != 'pull_request' || github.event.label.name == 'full checks') }}")
        for job in ('test', 'lint', 'web-lint', 'linux'):
            self.assertNotIn('continue-on-error', jobs[job])

    def test_the_linux_check_of_the_windows_code_holds_nothing_up(self):
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))['jobs']
        check = jobs['wincheck']
        self.assertEqual(check['runs-on'], 'ubuntu-24.04')
        self.assertNotIn('continue-on-error', check)
        self.assertIn('python3 tools/dev.py wincheck', [step.get('run') for step in check['steps']])
        # It starts with lint, which covers the same on Windows and which checks asks for instead.
        # A pull request runs lint only when asked.
        self.assertEqual(check['needs'], jobs['lint']['needs'])
        self.assertEqual(check['if'].split(' && (github.')[0], jobs['lint']['if'].split(' && (github.')[0])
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
        self.assertTrue(passes('success success success success', event='pull_request', ref='refs/pull/1/merge'))
        self.assertTrue(passes('skipped skipped skipped skipped', 'true', run))
        self.assertFalse(passes('skipped skipped skipped skipped'))
        self.assertFalse(passes('skipped skipped skipped skipped', 'false', run))
        self.assertFalse(passes('skipped skipped skipped skipped', 'true'))
        self.assertFalse(passes('skipped skipped skipped skipped', 'true', run, ref='refs/tags/v8.0.3'))
        self.assertFalse(passes('skipped skipped skipped skipped', 'true', run, event='workflow_dispatch'))
        self.assertFalse(passes('success skipped success success', 'true', run))
        for bad in ('failure', 'cancelled', 'skipped', ''):
            self.assertFalse(passes(f'success success success {bad}', 'true', run), bad)

    def test_rust_windows_skips_package_job_on_code_only_pr_and_wip(self):
        rw = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))
        jobs = rw['jobs']
        self.assertIn('changes', jobs)
        changes = jobs['changes']
        self.assertEqual(changes['runs-on'], 'ubuntu-24.04')
        self.assertEqual(changes['permissions'], {'contents': 'read'})
        # Only a release commit on a full release branch opts out of classifying a WIP push.
        self.assertEqual(' '.join(changes['if'].split()),
                         "${{ !inputs.notes && (github.event.action != 'labeled' || github.event.label.name == 'full checks') && "
                         "(github.event_name == 'pull_request' || "
                         "(github.event_name == 'push' && startsWith(github.ref, 'refs/heads/wip/') && "
                         "!(startsWith(github.ref, 'refs/heads/wip/release-') && "
                         "startsWith(github.event.head_commit.message, 'release(')))) }}")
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
        # A pull request builds the Windows package only when asked.
        self.assertEqual(jobs['linux-package']['if'].split(' && (github.event.action')[0],
                         windows['if'].split(" && (github.event_name != 'pull_request'")[0])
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

            def run_detect(event_name, pr_base='', push_before='', via_subprocess=False):
                out_file.write_text('', encoding='utf-8')
                env = dict(os.environ, EVENT_NAME=event_name, PR_BASE=pr_base,
                           PUSH_BEFORE=push_before, GITHUB_OUTPUT=str(out_file))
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

            # Code-only PR skips windows (run one case via subprocess to verify script startup too).
            _git(repo, 'checkout', '-q', '-b', 'wip/code')
            for rel in ('rust/core/session/src/lib.rs', 'rust/host/src/app.rs',
                        'rust/web/src/App.tsx', 'client/protocol/core/src/lib.rs'):
                p = repo / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text('// code change\n', encoding='utf-8')
            _git(repo, 'add', '-A')
            _git(repo, 'commit', '-q', '-m', 'code only')
            code_sha = _git(repo, 'rev-parse', 'HEAD')
            self.assertEqual(run_detect('pull_request', pr_base=main_sha, via_subprocess=True)[0], 'false')
            self.assertEqual(run_detect('push', push_before=main_sha)[0], 'false')
            # Brand-new wip branch (all-zero before SHA) falls back to origin/main merge-base.
            self.assertEqual(run_detect('push', push_before='0' * 40)[0], 'false')
            # Missing base commit fails safe to building windows.
            self.assertEqual(run_detect('pull_request', pr_base='deadbeef' * 5)[0], 'true')

            # Packaging/driver/setup/service/release/asset/workflow paths all trigger windows.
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
                # Every packaging input must also pass the outer push/PR path filter.
                for event in ('push', 'pull_request'):
                    outer_paths = (rw.get('on') or rw[True])[event]['paths']
                    self.assertTrue(ci.triggers(outer_paths, [rel]), f'{event} paths miss packaging input {rel}')
                with self.subTest(path=rel):
                    _git(repo, 'checkout', '-q', '-B', 'wip/pkg', code_sha)
                    p = repo / rel
                    p.parent.mkdir(parents=True, exist_ok=True)
                    p.write_text('changed\n', encoding='utf-8')
                    _git(repo, 'add', '-A')
                    _git(repo, 'commit', '-q', '-m', f'touch {rel}')
                    pkg_sha = _git(repo, 'rev-parse', 'HEAD')
                    self.assertEqual(run_detect('pull_request', pr_base=main_sha)[0], 'true')
                    self.assertEqual(run_detect('push', push_before=code_sha)[0], 'true')
                    self.assertEqual(run_detect('push', push_before='0' * 40)[0], 'true')
                    if rel == 'rust/setup/src/main.rs':
                        # Multi-commit wip/** push: follow-up code-only commit after cancel-in-progress
                        # still diffs against merge-base(origin/main, HEAD), so packaging stays detected.
                        followup = repo / 'rust/core/session/src/lib.rs'
                        followup.write_text('// followup code-only edit\n', encoding='utf-8')
                        _git(repo, 'add', '-A')
                        _git(repo, 'commit', '-q', '-m', 'followup code only')
                        self.assertEqual(run_detect('push', push_before=pkg_sha)[0], 'true')
                        # Fallback to push_before when origin/main is absent.
                        _git(repo, 'update-ref', '-d', 'refs/remotes/origin/main')
                        self.assertEqual(run_detect('push', push_before=pkg_sha)[0], 'false')
                        self.assertEqual(run_detect('push', push_before=code_sha)[0], 'true')
                        self.assertEqual(run_detect('push', push_before='0' * 40)[0], 'true')
                        _git(repo, 'update-ref', 'refs/remotes/origin/main', main_sha)

    def test_package_only_cuts_get_both_required_main_checks(self):
        for path in ('packaging/linux/a', 'packaging/debian/a', 'packaging/dkms/a', 'kernel/rubylight-vdisplay/a',
                     'third-party/a', '.signpath/a', 'rust/drivers/a'):
            self.assertLessEqual({'host', 'tools'}, set(ci.expected('main', [path])), path)

    def test_developer_tools_watches_workflows_and_caches_pip(self):
        dt = yaml.safe_load((ci.ROOT / '.github/workflows/developer-tools.yml').read_text(encoding='utf-8'))
        on = dt.get('on') or dt[True]
        for event in ('push', 'pull_request'):
            self.assertIn('.github/workflows/*.yml', on[event]['paths'], event)
        py_step = next(s for s in dt['jobs']['checks']['steps']
                       if str(s.get('uses', '')).startswith('actions/setup-python@'))
        self.assertEqual(py_step['with']['cache'], 'pip')
        self.assertEqual(py_step['with']['cache-dependency-path'], 'tools/requirements-test.txt')

    def test_nightjar_macos_outer_triggers_and_large_diff_kosmickrisp_filter(self):
        mac = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-macos.yml').read_text(encoding='utf-8'))
        on = mac.get('on') or mac[True]
        for event in ('push', 'pull_request'):
            self.assertIn('rust/codec-patches/pyrowave/**', on[event]['paths'], event)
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


class Watch(unittest.TestCase):
    def runs(self, *items):
        return json.dumps([dict(databaseId=i, workflowName=name, headSha='abc', status=status, conclusion=conclusion,
                                event=event, url=f'https://x/{i}', createdAt='2026-11-18T00:00:00Z',
                                updatedAt='2026-11-18T00:10:00Z') for i, (name, status, conclusion, event) in enumerate(items)])

    lint = 'failure'

    def main(self, gh_outputs, *argv, files=('rust/core/session/src/lib.rs',)):
        calls = []

        def gh(*args, check=True):
            calls.append(args)
            if args[0] == 'run' and args[1] == 'list':
                return gh_outputs.pop(0) if len(gh_outputs) > 1 else gh_outputs[0]
            if args[0] == 'run' and args[1] == 'view':
                if 'attempt,status,conclusion,jobs' in args:
                    return json.dumps(dict(attempt=1, status='completed', conclusion='success',
                                           jobs=[dict(name=n, conclusion='success') for n in (*ci.CHECKS['host'], *ci.CHECKS['tools'])]))
                return json.dumps(dict(jobs=[dict(name='lint', conclusion=self.lint), dict(name='test', conclusion='success')]))
            return ''
        out = io.StringIO()
        with mock.patch.object(ci, 'gh', side_effect=gh), mock.patch.object(ci, 'remote_head', return_value='abc'), \
                mock.patch.object(ci, 'branch_files', return_value=files), \
                mock.patch.object(ci.time, 'sleep'), contextlib.redirect_stdout(out):
            code = ci.main(['wip/x', '--poll', '0', *(['--settle', '0'] if '--settle' not in argv else []), *argv])
        return code, out.getvalue(), calls

    def test_passed_runs_exit_zero(self):
        self.lint = None  # still running
        code, out, _ = self.main([self.runs(('Rubylight Windows', 'in_progress', '', 'push'),
                                            ('Developer workflow checks', 'completed', 'success', 'push')),
                                  self.runs(('Rubylight Windows', 'completed', 'success', 'push'),
                                            ('Developer workflow checks', 'completed', 'success', 'push'))])
        self.assertEqual(code, 0, out)
        self.assertIn('Rubylight Windows            success', out)

    def test_a_failed_run_names_its_jobs(self):
        code, out, _ = self.main([self.runs(('Rubylight Windows', 'completed', 'failure', 'push'))])
        self.assertEqual(code, 1)
        self.assertIn('failed job: lint', out)
        self.assertNotIn('failed job: test', out)

    def test_the_first_red_job_ends_the_wait_and_is_named(self):
        going = self.runs(('Rubylight Windows', 'in_progress', '', 'push'))
        beside = self.runs(('Rubylight Windows', 'in_progress', '', 'push'),
                           ('Developer workflow checks', 'completed', 'success', 'push'))
        done = self.runs(('Rubylight Windows', 'completed', 'success', 'push'),
                         ('Developer workflow checks', 'completed', 'success', 'push'))
        log = '2026-12-22T17:00:12.7911684Z error[E0053]: method `start` has an incompatible type for trait\n'
        with mock.patch.object(ci, 'run', return_value=log) as asked:
            code, out, calls = self.main([beside])
        self.assertEqual(code, 1, out)
        self.assertIn('failed job: lint', out)
        self.assertIn('Still running: Rubylight Windows (', out)
        self.assertIn('error[E0053]', out)
        self.assertIn('/logs', asked.call_args_list[0].args[2])
        with mock.patch.object(ci, 'run', side_effect=SystemExit('HTTP 404')):
            code, out, _ = self.main([beside])
        self.assertEqual(code, 1, 'no log is no reason to wait on')
        self.assertIn('failed job: lint', out)
        self.assertFalse([call for call in calls if 'cancel' in call or 'rerun' in call])
        self.assertEqual(self.main([beside, done], '--keep-going')[0], 0)

        def looks(conclusion):
            jobs = json.dumps(dict(jobs=[dict(name='lint', conclusion=conclusion, databaseId=7)]))
            with mock.patch.object(ci, 'gh', return_value=jobs):
                return [job['id'] for job in ci.red_jobs(json.loads(going)[0])]
        self.assertEqual([looks(c) for c in ('failure', 'timed_out', 'cancelled', 'skipped', 'success', None)],
                         [[7], [7], [], [], [], []])

    def test_a_failed_run_ends_the_wait_for_the_others(self):
        code, out, _ = self.main([self.runs(('Rubylight Windows', 'completed', 'failure', 'push'),
                                            ('Developer workflow checks', 'queued', '', 'push'))])
        self.assertEqual(code, 1, out)
        self.assertIn('Still running: Developer workflow checks', out)

    def test_no_run_says_how_to_start_one(self):
        code, out, _ = self.main(['[]'])
        self.assertEqual(code, 2)
        self.assertIn('--dispatch host', out)

    def test_dispatch_starts_the_workflows_and_watches_only_the_new_runs(self):
        earlier = ('Nightjar Android', 'completed', 'failure', 'workflow_dispatch')
        code, out, calls = self.main([self.runs(earlier),  # before dispatching: an earlier dispatch
                                      self.runs(earlier),  # the new run has not appeared yet
                                      self.runs(earlier, ('Nightjar Android', 'completed', 'success', 'workflow_dispatch'))],
                                     '--dispatch', 'android', '--settle', '5')
        self.assertIn(('workflow', 'run', 'nightjar-android.yml', '--ref', 'wip/x'), calls)
        self.assertEqual(code, 0, out)
        self.assertNotIn('failure', out)

    def dispatch_macs(self, lint, *argv, others=(), heads=('abc',), workflows='macos,ios'):
        """--dispatch macos,ios where Nightjar Android's desktop-lint ended as `lint` (a list: one answer per look)."""
        answers = list(lint) if isinstance(lint, list) else [lint]
        android = [] if lint is None else [('Nightjar Android', 'in_progress', '', 'push')]
        macs = [(name, 'completed', 'success', 'workflow_dispatch') for name in ('Nightjar macOS', 'Nightjar iOS', *others)]
        calls = []

        def gh(*args, check=True):
            calls.append(args)
            if args[:2] == ('run', 'list'):
                started = [call[2] for call in calls if call[0] == 'workflow']
                again = [('Nightjar Android', 'completed', 'success', 'workflow_dispatch')] if 'nightjar-android.yml' in started else []
                return self.runs(*android, *again, *(macs if 'nightjar-macos.yml' in started else ()))
            if args[:2] == ('run', 'view'):
                answer = answers.pop(0) if len(answers) > 1 else answers[0]
                return json.dumps(dict(jobs=[dict(name='desktop', conclusion='failure'), dict(name='desktop-lint', conclusion=answer)]))
            return ''
        out, heads = io.StringIO(), list(heads)
        with mock.patch.object(ci, 'gh', side_effect=gh), mock.patch.object(ci.time, 'sleep'), contextlib.redirect_stdout(out), \
                mock.patch.object(ci, 'remote_head', side_effect=lambda _: heads.pop(0) if len(heads) > 1 else heads[0]):
            code = ci.main(['wip/x', '--poll', '0', '--settle', '0', '--dispatch', workflows, *argv])
        return code, out.getvalue(), [call[2] for call in calls if call[0] == 'workflow']

    def test_the_macs_start_only_once_linux_has_compiled_the_commit(self):
        both = ['nightjar-macos.yml', 'nightjar-ios.yml']
        self.assertEqual(self.dispatch_macs(['', '', 'success'])[::2], (0, both))
        for lint, argv, code, said in (('failure', (), 1, 'did not pass'), (None, (), 2, 'Add android'),
                                       ('', ('--no-wait',), 3, 'still running'), ('', ('--timeout', '0'), 3, 'still running')):
            with self.subTest(lint=lint, argv=argv):
                got, out, started = self.dispatch_macs(lint, *argv)
                self.assertEqual((got, started), (code, []), out)
                self.assertIn(said, out)
        self.assertEqual(self.dispatch_macs('failure', '--anyway')[2], both)
        self.assertEqual(json.loads(self.dispatch_macs('failure', '--json')[1])['status'], 'not_compiled')
        # The Macs would start on whatever the branch has by then.
        got, out, started = self.dispatch_macs('success', heads=('abc', 'def'))
        self.assertEqual((got, started), (2, []), out)
        self.assertIn('moved from abc to def', out)

    def test_an_android_run_started_with_the_macs_replaces_the_failed_one(self):
        # Only the new run is asked; it is the first to be looked at.
        code, out, started = self.dispatch_macs(['success', 'failure'], workflows='android,macos')
        self.assertEqual(started, ['nightjar-android.yml', 'nightjar-macos.yml'], out)
        self.assertEqual(ci.compiled.__defaults__, ((),))
        with mock.patch.object(ci, 'runs_for', return_value=json.loads(self.runs(('Nightjar Android', 'completed', 'failure', 'push')))), \
                mock.patch.object(ci, 'gh', return_value=json.dumps(dict(jobs=[dict(name='desktop-lint', conclusion='failure')]))):
            self.assertEqual(ci.compiled('wip/x', 'abc'), 'failure')
            self.assertIsNone(ci.compiled('wip/x', 'abc', {0}))

    def test_the_job_the_macs_wait_for_exists(self):
        workflow, job = ci.COMPILES
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows' / ci.WORKFLOWS[workflow]).read_text(encoding='utf-8'))['jobs']
        self.assertIn(job, jobs)
        self.assertNotIn('name', jobs[job])
        self.assertIn('python3 ../tools/dev.py maccheck', [step.get('run') for step in jobs[job]['steps']])

    def test_an_expected_workflow_that_did_not_run_is_no_pass(self):
        runs = self.runs(('Developer workflow checks', 'completed', 'success', 'push'))
        for args, expected in [((), 2), (('--no-wait',), 0)]:
            code, out, _ = self.main([runs], *args, files=['rust/core/session/src/lib.rs', 'tools/dev.py'])
            self.assertEqual(code, expected, out)
            self.assertIn('Not started: Rubylight Windows', out)
            self.assertIn('Readiness: missing', out)

    def test_mac_jobs_without_a_machine_wait_again_and_real_failures_do_not(self):
        failed = self.runs(('Nightjar macOS', 'completed', 'failure', 'workflow_dispatch'))
        passed = self.runs(('Nightjar macOS', 'completed', 'success', 'workflow_dispatch'))
        none = dict(name='DMG', conclusion='cancelled', steps=[])
        built = dict(name='gate', conclusion='success', steps=[{}])

        def watch(lists, *jobs, name='Nightjar macOS', heads=lambda: 'abc'):
            calls = []

            def gh(*args, check=True):
                self.assertFalse(check and args[:2] == ('run', 'rerun'), 'a refused restart ends no wait')
                calls.append(args)
                if args[:2] == ('run', 'list'):
                    return (lists.pop(0) if len(lists) > 1 else lists[0]).replace('Nightjar macOS', name)
                return json.dumps(dict(jobs=jobs)) if args[:2] == ('run', 'view') else ''
            with mock.patch.object(ci, 'gh', side_effect=gh), mock.patch.object(ci, 'remote_head', side_effect=lambda _: heads()), \
                    mock.patch.object(ci, 'branch_files', return_value=[]), mock.patch.object(ci.time, 'sleep'), \
                    contextlib.redirect_stdout(io.StringIO()):
                code = ci.main(['wip/x', '--poll', '0', '--settle', '0', '--digest-lines', '0'])
            return code, calls.count(('run', 'rerun', '0', '--failed'))

        self.assertEqual(watch([failed, passed], built, none), (0, 1))
        self.assertEqual(watch([failed], built, none), (1, 3), 'no more than three times')
        self.assertEqual(watch([failed], none, dict(none, conclusion='failure', steps=[{}])), (1, 0))
        self.assertEqual(watch([failed], built, dict(none, steps=[{}])), (1, 0), 'stopped while it ran')
        self.assertEqual(watch([failed], built, none, name='Nightjar Windows'), (1, 0))
        moved = iter(['abc', 'def'])
        self.assertEqual(watch([failed], built, none, heads=lambda: next(moved)), (1, 0), "a newer commit's Macs go on")

    def test_a_question_outlives_a_short_outage_and_a_start_is_never_repeated(self):
        def answers(*items):
            return mock.patch.object(ci.subprocess, 'run', side_effect=[
                mock.Mock(returncode=code, stdout=out, stderr=err) for code, out, err in items])
        away = (1, '', 'failed to get runs: HTTP 503: No server is currently available')
        with mock.patch.object(ci.time, 'sleep') as sleep:
            with answers(away, away, (0, '[]', '')):
                self.assertEqual(ci.gh('run', 'list'), '[]')
            self.assertEqual(sleep.call_count, 2)
            sleep.reset_mock()
            for args, answer in ((('run', 'list'), (1, '', 'HTTP 404: Not Found')), (('workflow', 'run', 'x.yml'), away)):
                with answers(answer), self.assertRaises(SystemExit):
                    ci.gh(*args)
            with answers(*[away] * 6), self.assertRaises(SystemExit) as end:
                ci.gh('run', 'list')
            self.assertIn('503', str(end.exception))
            self.assertEqual(sleep.call_count, 5)

    def test_an_unpushed_branch_pushes_nothing(self):
        out = io.StringIO()
        with mock.patch.object(ci, 'remote_head', return_value=None), mock.patch.object(ci, 'gh') as gh, \
                contextlib.redirect_stdout(out):
            self.assertEqual(ci.main(['wip/none']), 2)
        gh.assert_not_called()
        self.assertIn('push it first', out.getvalue())


def _split_shell_clauses(script):
    text = script.replace('\r\n', '\n').replace('\\\n', ' ')
    clauses, buf = [], []
    quote, escape, i, n = None, False, 0, len(text)
    while i < n:
        ch = text[i]
        if escape:
            buf.append(ch)
            escape = False
            i += 1
            continue
        if quote:
            if ch == '\\' and quote == '"':
                escape = True
            elif ch == quote:
                quote = None
            buf.append(ch)
            i += 1
            continue
        if ch in ("'", '"'):
            quote = ch
            buf.append(ch)
            i += 1
        elif ch == '\\':
            escape = True
            buf.append(ch)
            i += 1
        elif ch == '#' and (not buf or buf[-1].isspace()):
            while i < n and text[i] != '\n':
                i += 1
        elif ch in ('\n', ';'):
            clauses.append(''.join(buf))
            buf.clear()
            i += 1
        elif text[i:i + 2] in ('&&', '||'):
            clauses.append(''.join(buf))
            buf.clear()
            i += 2
        else:
            buf.append(ch)
            i += 1
    if buf:
        clauses.append(''.join(buf))
    return clauses


def _has_doctestable_lib(pkg_dir, pkg_toml):
    lib = pkg_toml.get('lib') or {}
    if lib.get('doctest') is False:
        return False
    crate_types = lib.get('crate-type') or []
    if crate_types and all(ct in ('cdylib', 'staticlib') for ct in crate_types):
        return False
    lib_path = pkg_dir / (lib.get('path') or 'src/lib.rs')
    return lib_path.is_file()


def _cargo_manifest_packages(manifest_path):
    manifest = tomllib.loads(manifest_path.read_text(encoding='utf-8'))
    base = manifest_path.parent
    ws = manifest.get('workspace')
    if ws is None:
        pkg = manifest.get('package', {})
        name = pkg.get('name')
        return ({name: _has_doctestable_lib(base, manifest)} if name else {}), ([name] if name else [])
    members = ws.get('members') or []
    member_dirs = []
    for pattern in members:
        if any(ch in pattern for ch in ('*', '?', '[')):
            member_dirs.extend(sorted(p for p in base.glob(pattern) if (p / 'Cargo.toml').is_file()))
        else:
            member_dirs.append(base / pattern)
    packages = {}
    dir_to_name = {}
    for directory in member_dirs:
        cargo_toml = directory / 'Cargo.toml'
        if not cargo_toml.is_file():
            continue
        pkg = tomllib.loads(cargo_toml.read_text(encoding='utf-8'))
        name = pkg.get('package', {}).get('name')
        if name:
            packages[name] = _has_doctestable_lib(directory, pkg)
            dir_to_name[directory.resolve()] = name
    default_members = ws.get('default-members')
    if default_members is not None:
        defaults = [dir_to_name[(base / m).resolve()] for m in default_members if (base / m).resolve() in dir_to_name]
    else:
        defaults = list(packages)
    return packages, defaults


def _find_manifest(cwd, manifest_arg):
    if manifest_arg:
        return (cwd / manifest_arg).resolve()
    current = cwd.resolve()
    while True:
        candidate = current / 'Cargo.toml'
        if candidate.is_file():
            return candidate
        if current.parent == current:
            raise FileNotFoundError(f'No Cargo.toml found from {cwd}')
        current = current.parent


def _workflow_doctest_violations(workflow_data, workflow_name, root):
    violations = []
    wf_cwd = (workflow_data.get('defaults') or {}).get('run', {}).get('working-directory', '')
    for job_name, job in (workflow_data.get('jobs') or {}).items():
        if not isinstance(job, dict):
            continue
        job_cwd = (job.get('defaults') or {}).get('run', {}).get('working-directory', wf_cwd)
        for idx, step in enumerate(job.get('steps') or [], start=1):
            if not isinstance(step, dict) or not isinstance(step.get('run'), str):
                continue
            step_cwd = step.get('working-directory', job_cwd)
            cwd = (root / step_cwd).resolve() if step_cwd else root.resolve()
            step_label = step.get('name') or f'step #{idx}'
            for clause in _split_shell_clauses(step['run']):
                stripped = clause.strip().lstrip('(').strip()
                if not stripped:
                    continue
                try:
                    tokens = shlex.split(stripped)
                except ValueError:
                    tokens = stripped.split()
                if not tokens:
                    continue
                if tokens[0] == 'cd' and len(tokens) >= 2 and not tokens[1].startswith('-'):
                    target = tokens[1]
                    if not target.startswith(('$', '~')):
                        cwd = (cwd / target).resolve()
                    continue
                if tokens[0] != 'cargo':
                    continue
                sub_idx = 2 if len(tokens) > 1 and tokens[1].startswith('+') else 1
                if len(tokens) <= sub_idx + 1 or tokens[sub_idx] != 'test' or '--doc' not in tokens[sub_idx + 1:]:
                    continue
                manifest_arg, pkg_args, exclude_args, workspace_flag = None, [], [], False
                i = sub_idx + 1
                while i < len(tokens):
                    tok = tokens[i]
                    if tok == '--':
                        break
                    if tok == '--manifest-path' and i + 1 < len(tokens):
                        manifest_arg = tokens[i + 1]
                        i += 2
                        continue
                    if tok.startswith('--manifest-path='):
                        manifest_arg = tok.split('=', 1)[1]
                    elif tok in ('-p', '--package') and i + 1 < len(tokens):
                        pkg_args.append(tokens[i + 1])
                        i += 2
                        continue
                    elif tok.startswith(('--package=', '-p=')):
                        pkg_args.append(tok.split('=', 1)[1])
                    elif tok == '--exclude' and i + 1 < len(tokens):
                        exclude_args.append(tokens[i + 1])
                        i += 2
                        continue
                    elif tok.startswith('--exclude='):
                        exclude_args.append(tok.split('=', 1)[1])
                    elif tok in ('--workspace', '--all'):
                        workspace_flag = True
                    i += 1
                manifest_path = _find_manifest(cwd, manifest_arg)
                packages, defaults = _cargo_manifest_packages(manifest_path)
                if pkg_args:
                    targets = pkg_args
                elif workspace_flag:
                    targets = [p for p in packages if p not in exclude_args]
                else:
                    targets = [p for p in defaults if p not in exclude_args]
                if targets and not any(packages.get(t, False) for t in targets):
                    violations.append(
                        f'{workflow_name} job={job_name} step="{step_label}": '
                        f'cargo test --doc targets bin-only/non-doctest crate(s) {targets} ({stripped})'
                    )
    return violations


class WorkflowDoctests(unittest.TestCase):
    def test_no_workflow_runs_cargo_doc_on_bin_only_crates(self):
        workflows_dir = ci.ROOT / '.github' / 'workflows'
        violations = []
        for path in sorted(workflows_dir.glob('*.yml')):
            data = yaml.safe_load(path.read_text(encoding='utf-8')) or {}
            violations.extend(_workflow_doctest_violations(data, path.name, ci.ROOT))
        self.assertEqual(violations, [], '\n'.join(violations))

    def test_bin_only_doctest_detector_catches_desktop_only_and_allows_mixed_lib_targets(self):
        bad_wf = yaml.safe_load("""
defaults:
  run:
    working-directory: client
jobs:
  desktop:
    steps:
      - name: Test and lint the desktop client
        run: |
          cd protocol
          cargo test --doc -p nightjar-desktop --locked
""")
        bad = _workflow_doctest_violations(bad_wf, 'synthetic.yml', ci.ROOT)
        self.assertEqual(len(bad), 1, bad)
        self.assertIn('nightjar-desktop', bad[0])

        ok_wf = yaml.safe_load("""
jobs:
  desktop:
    defaults:
      run:
        working-directory: client/protocol
    steps:
      - name: Mixed lib and bin targets plus lib manifest
        run: |
          cargo test --doc --locked -p nightjar-desktop -p nightjar-core -p nightjar-policy
          cargo test --doc --locked --manifest-path core/Cargo.toml
""")
        self.assertEqual(_workflow_doctest_violations(ok_wf, 'synthetic-ok.yml', ci.ROOT), [])


class NightjarProfiles(unittest.TestCase):
    def test_desktop_tests_and_clippy_compile_the_dependencies_for_one_panic_kind_only(self):
        """Tests unwind; beside a program of a profile that aborts, Cargo compiles every dependency twice."""
        found = []
        for folder in ('.github/workflows', 'client/.github/workflows'):
            for path in sorted((ci.ROOT / folder).glob('*.yml')):
                workflow = yaml.safe_load(path.read_text(encoding='utf-8'))
                for name, job in (workflow.get('jobs') or {}).items():
                    script = '\n'.join(str(step.get('run', '')) for step in job.get('steps', []))
                    # The five desktop crates together hold a program and tests that start it.
                    if re.search(r'cargo (clippy|nextest run)[^\n]*(-p nightjar-desktop |--workspace )', script):
                        env = {**(workflow.get('env') or {}), **(job.get('env') or {})}
                        found.append(f'{folder}/{path.name} {name}')
                        with self.subTest(job=found[-1]):
                            self.assertEqual(env.get('CARGO_PROFILE_DEV_PANIC'), 'unwind')
        self.assertGreaterEqual(len(found), 6, found)


def _expression(text, values):
    """What GitHub makes of an `if` or `${{ }}` expression, as far as the workflows here use them."""
    text = text.strip()
    if text.startswith('${{') and text.endswith('}}') and text.count('${{') == 1:
        text = text[3:-2]

    def python(token):
        string, operator, name = token.groups()
        if string:
            return repr(string[1:-1].replace("''", "'"))
        if operator:
            return {'&&': ' and ', '||': ' or ', '!': ' not '}[operator]
        if name in ('true', 'false'):
            return name.title()
        if re.match(r'\s*\(', token.string[token.end():]):
            return {'format': '_format', 'contains': '_contains', 'startsWith': '_starts'}.get(name, name)
        return f'_value({name!r})'

    source = re.sub(r"('(?:[^']|'')*')|(&&|\|\||!(?!=))|([A-Za-z_][\w.-]*)", python, ' '.join(text.split()))
    return eval(source, {'__builtins__': {}, '_value': lambda name: values.get(name, ''),  # noqa: S307
                         '_format': lambda pattern, *a: pattern.format(*a),
                         '_contains': lambda where, what: str(what) in str(where),
                         '_starts': lambda where, what: str(where).startswith(what),
                         'cancelled': lambda: False, 'always': lambda: True})


def _filled(text, values):
    return re.sub(r'\$\{\{.*?\}\}', lambda m: str(_expression(m[0], values)), str(text), flags=re.S)


class PullRequestRunners(unittest.TestCase):
    """What a pull request starts, so that releases and betas find runners free."""

    PUSH = {'github.event_name': 'push', 'github.ref': 'refs/heads/main', 'github.run_id': '77'}
    NEW_COMMIT = {'github.event_name': 'pull_request', 'github.event.action': 'synchronize',
                  'github.ref': 'refs/pull/5/merge', 'github.run_id': '77'}
    ASKED = dict(NEW_COMMIT, **{'github.event.action': 'labeled', 'github.event.label.name': 'full checks'})
    OTHER_LABEL = dict(ASKED, **{'github.event.label.name': 'bug'})

    @staticmethod
    def _workflows(root=ci.ROOT):
        for path in sorted((root / '.github/workflows').glob('*.yml')):
            workflow = yaml.safe_load(path.read_text(encoding='utf-8'))
            events = workflow.get('on', workflow.get(True))
            if 'pull_request' in events:
                yield path.stem, events['pull_request'], workflow

    def _started(self, workflow, event):
        """The jobs this event starts, if every job passes and changed paths ask for all."""
        jobs, results, values = workflow['jobs'], {}, dict(event)
        while len(results) < len(jobs):
            ready = [name for name, job in jobs.items() if name not in results and
                     set(_needs(job)) <= set(results)]
            self.assertTrue(ready)
            for name in ready:
                job = jobs[name]
                condition = str(job.get('if', 'true'))
                passed = all(results[need] == 'success' for need in _needs(job))
                runs = (passed or re.search(r'cancelled\(\)|always\(\)', condition)) and _expression(condition, values)
                results[name] = values[f'needs.{name}.result'] = 'success' if runs else 'skipped'
                for output in job.get('outputs', {}) if runs else ():
                    values[f'needs.{name}.outputs.{output}'] = 'true' if output in ('package', 'kosmickrisp') else ''
        return {name for name, result in results.items() if result == 'success'}

    def test_a_push_to_a_pull_request_starts_linux_only(self):
        started = {}
        for name, trigger, workflow in self._workflows():
            jobs = self._started(workflow, self.NEW_COMMIT)
            started[name] = jobs
            for job in jobs:
                self.assertRegex(_filled(workflow['jobs'][job]['runs-on'], self.NEW_COMMIT), '^ubuntu-', f'{name} {job}')
        self.assertEqual(started['rust-windows'], {'changes', 'wincheck', 'linux', 'web-lint', 'linux-package'})
        self.assertEqual(started['developer-tools'], {'gate', 'checks', 'linux', 'decky'})
        self.assertEqual(started['nightjar-android'], {'gate', 'docs', 'desktop', 'desktop-lint', 'lint', 'unit-tests', 'native'})
        for name in ('nightjar-macos', 'nightjar-ios', 'nightjar-windows', 'nightjar-windows-arm64', 'macos-host'):
            self.assertEqual(started[name], set(), name)

    def test_the_shared_client_crates_are_tested_once_with_and_without_the_app(self):
        # protocol/build-android.sh tests them in `build`, which a pull request gets only with the label.
        for root, name in ((ci.ROOT, 'nightjar-android'), (ci.ROOT / 'client', 'android')):
            [workflow] = [workflow for stem, _, workflow in self._workflows(root) if stem == name]
            for event in (self.PUSH, self.NEW_COMMIT, self.ASKED):
                tested = [job for job in self._started(workflow, event) for step in workflow['jobs'][job]['steps']
                          if 'protocol/build-android.sh' in step.get('run', '') and _expression(str(step.get('if', 'true')), event)]
                self.assertEqual(len(tested), 1, f'{name} {event}: {tested}')

    def test_the_label_starts_all_checks_once(self):
        asked = {}
        for name, trigger, workflow in self._workflows():
            types = trigger.get('types', ['opened', 'reopened', 'synchronize'])
            # A new commit always reaches the workflow, whose run then takes the place of the last one.
            self.assertIn('synchronize', types, name)
            if 'labeled' not in types:
                continue
            asked[name] = self._started(workflow, self.ASKED)
            self.assertEqual(self._started(workflow, self.OTHER_LABEL), set(), name)
            groups = [_filled(workflow['concurrency']['group'], event)
                      for event in (self.NEW_COMMIT, self.ASKED, self.OTHER_LABEL)]
            self.assertEqual(groups[0], groups[1], name)
            self.assertNotEqual(groups[0], groups[2], name)
            self.assertIs(workflow['concurrency']['cancel-in-progress'], True, name)
            self.assertLessEqual(self._started(workflow, self.PUSH), asked[name] | {'gate', 'trim-cache'}, name)
        self.assertIn('build', asked['nightjar-android'])
        self.assertEqual(set(asked), {'rust-windows', 'developer-tools', 'nightjar-android', 'nightjar-macos', 'nightjar-ios',
                                      'nightjar-windows', 'nightjar-windows-arm64', 'macos-host'})
        self.assertLessEqual({'test', 'lint', 'checks', 'windows', 'installed', 'nvidia'}, asked['rust-windows'])
        self.assertIn('kosmickrisp', asked['nightjar-macos'])
        self.assertEqual(asked['macos-host'], {'package'})

    def test_main_still_runs_every_check(self):
        started = {name: self._started(workflow, self.PUSH) for name, _, workflow in self._workflows()}
        self.assertLessEqual({'gate', 'wincheck', 'linux', 'web-lint', 'linux-package', 'test', 'lint', 'checks',
                              'windows', 'installed', 'nvidia'}, started['rust-windows'])
        self.assertEqual(started['developer-tools'], {'gate', 'checks', 'login', 'linux', 'decky'})
        self.assertEqual(started['nightjar-ios'], {'gate', 'ios-device', 'ios-simulator', 'tvos'})
        self.assertLessEqual({'desktop', 'universal', 'kosmickrisp'}, started['nightjar-macos'])

    def test_host_mac_pushes_replace_only_each_other_and_never_sign(self):
        workflow = yaml.safe_load((ci.ROOT / '.github/workflows/macos-host.yml').read_text(encoding='utf-8'))
        self.assertEqual(workflow[True]['push']['branches'], ['main'])
        for path in ('rust/mac/io/src/lib.rs', 'rust/web/package-lock.json', 'Cargo.toml', 'Cargo.lock',
                     'client/protocol/traverse/src/lib.rs', 'client/protocol/desktop/package-macos.py',
                     'packaging/macos/opus.sh', 'tools/dev.py', '.github/workflows/macos-host.yml',
                     '.github/actions/setup-windows-rust/action.yml'):
            self.assertIn('macos-host', ci.expected('main', [path]), path)
        for path in ('docs/building.md', 'www/src/app.js', 'client/docs/settings.md', 'rust/README.md'):
            self.assertNotIn('macos-host', ci.expected('main', [path]), path)
        self.assertEqual(self._started(workflow, self.PUSH), {'package'})
        group = workflow['concurrency']['group']
        self.assertTrue(workflow['concurrency']['cancel-in-progress'])
        manual = self.PUSH | {'github.event_name': 'workflow_dispatch'}
        self.assertEqual(_filled(group, self.PUSH), _filled(group, self.PUSH | {'github.run_id': '78'}))
        self.assertEqual(len({_filled(group, event) for event in
                              (self.PUSH, manual, manual | {'github.run_id': '78'}, self.ASKED)}), 4)
        package = workflow['jobs']['package']
        self.assertEqual(_filled(package['environment'], self.PUSH), 'macos-host-test')
        for step in package['steps']:
            if 'secrets.' in str(step):
                self.assertEqual(step['if'], 'inputs.release')

    def test_long_jobs_of_pull_requests_share_a_few_runners(self):
        lanes = set()
        for name, _, workflow in self._workflows():
            for job_name, job in workflow['jobs'].items():
                mac = re.search('macos|xcode|matrix.runner', str(job['runs-on'])) if 'runs-on' in job else None
                if 'concurrency' not in job:
                    self.assertFalse(mac, f'{name} {job_name} may take every Mac')
                    continue
                values = {'matrix.shard': 3, 'matrix.runner': 'macos-26'}
                lane = _filled(job['concurrency']['group'], dict(self.NEW_COMMIT, **values))
                lanes.add(lane)
                self.assertRegex(lane, '^pull-request-', f'{name} {job_name}')
                # The next one waits for its turn, and nothing but a pull request ever waits here.
                self.assertEqual(job['concurrency']['queue'], 'max', f'{name} {job_name}')
                self.assertRegex(_filled(job['concurrency']['group'], dict(self.PUSH, **values)), '^77-', f'{name} {job_name}')
        self.assertEqual(lanes, {'pull-request-host', 'pull-request-desktop-test', 'pull-request-desktop-lint',
                                 'pull-request-app-build', 'pull-request-app-lint', 'pull-request-tests-2',
                                 'pull-request-ios', 'pull-request-macos'})

    def test_a_pull_request_of_nightjars_mirror_takes_no_mac_and_builds_no_app(self):
        for name, _, workflow in self._workflows(ci.ROOT / 'client'):
            self.assertNotIn('build', self._started(workflow, self.NEW_COMMIT), name)
            for job_name, job in workflow['jobs'].items():
                self.assertRegex(job['runs-on'], '^ubuntu-', f'{name} {job_name}')
            self.assertIn("github.event_name == 'pull_request' && github.ref", workflow['concurrency']['group'], name)


def _needs(job):
    needs = job.get('needs', [])
    return [needs] if isinstance(needs, str) else needs


class WorkflowDependencies(unittest.TestCase):
    def test_skipped_ancestors_do_not_silently_skip_downstream_jobs(self):
        # A normal dependency (e.g. a PR gate) must pass. A job that uses a
        # status function can instead pass *despite* a skipped dependency.
        # GitHub's implicit success() still sees that skipped ancestor.
        explicit = re.compile(r'\b(?:cancelled|always|failure)\s*\(\s*\)')
        for directory in ('.github/workflows', 'client/.github/workflows'):
            for path in (ci.ROOT / directory).glob('*.yml'):
                jobs = yaml.safe_load(path.read_text(encoding='utf-8'))['jobs']

                def optional_ancestor(name):
                    return any('if' in jobs[parent] or optional_ancestor(parent)
                               for parent in _needs(jobs[name]))

                for name, job in jobs.items():
                    if explicit.search(str(job.get('if', ''))):
                        continue
                    for parent in _needs(job):
                        if explicit.search(str(jobs[parent].get('if', ''))) and optional_ancestor(parent):
                            self.fail(f'{path.name}: {name} needs an explicit status check after {parent}')


class ForkWorkflows(unittest.TestCase):
    def _workflow(self, name, *, client=False):
        root = ci.ROOT / 'client' if client else ci.ROOT
        workflow = yaml.safe_load((root / '.github/workflows' / f'{name}.yml').read_text(encoding='utf-8'))
        return workflow.get('on', workflow.get(True)), workflow['jobs']

    def test_a_fork_pr_checks_shared_code_in_either_repository(self):
        for client, names in ((False, ('rust-windows', 'developer-tools', 'nightjar-android',
                                       'nightjar-windows', 'nightjar-windows-arm64',
                                       'nightjar-webos', 'nightjar-macos', 'nightjar-ios')),
                              (True, ('android',))):
            source = ('' if client else 'client/') + 'protocol/core/src/lib.rs'
            for name in names:
                with self.subTest(workflow=name):
                    events, _ = self._workflow(name, client=client)
                    self.assertNotIn('pull_request_target', events)
                    self.assertIn('pull_request', events)
                    pr = events['pull_request']
                    self.assertTrue(ci.triggers(pr.get('branches'), ['main']))
                    self.assertFalse(ci.triggers(pr.get('branches-ignore', []), ['main']))
                    self.assertTrue(ci.triggers(pr.get('paths'), [source]))
                    self.assertFalse(ci.triggers(pr.get('paths-ignore', []), [source]))

    def test_host_signing_and_publication_require_a_release_run(self):
        events, jobs = self._workflow('rust-windows')
        self.assertEqual(events['push']['tags'], ['v[0-9]*'])
        self.assertIs(events['workflow_dispatch']['inputs']['publish']['default'], False)
        self.assertEqual(jobs['tag']['if'],
                         "startsWith(github.ref, 'refs/tags/') || (inputs.publish && github.ref == 'refs/heads/main')")
        for name in ('certum', 'publish'):
            self.assertIn("needs.tag.result == 'success'", jobs[name]['if'], name)
        signing, _ = self._workflow('signing-check')
        self.assertEqual(set(signing), {'workflow_dispatch'})

    def test_nightjar_pr_builds_debug_and_only_dispatch_can_request_a_prerelease(self):
        events, jobs = self._workflow('android', client=True)
        self.assertEqual(set(events), {'pull_request', 'workflow_dispatch'})
        self.assertEqual(events['workflow_dispatch']['inputs']['prerelease_tag']['default'], '')
        steps = {step.get('name'): step for step in jobs['build']['steps']}
        self.assertEqual(steps['Build single-ABI debug APK']['if'], "github.event_name != 'workflow_dispatch'")
        self.assertEqual(steps['Build debug and release APKs']['if'], "github.event_name == 'workflow_dispatch'")
        self.assertEqual(steps['Publish pre-release']['if'], 'inputs.prerelease_tag')

    def test_nightjar_release_and_signing_take_only_version_tags_or_dispatch(self):
        events, jobs = self._workflow('release', client=True)
        self.assertEqual(set(events), {'push', 'workflow_dispatch'})
        self.assertEqual(events['push'], {'branches': ['main'], 'tags': ['v*']})
        self.assertIn("github.event_name == 'push' && github.ref == 'refs/heads/main'", jobs['preflight']['outputs']['prepare'])
        for job in ['turn', 'sign-windows', 'release']:
            self.assertIn("needs.preflight.outputs.prepare == 'false'", jobs[job]['if'])
        for step in jobs['android']['steps']:
            if 'secrets.' in str(step):
                self.assertRegex(step['if'], "prepare == 'false'|prepared != ''")
        self.assertIs(events['workflow_dispatch']['inputs']['dry_run']['default'], True)
        self.assertEqual(jobs['sign-windows']['env']['SIGN'],
                         "${{ vars.CERTUM_SIGNING == 'true' && (github.ref == 'refs/heads/main' || "
                         "startsWith(github.ref, 'refs/tags/v')) }}")

    def test_mirror_and_apple_jobs_ignore_completed_fork_pr_runs_even_from_a_branch_named_main(self):
        # A completed pull_request run can match the branch filter. Check the original event too.
        events, jobs = self._workflow('nightjar-mirror')
        self.assertEqual(set(events), {'push', 'workflow_dispatch', 'workflow_run'})
        self.assertEqual(events['push']['branches'], ['main'])
        self.assertEqual(events['workflow_run']['branches'], ['main'])
        self.assertEqual(' '.join(jobs['mirror']['if'].split()),
                         "github.event_name != 'workflow_run' || (github.event.workflow_run.event == 'push' && "
                         "github.event.workflow_run.conclusion == 'success')")
        events, jobs = self._workflow('nightjar-apple')
        self.assertEqual(set(events), {'workflow_run'})
        self.assertEqual(events['workflow_run']['branches'], ['main'])
        self.assertEqual(jobs['report']['if'], "github.event.workflow_run.event == 'push'")
        for name, event, by_hand in (('release-build', 'release', set()), ('release-apple', 'apple', {'workflow_dispatch'})):
            events, _ = self._workflow(name, client=True)
            self.assertEqual(set(events), {'repository_dispatch'} | by_hand, name)
            self.assertEqual(events['repository_dispatch']['types'], [event], name)


class NightjarPlayWorkflow(unittest.TestCase):
    def test_release_calls_play_workflow_for_ci_published_non_prereleases(self):
        client_wf = ci.ROOT / 'client' / '.github' / 'workflows'
        play = yaml.safe_load((client_wf / 'play.yml').read_text(encoding='utf-8'))
        release = yaml.safe_load((client_wf / 'release.yml').read_text(encoding='utf-8'))

        # PyYAML 1.1 parses bare `on:` as boolean True.
        play_on = play.get('on') or play.get(True)
        self.assertIn('workflow_call', play_on)
        call_inputs = play_on['workflow_call']['inputs']
        self.assertEqual(set(call_inputs), {'tag', 'check_only', 'track'})
        self.assertTrue(call_inputs['tag']['required'])
        upload_if = play['jobs']['upload']['if']
        self.assertNotIn("github.event_name == 'workflow_call'", upload_if)
        self.assertIn("github.workflow == 'Google Play'", upload_if)
        self.assertIn("!github.event.release.prerelease", upload_if)
        # No beta or other prerelease, whoever asks: the last condition holds for a release, a call and a run by hand.
        self.assertTrue(upload_if.rstrip(' }').endswith("&& !contains(github.event.release.tag_name || inputs.tag, '-')"), upload_if)

        # Production only takes a beta release, by hand.
        self.assertTrue({'promote', 'withdraw_production'} <= set(play_on['workflow_dispatch']['inputs']))
        self.assertTrue(play['jobs']['upload']['env']['TRACK'].endswith("|| 'beta' }}"))
        steps = {step.get('name'): step for step in play['jobs']['upload']['steps']}
        self.assertIn('^(internal|alpha|beta)$', steps['Check auto-upload and service account']['run'])
        self.assertIn("env.NO_UPLOAD != 'true'", steps['Upload to Google Play']['if'])
        self.assertIn('--promote', steps['Promote beta to production']['run'])

        release_job = release['jobs']['release']
        self.assertIn('published', release_job['outputs'])
        play_job = release['jobs']['play']
        self.assertEqual(play_job['uses'], './.github/workflows/play.yml')
        self.assertEqual(play_job['secrets'], 'inherit')
        self.assertEqual(play_job['needs'], ['preflight', 'release'])
        self.assertIn("needs.release.outputs.published == 'true'", play_job['if'])
        self.assertIn("!contains(needs.preflight.outputs.version, '-')", play_job['if'])


class MirrorAndReleaseWorkflows(unittest.TestCase):
    def _apple_retry(self, workflow_path, *, release_build, attempts=4):
        workflow = yaml.safe_load((ci.ROOT / workflow_path).read_text(encoding='utf-8'))
        step, = workflow['jobs']['retry']['steps']
        self.assertEqual(step['shell'], 'python')
        self.assertEqual(workflow['permissions'], {'actions': 'write', 'checks': 'read'})
        if not release_build:
            trigger = (workflow.get('on') or workflow[True])['workflow_run']
            self.assertEqual(trigger, dict(workflows=['Nightjar macOS', 'Nightjar iOS'],
                                           branches=['main'], types=['completed']))
            gate = workflow['jobs']['retry']['if']
            self.assertIn("github.event.workflow_run.event == 'push'", gate)
            self.assertIn("github.event.workflow_run.conclusion == 'failure'", gate)
            self.assertIn("github.event.workflow_run.head_repository.full_name == github.repository", gate)
        run = dict(id=42, workflow_id=99, event='workflow_dispatch' if release_build else 'push',
                   head_branch='main', run_attempt=1, status='completed', path='.github/workflows/release-apple.yml',
                   conclusion='failure', html_url='https://example.org/run', head_commit=dict(message='fix: a thing'))
        mac = dict(id=7, name='desktop-macos-universal', conclusion='cancelled',
                   runner_name='', steps=[], labels=['macos-26'])
        ios = dict(mac, id=8, name='ios', labels=['xcode-27'])
        message = 'The job was not acquired by Runner of type hosted even after multiple attempts'

        def replay(*jobs, annotation=message, stale=False, latest=42, busy=0, **changes):
            event = dict(run, **changes)
            jobs = [*jobs, dict(name='desktop', conclusion='success')]
            responses = {
                'actions/workflows/99/runs?branch=main&event=push&per_page=1': dict(workflow_runs=[dict(id=latest)]),
                'actions/runs/42/jobs?per_page=100': dict(total_count=len(jobs), jobs=jobs),
                'check-runs/7/annotations': [dict(message=annotation)],
                'check-runs/8/annotations': [dict(message=annotation)],
                'actions/runs/42/rerun-failed-jobs': {},
            }

            # The release's retry asks for the run first, and until it has ended.
            states = [dict(event, status='in_progress', conclusion=None)] * busy + [event] * release_build
            states.append(dict(event, run_attempt=event['run_attempt'] + int(stale)))

            def gh(command):
                self.assertEqual(command[:2], ['gh', 'api'])
                path = command[2].removeprefix('repos/test/nightjar/')
                return json.dumps(states.pop(0) if path == 'actions/runs/42' else responses[path])

            with tempfile.TemporaryDirectory() as folder:
                path = pathlib.Path(folder) / 'event.json'
                path.write_text(json.dumps(dict(workflow_run=event)))
                with mock.patch.dict(os.environ, GITHUB_EVENT_PATH=str(path), GITHUB_REPOSITORY='test/nightjar', RUN='42'), \
                     mock.patch.object(subprocess, 'check_output', side_effect=gh) as api, mock.patch('time.sleep'), \
                     contextlib.redirect_stdout(io.StringIO()), contextlib.suppress(SystemExit):
                    exec(step['run'], {})
            return [c.args[0][2:] for c in api.call_args_list if 'POST' in c.args[0]]

        retry = [['repos/test/nightjar/actions/runs/42/rerun-failed-jobs', '--method', 'POST']]
        self.assertEqual(replay(mac, ios), retry)
        self.assertEqual(replay(), [])
        self.assertEqual(replay(mac, run_attempt=attempts - 1), retry)
        self.assertEqual(replay(mac, run_attempt=attempts), [])
        self.assertEqual(replay(mac, stale=True), [])
        self.assertEqual(replay(mac, annotation='Cancelled by user'), [])
        self.assertEqual(replay(mac, dict(ios, conclusion='failure')), [])
        self.assertEqual(replay(dict(mac, runner_name='Mac')), [])
        self.assertEqual(replay(dict(mac, steps=[{}])), [])
        self.assertEqual(replay(dict(mac, labels=['ubuntu-latest'])), [])
        return replay, mac, retry

    def test_retry_only_unassigned_apple_release_jobs(self):
        replay, mac, retry = self._apple_retry('client/.github/workflows/retry-apple-runner.yml', release_build=True, attempts=10)
        self.assertEqual(replay(mac, event='repository_dispatch'), retry)
        self.assertEqual(replay(mac, busy=3), retry)
        self.assertEqual(replay(mac, conclusion='cancelled'), [])
        self.assertEqual(replay(mac, path='.github/workflows/release.yml'), [])
        # What was built is published by then; only the jobs without a Mac run again.
        self.assertEqual(replay(mac, dict(name='publish', conclusion='success')), retry)
        self.assertEqual(replay(mac, dict(name='publish', conclusion='failure', runner_name='x', steps=[{}],
                                          labels=['ubuntu-latest'])), [])

    @unittest.skipUnless(os.name == 'posix' and shutil.which('bash'), 'runs the step with a stand-in for gh')
    def test_a_release_asks_for_its_own_retry_when_it_got_no_mac(self):
        # GitHub sends no workflow_run event for a run that was started with GITHUB_TOKEN, as release.yml
        # starts this one. On 21 and 22 December 2026 such runs lost their Macs and nothing retried them.
        workflows = ci.ROOT / 'client/.github/workflows'
        apple, retry, release = (yaml.safe_load((workflows / f'{name}.yml').read_text(encoding='utf-8'))
                                 for name in ('release-apple', 'retry-apple-runner', 'release'))
        self.assertEqual(release['jobs']['apple']['steps'][0]['env'], {'GH_TOKEN': '${{ github.token }}'})
        triggers = retry.get('on') or retry[True]
        self.assertEqual(list(triggers), ['workflow_dispatch'])
        job = apple['jobs']['retry']
        macs = [name for name, other in apple['jobs'].items() if re.match('macos|xcode', other['runs-on'])]
        self.assertEqual(sorted(job['needs']), sorted(macs))
        self.assertEqual(job['if'], '${{ always() }}')
        self.assertNotRegex(job['runs-on'], 'macos|xcode')
        # GITHUB_TOKEN may start a workflow_dispatch, and nothing else here needs the right to.
        self.assertEqual(job['permissions'], {'actions': 'write'})
        step, = job['steps']
        self.assertEqual(step['env']['RESULTS'], "${{ join(needs.*.result, ' ') }}")

        def asked(results):
            with tempfile.TemporaryDirectory() as tmp:
                gh = pathlib.Path(tmp) / 'gh'
                gh.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$(dirname "$0")/asked"\n', encoding='utf-8')
                gh.chmod(0o755)
                env = dict(os.environ, PATH=f"{tmp}{os.pathsep}{os.environ['PATH']}", RESULTS=results,
                           GITHUB_REPOSITORY='example/nightjar', GITHUB_RUN_ID='42')
                run = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', step['run']], env=env,
                                     capture_output=True, text=True, timeout=30)
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertIn(results, run.stdout)
                file = pathlib.Path(tmp) / 'asked'
                return file.read_text(encoding='utf-8').splitlines() if file.exists() else None

        # "abandoned" is what 8.1.0's run said on 23 December 2026. Whatever else GitHub calls it, the retry
        # looks for itself whether a missing Mac was the cause.
        for unwell in ('abandoned success skipped', 'success success cancelled', 'skipped failure success'):
            command = asked(unwell)
            self.assertEqual(command[:3], ['workflow', 'run', 'retry-apple-runner.yml'], unwell)
            given = dict(value.split('=') for flag, value in zip(command, command[1:]) if flag == '-f')
            self.assertEqual(given, dict.fromkeys(triggers['workflow_dispatch']['inputs'], '42'))
        for well in ('success success success', 'skipped success success', 'skipped skipped skipped'):
            self.assertIsNone(asked(well), well)

    def test_retry_unassigned_apple_jobs_on_latest_main_push(self):
        replay, mac, retry = self._apple_retry('.github/workflows/retry-apple-runner.yml', release_build=False)
        self.assertEqual(replay(dict(mac, name='KosmicKrisp on macos-26'), run_attempt=3), retry)
        self.assertEqual(replay(mac, latest=43), [])
        release = dict(message='release(8.0.3): Rubylight & Nightjar')
        self.assertEqual(replay(mac, latest=43, head_commit=release), retry)
        # The Apple packages wait for a release's run, so it is given more time.
        self.assertEqual(replay(mac, head_commit=release, run_attempt=9), retry)
        self.assertEqual(replay(mac, head_commit=release, run_attempt=10), [])

    def test_only_optional_packages_may_be_missing_and_no_release_waits_for_a_mac(self):
        workflow = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        for name, job in workflow['jobs'].items():
            self.assertNotRegex(json.dumps([job.get('runs-on'), job.get('strategy')]), 'macos|xcode', name)
        steps = workflow['jobs']['release']['steps']
        audit = next(s['run'] for s in steps if s.get('name') == 'Check the release packages')
        script = audit.split("python3 - <<'PY'\n")[1].split('\nPY\n')[0]

        def check(missing='', version='7.9.3'):
            with mock.patch.dict(os.environ, dict(VERSION=version), clear=True), contextlib.redirect_stdout(io.StringIO()), \
                 mock.patch.object(pathlib.Path, 'is_file', lambda p: not (missing and p.name.endswith(missing))), \
                 mock.patch.object(pathlib.Path, 'stat', return_value=mock.Mock(st_size=1)):
                exec(script, {})

        check()
        # No release goes out without the package for LG TVs.
        for version in ('7.9.3', '7.9.3-rc.1'):
            for required in ('_arm.ipk', '_arm-rooted.ipk', 'windows-arm64.zip', 'x86_64.AppImage', 'linux-aarch64.deb', '.aab'):
                with self.assertRaises(SystemExit):
                    check(required, version)
            check('nightjar-decky.zip', version)

    @unittest.skipUnless(os.name == 'posix' and shutil.which('bash'), 'runs the step with a stand-in for gh')
    def test_an_android_prerelease_ships_the_pictures_of_its_smoke_test(self):
        client = ci.ROOT / 'client'
        workflow = yaml.safe_load((client / '.github/workflows/android.yml').read_text(encoding='utf-8'))
        step = next(s for s in workflow['jobs']['build']['steps'] if s.get('name') == 'Publish pre-release')
        smoke = (client / 'scripts/emulator-smoke.py').read_text(encoding='utf-8')
        shots = re.search(r'(?m)^SHOTS = ROOT / "([^"]+)"', smoke)[1]
        with tempfile.TemporaryDirectory() as tmp:
            work = pathlib.Path(tmp)
            # Both builds are tested, and their pictures carry the same names.
            for name in ('home.png', 'release/home.png'):
                (work / shots / name).parent.mkdir(parents=True, exist_ok=True)
                (work / shots / name).write_text(name, encoding='utf-8')
            (work / 'bin').mkdir()
            gh = work / 'bin/gh'
            gh.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > gh.txt\n', encoding='utf-8')
            gh.chmod(0o755)
            env = dict(os.environ, PATH=f"{work / 'bin'}{os.pathsep}{os.environ['PATH']}", TAG='v9.9.9-test.1',
                       NOTES='', GITHUB_REPOSITORY='example/nightjar', GITHUB_SHA='0' * 40)
            run = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', step['run']], cwd=work, env=env,
                                 capture_output=True, text=True, timeout=30)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertIn('smoke-screenshots.zip', (work / 'gh.txt').read_text(encoding='utf-8').splitlines())
            with zipfile.ZipFile(work / 'smoke-screenshots.zip') as pictures:
                packed = sorted(pictures.read(name).decode() for name in pictures.namelist() if name.endswith('.png'))
        self.assertEqual(packed, ['home.png', 'release/home.png'])

    def test_stable_tag_without_release_notes_fails_preflight(self):
        client = ci.ROOT / 'client'
        workflow = yaml.safe_load((client / '.github/workflows/release.yml').read_text(encoding='utf-8'))
        steps = workflow['jobs']['preflight']['steps']
        sparse = steps[0]['with']['sparse-checkout'].split()
        self.assertIn('RELEASE_NOTES.md', sparse)
        self.assertIn('scripts/extract_release_notes.py', sparse)
        step = next(s for s in steps if s.get('name') == 'Check the stable release notes')
        self.assertEqual(step['if'], "${{ !contains(steps.version.outputs.version, '-') }}")
        self.assertEqual(step['env']['PUBLISH'], "${{ github.ref_type == 'tag' && !inputs.dry_run }}")
        script = step['run'].split("python3 - <<'PY'\n")[1].split('\nPY\n')[0]

        def check(notes, publish='true'):
            with tempfile.TemporaryDirectory() as tmp:
                work = pathlib.Path(tmp)
                (work / 'scripts').mkdir()
                shutil.copy(client / 'scripts/extract_release_notes.py', work / 'scripts')
                if notes is not None:
                    (work / 'RELEASE_NOTES.md').write_text(notes, encoding='utf-8')
                env = dict(os.environ, VERSION='7.9.3', PUBLISH=publish)
                return subprocess.run([sys.executable, '-c', script], cwd=work, env=env,
                                      capture_output=True, text=True, timeout=30)

        thanks = '### Thank you!\n\nTo all of you.\n\n'
        for heading in ('## New in 7.9.3', '## 7.9.3'):
            self.assertEqual(check(f'# Notes\n\n{heading}\n\n{thanks}- A fix.\n').returncode, 0, heading)
        for notes in (None, '## New in 7.9.2\n\n- A fix.\n', '## New in 7.9.3\n\n-\n',
                      '## New in 7.9.3-rc.1\n\n- A fix.\n',
                      "## New in 7.9.3\n\n## What's new\n\n-\n\n## Fixes\n", '## New in 7.9.3\n\n<!-- TODO:\nwrite -->\n'):
            tag = check(notes)
            self.assertEqual(tag.returncode, 1, notes)
            self.assertIn('::error::RELEASE_NOTES.md has no text for 7.9.3', tag.stdout)
            dry = check(notes, publish='false')
            self.assertEqual(dry.returncode, 0, dry.stderr)
            self.assertIn('::warning::', dry.stdout)
        # Notes also thank people, and never say what we tested with.
        for text, problem in (('- A fix.', 'no `Thank you!` section'), (f'{thanks}### Fixes\n\n- Measured on a Radeon.', 'what we tested with')):
            tag, dry = (check(f'## New in 7.9.3\n\n{text}\n', publish) for publish in ('true', 'false'))
            self.assertEqual((tag.returncode, dry.returncode), (1, 0), tag.stderr + dry.stderr)
            self.assertRegex(tag.stdout, f'::error::.*{problem}')
            self.assertRegex(dry.stdout, f'::warning::.*{problem}')

    def test_promoted_releases_reach_the_feeds_and_play_despite_skipped_builds(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        jobs = release['jobs']
        for job in ('play', 'pages-repos'):
            # Implicit success() also checks the skipped build ancestors on a promotion.
            gate = jobs[job]['if']
            self.assertIn('!cancelled()', gate)
            self.assertIn("needs.preflight.result == 'success'", gate)
            self.assertIn("needs.release.result == 'success'", gate)
        self.assertIn("needs.release.outputs.published == 'true'", jobs['pages-repos']['env']['PUBLISH_PAGES'])

    def test_feed_refresh_uses_verified_public_files_and_preserves_dry_run(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        inputs = (release.get('on') or release[True])['workflow_dispatch']['inputs']
        self.assertIs(inputs['refresh_repositories']['default'], False)
        self.assertIs(inputs['dry_run']['default'], True)
        jobs = release['jobs']
        self.assertIn('!inputs.refresh_repositories', jobs['preflight']['if'])
        self.assertIn("needs.preflight.result == 'success'", jobs['release']['if'])
        feeds = jobs['pages-repos']
        self.assertIn("github.ref == 'refs/heads/main'", feeds['if'])
        self.assertIn("needs.release.result == 'skipped'", feeds['if'])
        self.assertIn('!inputs.dry_run', feeds['env']['PUBLISH_PAGES'])
        for step in feeds['steps']:
            if step.get('uses', '').startswith('actions/download-artifact@'):
                self.assertIn('!inputs.refresh_repositories', step['if'])
        fetch = next(s['run'] for s in feeds['steps'] if s.get('if') == 'inputs.refresh_repositories')
        self.assertIn('.isDraft == false and .isPrerelease == false', fetch)
        self.assertIn('test "$expected" = "sha256:$actual"', fetch)
        self.assertIn('grep -Fxq "$actual  $name" "$sums"', fetch)

    @unittest.skipUnless(os.name == 'posix' and shutil.which('jq'), 'runs the workflow scripts with bash and jq')
    def test_feed_refresh_skips_only_the_feed_whose_package_is_missing(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        steps = {s.get('name'): s for s in release['jobs']['pages-repos']['steps']}
        fetch = steps['Fetch and verify the latest published packages for a feed refresh']['run']
        publish = steps['Publish webOS and Flatpak repositories to GitHub Pages']['run']
        failing = steps['Fail when a feed was skipped']
        self.assertEqual(release['jobs']['pages-repos']['steps'][-1], failing)
        self.assertEqual(failing['if'], "${{ env.SKIPPED_FEEDS != '' }}")
        self.assertIn('exit 1', failing['run'])
        for name, feed in (('Generate the LG webOS Homebrew Channel repository', 'webOS'),
                           ('Build the Flatpak OSTree repository and .flatpakref', 'Flatpak')):
            self.assertEqual(steps[name]['if'], f"${{{{ !contains(env.SKIPPED_FEEDS, '{feed}') }}}}")
        files = {'webos': 'com.butterpollo.nightjar_9.9.9_arm.ipk', 'x86': 'nightjar-desktop-9.9.9-x86_64.flatpak',
                 'arm': 'nightjar-desktop-9.9.9-aarch64.flatpak',
                 'rooted': 'com.butterpollo.nightjar.root_9.9.9_arm-rooted.ipk'}
        second = 'com.butterpollo.nightjar_9.9.9_arm-webos44.ipk'

        def bash(script, cwd, **env):
            return subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', script], cwd=cwd, capture_output=True, text=True,
                                  timeout=30, env=dict(os.environ, **env))

        def refresh(*missing, damaged='', also=()):
            tmp = tempfile.TemporaryDirectory()
            self.addCleanup(tmp.cleanup)
            root = pathlib.Path(tmp.name)
            assets, work, tool = root / 'assets', root / 'work', root / 'bin'
            for folder in (assets, work, tool):
                folder.mkdir()
            listed, sums = [], ''
            for key, name in [*files.items(), *((name, name) for name in also)]:
                if key in missing:
                    continue
                (assets / name).write_text(name)
                digest = hashlib.sha256(name.encode()).hexdigest()
                listed.append(dict(name=name, state='uploaded', digest=f'sha256:{digest}'))
                sums += f'{digest}  {name}\n'
                if key == damaged:
                    (assets / name).write_text('damaged')
            (assets / 'SHA256SUMS-9.9.9.txt').write_text(sums)
            (root / 'release.json').write_text(
                json.dumps(dict(tagName='v9.9.9', isDraft=False, isPrerelease=False, assets=listed)))
            gh = tool / 'gh'
            gh.write_text(f"""#!/usr/bin/env bash
if [ "$2" = view ]; then cat '{root}/release.json'; exit; fi
dir=.
while [ $# -gt 0 ]; do case $1 in -p) name=$2; shift;; -D) dir=$2; shift;; esac; shift; done
cp "{assets}/$name" "$dir/"
""")
            gh.chmod(0o755)
            env_file = root / 'env'
            env_file.touch()
            run = bash(fetch, work, PATH=f'{tool}:{os.environ["PATH"]}', GITHUB_ENV=str(env_file))
            return run, dict(line.split('=', 1) for line in env_file.read_text().splitlines()), work

        run, env, work = refresh()
        self.assertEqual((run.returncode, env), (0, dict(SKIPPED_FEEDS='', VERSION='9.9.9')), run.stderr)
        self.assertEqual(run.stdout.count('Verified '), 4)
        self.assertEqual({p.name for p in (work / 'webos').iterdir()}, {files['webos'], files['rooted']})
        # A release from before one of these existed refreshes the feeds with what it has.
        for key in ('arm', 'rooted'):
            run, env, work = refresh(key)
            self.assertEqual((run.returncode, env['SKIPPED_FEEDS']), (0, ''), run.stderr)
            self.assertNotIn('::error::', run.stdout)
        self.assertEqual([p.name for p in (work / 'webos').iterdir()], [files['webos']])
        # Until 8.1 there was a second package, for webOS 4: the main one must not get into its feed.
        run, env, work = refresh('rooted', also=[second])
        self.assertEqual((run.returncode, env['SKIPPED_FEEDS']), (0, ''), run.stderr)
        self.assertIn('their feeds stay as that release wrote them', run.stdout)
        self.assertEqual(list((work / 'webos').iterdir()), [])
        run = bash(steps['Generate the LG webOS Homebrew Channel repository']['run'], work, VERSION='9.9.9', REFRESH='true')
        self.assertEqual((run.returncode, (work / 'pages-out').exists()), (0, False), run.stderr)
        for key, feed in (('webos', 'webOS'), ('x86', 'Flatpak')):
            run, env, work = refresh(key)
            self.assertEqual((run.returncode, env['SKIPPED_FEEDS']), (0, feed), run.stderr)
            self.assertIn(f'::error::v9.9.9 has no {files[key]}', run.stdout)
            self.assertEqual(run.stdout.count('Verified '), 3)
        self.assertEqual(refresh('webos', 'x86')[1]['SKIPPED_FEEDS'], 'Flatpak webOS')
        # A wrong file is never treated as a missing one.
        for key in files:
            run, env, work = refresh(damaged=key)
            self.assertNotEqual(run.returncode, 0, key)
            self.assertNotIn('VERSION', env)

        # On gh-pages a skipped feed keeps its old files.
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            identity = dict(GIT_CONFIG_GLOBAL='/dev/null', GIT_CONFIG_SYSTEM='/dev/null', RUNNER_TEMP=str(root), VERSION='9.9.9',
                            GIT_AUTHOR_NAME='t', GIT_AUTHOR_EMAIL='t@t', GIT_COMMITTER_NAME='t', GIT_COMMITTER_EMAIL='t@t')
            setup = bash("""
git init -q --bare origin.git
git init -q -b gh-pages repo; cd repo
mkdir webos webos44 flatpak; echo site > index.html
for f in webos/repo.json webos44/repo.json flatpak/repo; do echo old > $f; done
git add -A; git commit -qm old; git remote add origin ../origin.git; git push -q origin gh-pages
mkdir -p pages-out/flatpak; echo new > pages-out/flatpak/repo
""", root, **identity)
            self.assertEqual(setup.returncode, 0, setup.stderr)
            run = bash(publish, root / 'repo', **identity)
            self.assertEqual(run.returncode, 0, run.stderr)
            show = 'for f in webos/repo.json webos44/repo.json flatpak/repo index.html; do git -C origin.git show gh-pages:$f; done'
            shown = bash(show, root)
            self.assertEqual(shown.stdout.split(), ['old', 'old', 'new', 'site'], shown.stderr)
            # The address TVs with webOS 4 have is published beside the other one.
            bash('mkdir pages-out/webos44; echo new > pages-out/webos44/repo.json', root / 'repo')
            run = bash(publish, root / 'repo', **identity)
            self.assertEqual(run.returncode, 0, run.stderr)
            shown = bash(show, root)
            self.assertEqual(shown.stdout.split(), ['old', 'new', 'new', 'site'], shown.stderr)

    @unittest.skipUnless(os.name == 'posix', 'runs the workflow scripts with bash')
    def test_both_tv_addresses_offer_nightjar_and_nightjar_root(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        steps = {s.get('name'): s for job in ('release', 'pages-repos') for s in release['jobs'][job]['steps']}
        scripts = ci.ROOT / 'client/scripts'
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / 'scripts').symlink_to(scripts)
            env = dict(os.environ, VERSION='9.9.9', GITHUB_REPOSITORY='owner/repo', PAGES_BASE_URL='https://pages.example',
                       REFRESH='false')
            name = 'com.butterpollo.nightjar_9.9.9_arm.ipk'
            rooted = 'com.butterpollo.nightjar.root_9.9.9_arm-rooted.ipk'

            def package(glibc, name=name):
                (root / 'nightjar').write_bytes(b'\x7fELF\0GLIBC_2.4\0GLIBC_' + glibc + b'\0')
                folder = ci.ROOT / 'client/protocol/webos/package'
                subprocess.run([sys.executable, scripts / 'package-webos.py', '--binary', root / 'nightjar', '--version', '9.9.9',
                                '--package-dir', folder, *(['--variant', folder / 'root'] if name == rooted else []),
                                '--out', root / 'webos'], check=True, capture_output=True, timeout=30)
                return hashlib.sha256((root / 'webos' / name).read_bytes()).hexdigest()

            def generate(step='Generate the LG webOS Homebrew Channel repository'):
                return subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', steps[step]['run']], cwd=root, env=env,
                                      capture_output=True, text=True, timeout=30)

            # Without Nightjar Root no release goes out; a feed refresh for an older one offers what it has.
            digests = {name: package(b'2.24')}
            run = generate()
            self.assertNotEqual(run.returncode, 0)
            self.assertIn(f'webos/{rooted} is missing', run.stdout)
            env['REFRESH'] = 'true'
            run = generate()
            self.assertEqual(run.returncode, 0, run.stderr)
            [entry] = json.loads((root / 'pages-out/webos/repo.json').read_text(encoding='utf-8'))['packages']
            self.assertEqual(entry['id'], 'com.butterpollo.nightjar')
            env['REFRESH'] = 'false'

            digests[rooted] = package(b'2.24', rooted)
            run = generate()
            self.assertEqual(run.returncode, 0, run.stderr)
            manifests = {}
            # TVs with webOS 4 have the second address, and it has to go on bringing updates.
            for feed in ('webos', 'webos44'):
                offered = json.loads((root / 'pages-out' / feed / 'repo.json').read_text(encoding='utf-8'))['packages']
                # Homebrew Channel finds an installed app's update by its id, so each keeps to its own file.
                for entry, app, title, file, ending in zip(
                        offered, ('com.butterpollo.nightjar', 'com.butterpollo.nightjar.root'), ('Nightjar', 'Nightjar Root'),
                        (name, rooted), ('', '-root'), strict=True):
                    manifest = json.loads((root / f'pages-out/{feed}/manifest{ending}.json').read_text(encoding='utf-8'))
                    self.assertEqual(entry['manifest'], manifest)
                    self.assertEqual(entry['manifestUrl'], f'https://pages.example/{feed}/manifest{ending}.json')
                    self.assertEqual(entry['iconUri'], f'https://pages.example/{feed}/icon{ending}.png')
                    self.assertTrue((root / f'pages-out/{feed}/icon{ending}.png').is_file())
                    self.assertEqual((entry['id'], entry['title'], manifest['id']), (app, title, app))
                    self.assertEqual(manifest['ipkUrl'], f'https://github.com/owner/repo/releases/download/v9.9.9/{file}')
                    self.assertEqual(manifest['ipkHash']['sha256'], digests[file])
                    manifests[app] = manifest
            # webosbrew's app catalog reads these from the release itself.
            if shutil.which('jq'):
                run = generate('Generate the webOS release manifests')
                self.assertEqual(run.returncode, 0, run.stderr)
                for app, manifest in manifests.items():
                    catalog = json.loads((root / f'webos-meta/{app}.manifest.json').read_text(encoding='utf-8'))
                    self.assertEqual((catalog['id'], catalog['ipkUrl'], catalog['ipkHash']),
                                     (app, manifest['ipkUrl'], manifest['ipkHash']))
            # Every file the feeds point at is there before they go out.
            (root / 'scripts').unlink()
            (root / 'scripts').mkdir()
            for lost in ('repo.json', 'manifest.json', 'icon.png', 'manifest-root.json', 'icon-root.png'):
                (root / 'scripts/gen_webos_repo.py').write_text(
                    'import pathlib, subprocess, sys\n'
                    f'subprocess.run([sys.executable, {str(scripts / "gen_webos_repo.py")!r}, *sys.argv[1:]], check=True)\n'
                    f'pathlib.Path(sys.argv[sys.argv.index("--out-dir") + 1], {lost!r}).unlink()\n', encoding='utf-8')
                shutil.rmtree(root / 'pages-out')
                self.assertNotEqual(generate().returncode, 0, lost)
            shutil.rmtree(root / 'scripts')
            (root / 'scripts').symlink_to(scripts)
            # A package that doesn't start on webOS 4 gets to neither, and a missing one stops the release.
            for file in (rooted, name):
                package(b'2.28', file)
                run = generate()
                self.assertNotEqual(run.returncode, 0)
                self.assertIn('needs glibc 2.28', run.stderr)
                package(b'2.24', file)
            (root / 'webos' / name).unlink()
            self.assertNotEqual(generate().returncode, 0)

    def test_wayland_start_check_reports_without_stopping_a_release(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        steps = release['jobs']['desktop-linux']['steps']
        wayland = [s for s in steps if 'NIGHTJAR_CHECK_WAYLAND=1' in s.get('run', '')]
        self.assertEqual(len(wayland), 1)
        self.assertIs(wayland[0]['continue-on-error'], True)
        self.assertLessEqual(wayland[0]['timeout-minutes'], 10)
        self.assertIn(' weston\n', wayland[0]['run'])
        self.assertIn('::warning::', wayland[0]['run'])
        # weston's dependencies must not hide a missing library from the checks that do stop a release.
        strict = next(s for s in steps if s.get('name') == 'Install, start and remove the packages')
        self.assertNotIn('weston', strict['run'])
        self.assertNotIn('continue-on-error', strict)

    def test_developer_checks_run_the_workflow_scripts_on_linux_without_a_skip(self):
        job = yaml.safe_load((ci.ROOT / '.github/workflows/developer-tools.yml').read_text(encoding='utf-8'))['jobs']['linux']
        self.assertTrue(job['runs-on'].startswith('ubuntu-'))
        script = '\n'.join(s.get('run', '') for s in job['steps'])
        self.assertIn(' ostree', script)
        self.assertIn('unittest -v tools.test_ci', script)
        self.assertIn("if grep -F '... skipped ' tests.log; then", script)

    @unittest.skipUnless(sys.platform == 'linux', 'runs the start check with stand-ins for the X11 and Wayland tools')
    def test_start_check_needs_a_picture_on_wayland_itself(self):
        real_sleep = shutil.which('sleep')
        tools = {
            'sleep': f'[[ $1 == 10 ]] && exec {real_sleep} 0.5; exec {real_sleep} "$1"',
            'Xvfb': f'exec {real_sleep} 60',
            'xwininfo': 'case "$*" in *-tree*) echo \'0x1 "Nightjar"\';; *-id*) echo "  Height: 600";; esac',
            'xprop': 'echo \'WM_CLASS = "nightjar", "io.github.ramazankara.nightjar"\'',
            'weston': f'cd "$XDG_RUNTIME_DIR"; {shlex.quote(sys.executable)} -c \'import socket, sys; '
                      f'socket.socket(socket.AF_UNIX).bind(sys.argv[1])\' "$WAYLAND_DISPLAY"; exec {real_sleep} 60',
            # On X11 it always shows a picture, and says so in its own log too.
            'nightjar': f'''if [[ -z ${{WAYLAND_DISPLAY:-}} ]]; then
  mkdir -p "$NIGHTJAR_CONFIG_DIR/logs"
  echo "nightjar: launch to first frame 5 ms" | tee "$NIGHTJAR_CONFIG_DIR/logs/nightjar.log" >&2
elif [[ -n ${{DISPLAY:-}} ]]; then echo "nightjar: launch to first frame 5 ms (X11 again)" >&2
elif [[ $ON_WAYLAND == exits ]]; then exit 1
elif [[ $ON_WAYLAND == picture ]]; then echo "nightjar: launch to first frame 5 ms" >&2
fi
exec {real_sleep} 10''',
        }
        script = ci.ROOT / 'client/protocol/desktop/packaging/linux/check-start.sh'
        for on_wayland, code, said in (('picture', 0, 'started on headless Wayland'), ('hangs', 1, 'showed no picture'),
                                       ('exits', 1, 'exited within 10 s on headless Wayland')):
            with self.subTest(on_wayland), tempfile.TemporaryDirectory() as tmp:
                root = pathlib.Path(tmp)
                for folder in ('bin', 'run', 'config'):
                    (root / folder).mkdir()
                for name, body in tools.items():
                    (root / 'bin' / name).write_text(f'#!/usr/bin/env bash\n{body}\n')
                    (root / 'bin' / name).chmod(0o755)
                env = {k: v for k, v in os.environ.items() if k not in ('DISPLAY', 'WAYLAND_DISPLAY')}
                env.update(PATH=f'{root / "bin"}:{env["PATH"]}', XDG_RUNTIME_DIR=str(root / 'run'), ON_WAYLAND=on_wayland,
                           NIGHTJAR_CONFIG_DIR=str(root / 'config'), NIGHTJAR_CHECK_WAYLAND='1')
                # A file, not a pipe: a stand-in left behind would keep a pipe open.
                with open(root / 'said', 'w+', encoding='utf-8') as output:
                    run = subprocess.run(['bash', str(script), 'nightjar'], env=env, stdout=output,
                                         stderr=subprocess.STDOUT, timeout=30)
                    output.seek(0)
                    text = output.read()
                self.assertEqual(run.returncode, code, text)
                self.assertIn(said, text)
                self.assertNotIn('X11 again', text)

    @unittest.skipUnless(sys.platform == 'linux' and all(map(shutil.which, ('ostree', 'gpg', 'curl'))),
                         'builds the Flatpak feed with ostree, gpg and curl')
    def test_flatpak_feed_keeps_its_arm_version_when_a_release_has_none(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        build = next(s['run'] for s in release['jobs']['pages-repos']['steps']
                     if s.get('name') == 'Build the Flatpak OSTree repository and .flatpakref')
        build = build[:build.index('python3 scripts/gen_flatpak_repo_meta.py')]  # it wants an https address
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = pathlib.Path(tmp.name)
        (root / 'bin').mkdir()
        (root / 'bin/sudo').write_text('#!/bin/sh\n')
        # Stands in for the two flatpak commands: a bundle here is a text file, its commit holds that file.
        (root / 'bin/flatpak').write_text('''#!/usr/bin/env bash
set -e
command=$1; shift; sign=(); rest=()
for a in "$@"; do case $a in --gpg-*) sign+=("$a");; --*) ;; *) rest+=("$a");; esac; done
repo=${rest[0]}
if [ "$command" = build-import-bundle ]; then
  arch=${rest[1]##*-}; tree=$(mktemp -d "$RUNNER_TEMP/tree.XXXXXXXX"); cp "${rest[1]}" "$tree/app"
  ostree --repo="$repo" commit "${sign[@]}" -b "app/io.github.ramazankara.nightjar/${arch%.flatpak}/stable" "$tree"
else ostree --repo="$repo" summary -u "${sign[@]}"; fi
''')
        for tool in ('sudo', 'flatpak'):
            (root / 'bin' / tool).chmod(0o755)
        home = root / 'key'
        home.mkdir(mode=0o700)
        self.addCleanup(subprocess.run, ['gpgconf', '--homedir', str(home), '--kill', 'all'], capture_output=True)

        def gpg(*args):
            return subprocess.run(['gpg', '--homedir', str(home), '--batch', '--passphrase', '', *args],
                                  capture_output=True, text=True, check=True, timeout=30).stdout

        gpg('--quick-gen-key', 'feed@example.invalid', 'ed25519', 'sign')
        key_id = re.search(r'^fpr:+([0-9A-F]+):', gpg('--with-colons', '--list-keys'), re.M)[1]
        key = subprocess.run(['base64', '-w0'], input=gpg('--armor', '--export-secret-keys', key_id),
                             capture_output=True, text=True, check=True).stdout

        class Quiet(http.server.SimpleHTTPRequestHandler):
            broken = False

            def log_message(self, *args):
                pass

            def do_GET(self):
                if Quiet.broken:
                    self.send_error(403)
                else:
                    super().do_GET()

        def feed(version, published, *arches, refresh=True):
            work = root / version
            (work / 'linux').mkdir(parents=True)
            (work / 'temp').mkdir()
            for arch in arches:
                (work / f'linux/nightjar-desktop-{version}-{arch}.flatpak').write_text(f'{version} {arch}')
            server = http.server.ThreadingHTTPServer(
                ('127.0.0.1', 0), lambda *a: Quiet(*a, directory=str(published)))
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                run = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', build], cwd=work, capture_output=True,
                                     text=True, timeout=60, env=dict(
                                         os.environ, PATH=f'{root / "bin"}:{os.environ["PATH"]}', VERSION=version,
                                         RUNNER_TEMP=str(work / 'temp'), GITHUB_STEP_SUMMARY=str(work / 'summary'),
                                         PAGES_BASE_URL=f'http://127.0.0.1:{server.server_port}',
                                         REFRESH=str(refresh).lower(), FLATPAK_GPG_KEY_B64=key, FLATPAK_GPG_KEY_ID=key_id))
            finally:
                server.shutdown()
                server.server_close()
            apps = {}
            for arch in ('x86_64', 'aarch64'):
                shown = subprocess.run(['ostree', f'--repo={work}/pages-out/flatpak/repo', 'cat',
                                        f'app/io.github.ramazankara.nightjar/{arch}/stable', '/app'],
                                       capture_output=True, text=True)
                apps[arch] = shown.stdout
            return run, apps, work / 'pages-out'

        empty = root / 'empty'
        empty.mkdir()
        run, apps, old = feed('1.0.0', empty, 'x86_64', 'aarch64')
        self.assertEqual((run.returncode, apps), (0, dict(x86_64='1.0.0 x86_64', aarch64='1.0.0 aarch64')), run.stderr)
        run, _, _ = feed('1.5.0', old, 'x86_64', refresh=False)
        self.assertNotEqual(run.returncode, 0)
        run, apps, new = feed('2.0.0', old, 'x86_64')
        self.assertEqual((run.returncode, apps), (0, dict(x86_64='2.0.0 x86_64', aarch64='1.0.0 aarch64')), run.stderr)
        self.assertIn('keeps the aarch64 version', run.stdout)
        self.assertNotIn('published', (new / 'flatpak/repo/config').read_text())
        run, apps, _ = feed('3.0.0', empty, 'x86_64')
        self.assertEqual((run.returncode, apps['aarch64']), (0, ''), run.stderr)
        self.assertIn('no aarch64 version to keep', run.stdout)
        # Any other answer must not cost ARM users the app.
        Quiet.broken = True
        run, _, _ = feed('4.0.0', old, 'x86_64')
        self.assertNotEqual(run.returncode, 0)
        self.assertIn('answered 403', run.stdout)

    def test_mirror_gate_watches_nextest_and_returns_from_function(self):
        mirror = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-mirror.yml').read_text(encoding='utf-8'))
        gate = next(s['run'] for s in mirror['jobs']['mirror']['steps'] if s.get('id') == 'gate')
        android = gate[gate.index('check nightjar-android.yml'):gate.index('check nightjar-webos.yml')]
        # A workflow the gate waits for must also start the mirror when it ends.
        waited = {f'.github/workflows/{name}' for name in re.findall(r'check (nightjar-\w+\.yml)', gate)}
        names = {yaml.safe_load((ci.ROOT / path).read_text(encoding='utf-8'))['name'] for path in waited}
        # Nothing here waits for a Mac. Mac runs report to nightjar from a workflow of their own: in this one's
        # concurrency group a run that has nothing to mirror could replace the waiting one that does.
        apple = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-apple.yml').read_text(encoding='utf-8'))
        macs = {'Nightjar macOS', 'Nightjar iOS'}
        self.assertEqual(names & macs, set())
        self.assertEqual(set(mirror[True]['workflow_run']['workflows']), names)
        self.assertEqual(set(apple[True]['workflow_run']['workflows']), macs)
        self.assertNotIn('concurrency', apple)
        self.assertIn('client_payload[sha]=$HEAD', apple['jobs']['report']['steps'][-1]['run'])
        # A failure is reported as well, so that a release doesn't wait for packages in silence.
        self.assertNotIn('conclusion', apple['jobs']['report']['if'])
        self.assertIn('.config/nextest.toml', android)
        body = gate[gate.index('check()'):gate.index('check nightjar-android.yml')]
        self.assertNotIn('exit 0', body)
        self.assertIn('return 1', body)
        loop_body = body[body.index('run="$status $conclusion"'):body.index('done <')]
        self.assertIn('break', loop_body)

    def test_release_homebrew_token_is_masked_via_git_config_and_signing_script_matches(self):
        release_text = (ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8')
        apple = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release-apple.yml').read_text(encoding='utf-8'))
        tap_run = next(s['run'] for s in apple['jobs']['homebrew']['steps'] if s.get('name') == 'Publish Homebrew Cask to RamazanKara/homebrew-tap')
        self.assertIn('::add-mask::$auth', tap_run)
        self.assertIn('GIT_CONFIG_COUNT=1', tap_run)
        self.assertIn('GIT_CONFIG_KEY_0=', tap_run)
        self.assertIn('GIT_CONFIG_VALUE_0=', tap_run)
        self.assertNotIn('git -c ', tap_run)
        self.assertNotIn(' -c "http.', tap_run)

        sign_ps1 = (ci.ROOT / 'client/scripts/sign-windows-release.ps1').read_text(encoding='utf-8')
        unsigned_marker = 'the desktop and TV packages (Windows installer and zip; '
        self.assertIn(f"$unsigned = '{unsigned_marker}'", sign_ps1)
        self.assertIn(unsigned_marker, release_text)

    def test_nightjar_windows_payload_signing(self):
        client = ci.ROOT / 'client'
        workflow = (client / '.github/workflows/release.yml').read_text(encoding='utf-8')
        signer = (client / 'scripts/sign-windows-release.ps1').read_text(encoding='utf-8')
        steps = yaml.safe_load(workflow)['jobs']['sign-windows']['steps']
        commands = [step.get('run', '') for step in steps]
        policy = next(i for i, cmd in enumerate(commands) if 'test-windows-release-payload.ps1 -From unsigned' in cmd)
        login = next(i for i, cmd in enumerate(commands) if 'certum-login.ps1' in cmd)
        sign = next(i for i, cmd in enumerate(commands) if 'sign-windows-release.ps1' in cmd)
        self.assertLess(policy, login)
        self.assertLess(login, sign)
        self.assertIn('-From unsigned', commands[sign])
        self.assertIn('-Smoke', commands[sign])
        self.assertLess(signer.index('Expand-ReleasePayload $zip $verify'), signer.index('Assert-Signed $path'))
        self.assertLess(signer.index('Assert-Signed $path'), signer.rindex("build-installer.ps1'"))
        for text in (workflow, signer):
            self.assertIn('the bundled Windows DLLs are also signed', text)

    def test_desktop_media_paths_and_dry_run_signing_environment(self):
        release_text = (ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8')
        agents_text = (ci.ROOT / 'client/AGENTS.md').read_text(encoding='utf-8')
        self.assertNotIn('protocol/desktop/ffmpeg-decode-only.sh', release_text)
        self.assertIn('protocol/desktop-media/ffmpeg-decode-only.sh', release_text)
        self.assertNotIn('protocol/desktop/src/metal/generate.py', agents_text)
        self.assertIn('protocol/desktop-media/src/metal/generate.py', agents_text)
        release = yaml.safe_load(release_text)
        sign_win = release['jobs']['sign-windows']
        self.assertIn("refs/heads/main", sign_win['environment'])
        self.assertIn("refs/tags/v", sign_win['environment'])
        self.assertIn("refs/heads/main", sign_win['env']['SIGN'])

    def test_apple_tv_artifacts_are_verified_in_both_read_only_workflows(self):
        for path, root in (('.github/workflows/nightjar-ios.yml', 'client/protocol'),
                           ('client/.github/workflows/ios.yml', 'protocol')):
            workflow = yaml.safe_load((ci.ROOT / path).read_text(encoding='utf-8'))
            self.assertEqual(workflow['permissions'], {'contents': 'read'})
            jobs = workflow['jobs']
            self.assertTrue({'ios-device', 'ios-simulator', 'tvos'} <= jobs.keys())
            tv = jobs['tvos']
            self.assertNotIn('environment', tv)
            self.assertNotIn('secrets.', str(tv))
            self.assertEqual(tv['defaults']['run']['working-directory'], root)
            self.assertRegex(tv['env']['NIGHTJAR_TVOS_TOOLCHAIN'], r'^nightly-\d{4}-\d{2}-\d{2}$')
            steps = tv['steps']
            self.assertFalse(steps[0]['with']['persist-credentials'])
            upload = next(i for i, step in enumerate(steps) if step.get('uses', '').startswith('actions/upload-artifact@'))
            runs = '\n'.join(step.get('run', '') for step in steps[:upload])
            self.assertIn('--component rust-src', runs)
            self.assertLess(runs.index('package-ios.py --tvos --ipa'), runs.index('verify_ios_bundle.py --platform tvos'))
            self.assertEqual(steps[upload]['with']['path'], f'{root}/target/aarch64-apple-tvos/release/Nightjar-*-tvos-arm64.ipa')
            self.assertEqual(steps[upload]['with']['if-no-files-found'], 'error')
            for step in steps:
                if step.get('uses', '').startswith('actions/cache/'):
                    self.assertIn('ios-native/appletvos-*/prefix', step['with']['path'])
                if step.get('uses', '').startswith('actions/cache/save@'):
                    self.assertIn("github.ref == 'refs/heads/main'", step['if'])

    def test_ios_jobs_use_xcode_27_and_keep_ios_16_deployment_target(self):
        for path in ('.github/workflows/nightjar-ios.yml', 'client/.github/workflows/ios.yml'):
            workflow = yaml.safe_load((ci.ROOT / path).read_text(encoding='utf-8'))
            for name in ('ios-device', 'ios-simulator', 'tvos'):
                job = workflow['jobs'][name]
                self.assertEqual(job['runs-on'], 'xcode-27', f'{path}: {name}')
                if name != 'tvos':
                    self.assertEqual(job['env']['IPHONEOS_DEPLOYMENT_TARGET'], '16.0', f'{path}: {name}')
                    self.assertIn('xcode-27', job['name'], f'{path}: {name}')
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release-apple.yml').read_text(encoding='utf-8'))
        ios_job = release['jobs']['ios']
        self.assertEqual(ios_job['runs-on'], 'xcode-27')
        self.assertEqual(ios_job['env']['IPHONEOS_DEPLOYMENT_TARGET'], '16.0')

    def test_ios_simulator_steps_use_shared_scripts_and_boot_after_build(self):
        scripts_dir = ci.ROOT / 'client' / 'scripts'
        boot_script = scripts_dir / 'ios-simulator-boot.sh'
        verify_script = scripts_dir / 'ios-simulator-verify.sh'
        bash = shutil.which('bash')
        if os.name == 'nt':
            git_bash = pathlib.Path(os.environ.get('ProgramFiles', r'C:\Program Files')) / 'Git/bin/bash.exe'
            bash = str(git_bash) if git_bash.is_file() else None
        for script in (boot_script, verify_script):
            self.assertTrue(script.is_file(), f'missing {script}')
            if os.name != 'nt':
                self.assertTrue(script.stat().st_mode & 0o111, f'{script} must be executable')
            raw = script.read_bytes()
            self.assertNotIn(b'\r', raw, f'{script} must use LF line endings')
            text = raw.decode('utf-8')
            self.assertTrue(text.startswith('#!/usr/bin/env bash\n'), script)
            self.assertIn('\nset -euo pipefail\n', text, script)
            self.assertNotIn('client/', text, f'{script} must stay mirror-independent')
            if bash:
                res = subprocess.run([bash, '-n', str(script)], capture_output=True, text=True, timeout=15)
                self.assertEqual(res.returncode, 0, f'{script}: {res.stderr}')

        boot_text = boot_script.read_text(encoding='utf-8')
        self.assertIn('echo "SIM_UDID=$udid" >> "$GITHUB_ENV"', boot_text)
        self.assertIn('xcrun simctl boot "$udid" || true', boot_text)
        verify_text = verify_script.read_text(encoding='utf-8')
        self.assertIn('udid="$SIM_UDID"', verify_text)
        self.assertIn('target/$SIM_TRIPLE/debug/Nightjar.app', verify_text)
        self.assertIn('io.github.ramazankara.nightjar.ios', verify_text)
        self.assertIn('$RUNNER_TEMP/ios-artifacts/ios-simulator-launch.png', verify_text)
        # iOS has to load the widget from its extension, or the run fails before the screenshot.
        self.assertIn('widget=io.github.ramazankara.nightjar.ios.widget\n', verify_text)
        self.assertIn('CONTAINS \\"$widget] Found:\\" AND eventMessage CONTAINS \\"NightjarQuickPlay\\"', verify_text)
        refusal = verify_text.split('if [ "$found" -ne 1 ]; then\n', 1)[1].split('\nfi\n', 1)[0]
        self.assertTrue(refusal.endswith('\n  exit 1'), refusal)
        self.assertLess(verify_text.index('if [ "$found" -ne 1 ]'), verify_text.index('ios-simulator-launch.png'))

        for wf_path, workdir in (('.github/workflows/nightjar-ios.yml', 'client/protocol'),
                                 ('client/.github/workflows/ios.yml', 'protocol')):
            workflow = yaml.safe_load((ci.ROOT / wf_path).read_text(encoding='utf-8'))
            sim_job = workflow['jobs']['ios-simulator']
            self.assertEqual(sim_job['defaults']['run']['working-directory'], workdir, wf_path)
            steps = sim_job['steps']
            boot_idx, boot_step = next((i, s) for i, s in enumerate(steps)
                                       if s.get('name') == 'Select and start booting iOS Simulator')
            build_idx = next(i for i, s in enumerate(steps)
                             if s.get('name') == 'Build and verify simulator .app')
            verify_idx, verify_step = next((i, s) for i, s in enumerate(steps)
                                           if s.get('name') == 'Smoke-test Nightjar.app on a booted iOS Simulator')
            # Boot after compiling so iOS 27 Simulator does not starve rustc on 3-core/7 GB runners.
            self.assertLess(build_idx, boot_idx, wf_path)
            self.assertLess(boot_idx, verify_idx, wf_path)
            self.assertEqual(boot_step['run'].strip(), 'bash ../scripts/ios-simulator-boot.sh', wf_path)
            self.assertEqual(verify_step['run'].strip(), 'bash ../scripts/ios-simulator-verify.sh', wf_path)
            resolved = ((ci.ROOT / wf_path).parents[2] if wf_path.startswith('client/') else ci.ROOT) / workdir
            self.assertEqual((resolved / '../scripts/ios-simulator-boot.sh').resolve(), boot_script.resolve(), wf_path)
            self.assertEqual((resolved / '../scripts/ios-simulator-verify.sh').resolve(), verify_script.resolve(), wf_path)

    def test_nightjar_promotions_use_only_checked_downloads(self):
        client = ci.ROOT / 'client/.github'
        release = yaml.safe_load((client / 'workflows/release.yml').read_text(encoding='utf-8'))['jobs']
        for name in ('desktop-linux', 'desktop-windows', 'webos', 'android'):
            steps = release[name]['steps']
            [restore] = [s for s in steps if s.get('uses', '').startswith('actions/cache/restore@')]
            self.assertEqual(restore['with']['path'], '.network-downloads')
            self.assertIn('go.sum', restore['with']['key'])
            self.assertIn('GOPROXY=', str(steps))
            self.assertNotIn('actions/cache@', str(steps))
            self.assertNotIn('Swatinem/rust-cache', str(steps))
        steps = release['android']['steps']
        [save] = [s for s in steps if s.get('uses', '').startswith('actions/cache/save@')]
        self.assertIn("github.ref == 'refs/heads/main'", save['if'])
        self.assertIn('go mod verify', steps[steps.index(save) - 1]['run'])
        [win] = [s for s in release['desktop-windows']['steps'] if s.get('uses') == './.github/actions/windows-libraries']
        self.assertEqual(win['with']['cache-binaries'], 'false')
        action = yaml.safe_load((client / 'actions/windows-libraries/action.yml').read_text(encoding='utf-8'))
        for step in action['runs']['steps']:
            if step.get('uses', '').startswith('actions/cache/'):
                self.assertIn("inputs.cache-binaries == 'true'", step['if'])
                if '/save@' in step['uses']:
                    self.assertIn("github.ref == 'refs/heads/main'", step['if'])

    def test_mirror_retires_old_target_caches_only_from_its_own_main(self):
        import runpy
        client = ci.ROOT / 'client/.github'
        flow = yaml.safe_load((client / 'workflows/trim-caches.yml').read_text(encoding='utf-8'))
        job = flow['jobs']['trim']
        self.assertIn('github.event.workflow_run.head_repository.id == github.event.repository.id', job['if'])
        self.assertEqual(job['steps'][0]['with']['ref'], 'main')
        trim = runpy.run_path(str(client / 'scripts/trim_caches.py'))
        old = dict(key='desktop-linux-x86_64-os-rustabcdef', created_at='1', size_in_bytes=1000, ref='refs/heads/main')
        new = dict(old, key='nightjar-go-1.27.5-abcdef')
        self.assertEqual([x for x, _ in trim['superfluous']([old, new], {old['ref']})], [old])

    def test_promotable_windows_builds_never_restore_compiled_inputs(self):
        steps = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))['jobs']['windows']['steps']
        restores = [s for s in steps if s.get('uses', '').startswith(('actions/cache/restore@', 'Swatinem/rust-cache@'))]
        self.assertEqual(len(restores), 4)
        for step in restores:
            self.assertEqual(step['with']['lookup-only'], "${{ github.ref == 'refs/heads/main' || inputs.beta != '' || github.ref_type == 'tag' || inputs.publish }}")

    def test_windows_dependency_caches_and_validation_only_codegen(self):
        jobs = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))['jobs']
        for name in ('test-build', 'lint', 'windows'):
            steps = jobs[name]['steps']
            for cache in (('sdk-cache', 'iddcx-cache') if name == 'windows' else ('sdk-cache',)):
                restore = next(s for s in steps if s.get('id') == cache)
                save = next(s for s in steps if f'steps.{cache}.outputs.cache-primary-key' in s.get('with', {}).get('key', ''))
                self.assertEqual(save['with']['path'], restore['with']['path'], name)
                self.assertIn("github.ref == 'refs/heads/main'", save['if'])
                if name == 'windows':
                    for step in (restore, save):
                        self.assertIn("SIGNPATH_ENABLED != 'true'", step['if'])
                if cache == 'sdk-cache':
                    self.assertEqual(restore['with']['path'].splitlines(), [
                        f'~/AppData/Local/ButterpolloRust/sdk/{prefix}' for prefix in ('pyrowave-a32b05e0', 'ffmpeg-8.1.3')
                    ])
        steps = jobs['windows']['steps']
        rust = next(s['with'] for s in steps if s.get('uses', '').startswith('Swatinem/rust-cache@'))
        for driver in ('vdisplay', 'vgamepad'):
            self.assertIn(f'rust/drivers/rubylight-{driver} -> target', rust['workspaces'])
        self.assertIn('fetch-iddcx.ps1', rust['key'])
        self.assertNotIn('rust/service', rust['workspaces'])
        package = next(s for s in steps if s.get('name') == 'Build and package Rust')
        self.assertIn("-ValidationBuild:($env:VALIDATION_ONLY -eq 'true')", package['run'])
        self.assertEqual(package['env']['VALIDATION_ONLY'],
                         "${{ github.event_name == 'pull_request' || startsWith(github.ref, 'refs/heads/wip/') || "
                         "(github.event_name == 'workflow_dispatch' && !inputs.publish && "
                         "github.ref_type != 'tag' && github.ref != 'refs/heads/main') }}")
        self.assertNotIn('CARGO_PROFILE_RELEASE_CODEGEN_UNITS', jobs['windows']['env'])
        # A profile-wide or "*" override also changes build scripts and proc macros, and then every cached
        # dependency is compiled again; only this repository's packages may be named.
        build = (ci.ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        self.assertEqual(re.findall(r'profile\.release\.[^\s\'"]*codegen-units=\d+', build),
                         ['profile.release.package.$($own.name).codegen-units=16'])

    def test_a_mac_run_by_hand_tests_an_intel_mac_too(self):
        for path in ('.github/workflows/nightjar-macos.yml', 'client/.github/workflows/macos.yml'):
            mac = yaml.safe_load((ci.ROOT / path).read_text(encoding='utf-8'))
            self.assertIs(mac.get('on', mac.get(True))['workflow_dispatch']['inputs']['include_intel']['default'], True, path)
            runner = mac['jobs']['desktop']['strategy']['matrix']['runner']
            self.assertRegex(runner, r"inputs\.include_intel\)? && '\[\"macos-26\",\"macos-15-intel\"\]'", path)

    def test_macos_universal_runs_in_parallel_and_uses_distinct_media_caches(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release-apple.yml').read_text(encoding='utf-8'))
        release_caches = [s['with'] for s in release['jobs']['mac']['steps']
                          if s.get('with', {}).get('key', '').startswith('macos-media-')]
        for path in ('.github/workflows/nightjar-macos.yml', 'client/.github/workflows/macos.yml'):
            jobs = yaml.safe_load((ci.ROOT / path).read_text(encoding='utf-8'))['jobs']
            universal = jobs['universal']
            self.assertNotIn('desktop', universal.get('needs', ''))
            self.assertEqual(universal['env']['MEDIA_ARCH'], 'x86_64')
            desktop = '\n'.join(s.get('run', '') for s in jobs['desktop']['steps'])
            self.assertNotIn('--pyrowave-metal', desktop)
            runs = '\n'.join(s.get('run', '') for s in universal['steps'])
            # The plain bundle is built once per architecture: for Apple silicon here, where its dependencies
            # are compiled anyway, for Intel in the job on an Intel Mac. Last, as it replaces the Metal bundle.
            plain = [s for s in jobs['desktop']['steps'] if 'package-macos.py --debug\n' in s.get('run', '')]
            self.assertEqual([s['if'] for s in plain], ["matrix.runner != 'macos-26'"], path)
            self.assertLess(runs.index('package-macos-universal.py'), runs.index('package-macos.py --debug\n'), path)
            self.assertIn('verify_macos_bundle.py target/debug/Nightjar.app', runs[runs.index('package-macos.py --debug\n'):], path)
            prefix = 'macos-media-' if path.startswith('client/') else 'macos-media-v2-'
            if not path.startswith('client/'):
                steps = jobs['desktop']['steps']
                save = next(i for i, step in enumerate(steps) if 'cache/save@' in step.get('uses', ''))
                self.assertIn('.complete', steps[save - 1]['run'])
                self.assertIn('macos-deps.sh', steps[save - 2]['run'])
                self.assertIn('steps.arm64-regular-cache.outputs.cache-primary-key', str(universal['steps']))
            shared = next(s['with']['key'] for s in universal['steps']
                          if s.get('with', {}).get('key', '').startswith(prefix + 'arm64-regular-'))
            own = next(s['with']['key'] for s in jobs['desktop']['steps'] if s.get('id') == 'media-cache')
            self.assertEqual(shared, own.replace('${{ env.MEDIA_ARCH }}', 'arm64'), path)
            for check in ('--debug --pyrowave-metal', 'pyrowave_mode::tests', '--arch x86_64 --zip',
                          'package-macos-universal.py', '--arch universal --pyrowave-metal'):
                self.assertIn(check, runs, path)
            for cache_id, variant in (('metal-cache', 'arm64-metal'), ('media-cache', 'x86_64-regular')):
                restore = next(s['with'] for s in universal['steps'] if s.get('id') == cache_id)
                cache = {k: v.replace('${{ env.MEDIA_ARCH }}', universal['env']['MEDIA_ARCH']).replace('client/', '')
                         for k, v in restore.items()}
                self.assertIn(variant, cache['key'])
                self.assertIn('metal-command-queue.patch', cache['key'])
                for metal_input in ('metal-gpu-textures.patch', 'pyrowave-sdk.pin'):
                    self.assertEqual(metal_input in cache['key'], cache_id == 'metal-cache')
                cache['key'] = cache['key'].replace(prefix, 'macos-media-')
                if not path.startswith('client/'):
                    # The root workflow uses exact local paths. The mirror keeps
                    # the glob version expected by release-apple for the same key.
                    output = 'arm-prefixes.outputs.metal' if cache_id == 'metal-cache' else 'media-paths.outputs.regular'
                    self.assertEqual(cache['path'], '${{ steps.' + output + ' }}')
                    cache['path'] = 'protocol/target/macos-native/' + variant.split('-')[0] + '-*/prefix'
                self.assertIn(cache, release_caches)

    def test_native_builds_stay_out_of_rust_target_caches(self):
        for workflow in ('nightjar-macos', 'nightjar-ios', 'nightjar-webos', 'macos', 'ios'):
            root = ci.ROOT if workflow.startswith('nightjar-') else ci.ROOT / 'client'
            jobs = yaml.safe_load((root / f'.github/workflows/{workflow}.yml').read_text(encoding='utf-8'))['jobs']
            for name, job in jobs.items():
                steps = job.get('steps', [])
                for index, step in enumerate(steps):
                    if not step.get('uses', '').startswith('Swatinem/rust-cache@') or not step['with'].get('cache-targets', True):
                        continue
                    with self.subTest(workflow=workflow, job=name):
                        clean = steps[index + 1]
                        folder = {'macos': 'macos-native', 'ios': 'ios-native', 'webos': 'webos-deps'}[workflow.split('-')[-1]]
                        self.assertIn('target/' + folder, clean['run'])
                        self.assertIn('rm -rf ', clean['run'])
                        self.assertNotIn('if', clean)
                        self.assertEqual(steps[-1], clean)
                        self.assertFalse(any('cache/restore@' in s.get('uses', '') for s in steps[:index]))
                        if name == 'kosmickrisp':
                            self.assertIn('target/macos-vulkan', clean['run'])
                        if workflow == 'nightjar-macos':
                            self.assertNotIn('macos-native/arm64-*', str(steps))
                            for restore in (s for s in steps if s.get('id') in ('media-cache', 'metal-cache', 'arm64-regular-cache')):
                                key = '${{ steps.' + restore['id'] + '.outputs.cache-primary-key }}'
                                [save] = [s for s in steps if s.get('with', {}).get('key') == key]
                                self.assertEqual(save['with']['path'], restore['with']['path'])
                                self.assertNotIn('*', save['with']['path'])

    @unittest.skipUnless(os.name == 'posix' and shutil.which('shasum'), 'runs the macOS prefix selector')
    def test_macos_media_selection_ignores_stale_rust_cache_folders(self):
        workflow = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-macos.yml').read_text(encoding='utf-8'))
        steps = workflow['jobs']['universal']['steps']
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            for folder in ('desktop-media', 'vendor'):
                (root / folder).symlink_to(ci.ROOT / 'client/protocol' / folder, target_is_directory=True)
            out = root / 'outputs'
            env = dict(os.environ, GITHUB_OUTPUT=str(out), MEDIA_ARCH='x86_64')
            def run(step, **extra):
                return subprocess.run(['bash', '-e', '-c', step['run']], cwd=root,
                                      env={**env, **extra}, check=True, capture_output=True, text=True)
            native = root / 'target/macos-native'
            for stale in ('arm64-old', 'arm64-obsolete'):
                (native / stale / 'prefix').mkdir(parents=True)
            (root / 'target/debug').mkdir()
            self.assertIn('arm64-old', run(steps[-1]).stdout)
            self.assertFalse(native.exists())
            self.assertTrue((root / 'target/debug').is_dir())
            run(next(s for s in steps if s.get('id') == 'media-paths'))
            run(next(s for s in steps if s.get('id') == 'arm-prefixes'))
            intel, metal, plain = [pathlib.Path(line.split('=', 1)[1]) for line in out.read_text().splitlines()]
            self.assertEqual(len({intel, metal, plain}), 3)
            self.assertFalse(native.exists())
            for prefix in (intel, metal, plain):
                (prefix / 'lib').mkdir(parents=True)
                (prefix / '.complete').touch()
                (prefix / 'lib/libavcodec.dylib').write_bytes(b'codec')
            (metal / 'lib/libpyrowave-metal.a').write_bytes(b'metal')
            check = next(s for s in steps if s.get('name') == 'Check the regular prefix before caching it')
            run(check)
            run(check, MEDIA_ARCH='arm64')
            (plain / '.complete').unlink()
            with self.assertRaises(subprocess.CalledProcessError):
                run(check, MEDIA_ARCH='arm64')

    def test_nightjar_validation_profiles_leave_shipping_codegen_alone(self):
        mac = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-macos.yml').read_text(encoding='utf-8'))
        self.assertEqual(mac['jobs']['kosmickrisp']['env']['CARGO_PROFILE_RELEASE_CODEGEN_UNITS'], '16')
        for path in ('.github/workflows/nightjar-ios.yml', 'client/.github/workflows/ios.yml'):
            jobs = yaml.safe_load((ci.ROOT / path).read_text(encoding='utf-8'))['jobs']
            for name in ('ios-device', 'tvos'):
                self.assertEqual(jobs[name]['env']['CARGO_PROFILE_RELEASE_CODEGEN_UNITS'], '16', path)
        release = (ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8')
        release += (ci.ROOT / 'client/.github/workflows/release-apple.yml').read_text(encoding='utf-8')
        self.assertNotIn('CARGO_PROFILE_RELEASE_CODEGEN_UNITS', release)
        self.assertNotIn('android-ci', release)
        profiles = tomllib.loads((ci.ROOT / 'client/protocol/Cargo.toml').read_text(encoding='utf-8'))['profile']
        self.assertEqual(profiles['dev']['package']['rav1d']['opt-level'], 3)
        self.assertEqual(profiles['android-ci']['codegen-units'], 16)
        self.assertEqual(profiles['release']['codegen-units'], 1)

    def test_apple_packages_follow_into_the_published_release(self):
        apple = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release-apple.yml').read_text(encoding='utf-8'))
        jobs = apple['jobs']
        # Three Macs at most, each only for what the release lacks, and the app always comes from the tag.
        macs = {name: job for name, job in jobs.items() if re.match('macos|xcode', job['runs-on'])}
        self.assertEqual({name: job['runs-on'] for name, job in macs.items()},
                         dict(mac='macos-26', ios='xcode-27', tvos='xcode-27'))
        for name, job in macs.items():
            self.assertIn(f"needs.plan.outputs.{name} == 'true'", job['if'])
            self.assertEqual(job['permissions'], {'contents': 'read'})
            checkout = next(s for s in job['steps'] if s.get('uses', '').startswith('actions/checkout@'))
            self.assertEqual(checkout['with']['ref'], '${{ needs.plan.outputs.ref }}')
            upload = next(s for s in job['steps'] if s.get('uses', '').startswith('actions/upload-artifact@'))
            self.assertEqual(upload['with']['name'], f'{name}-release')
        runs = {name: '\n'.join(s.get('run', '') for s in job['steps']) for name, job in jobs.items()}
        for command in ('package-macos.py --arch arm64 --zip --pyrowave-metal', '--inspect-only',
                        'verify_macos_bundle.py --arch universal --pyrowave-metal'):
            self.assertIn(command, runs['mac'])
        self.assertLess(runs['ios'].index('package-ios.py --ipa'),
                        runs['ios'].index('verify_ios_bundle.py --platform device --arch arm64'))
        self.assertLess(runs['tvos'].index('package-ios.py --tvos --ipa'),
                        runs['tvos'].index('verify_ios_bundle.py --platform tvos'))
        ci_tv = yaml.safe_load((ci.ROOT / 'client/.github/workflows/ios.yml').read_text(encoding='utf-8'))['jobs']['tvos']
        for key in ('TVOS_DEPLOYMENT_TARGET', 'NIGHTJAR_TVOS_TOOLCHAIN'):
            self.assertEqual(jobs['tvos']['env'][key], ci_tv['env'][key])
        # One failed package doesn't hold back the others; the iPhone gets the scarce runner first.
        self.assertEqual(jobs['tvos']['needs'], ['plan', 'ios'])
        self.assertIn("(needs.ios.result == 'success' || needs.ios.result == 'skipped')", jobs['tvos']['if'])
        self.assertIn("needs.plan.outputs.repair == 'true'", jobs['publish']['if'])
        self.assertEqual(jobs['publish']['needs'], ['plan', 'mac', 'ios', 'tvos'])
        for name in macs:
            self.assertIn(f"needs.{name}.result == 'success'", jobs['publish']['if'])
        self.assertIn('!cancelled()', jobs['publish']['if'])
        source = next(s for s in jobs['publish']['steps'] if 'gen_ios_source.py' in s.get('run', ''))
        self.assertIn("!contains(env.VERSION, '-')", source['if'])
        self.assertNotIn('tvos', source['run'])
        # A run for other code cannot push out the one a release waits for, and only one publishes at a time.
        self.assertIn('inputs.tag || github.event.client_payload.sha', apple['concurrency']['group'])
        self.assertIn('needs.plan.outputs.tag', jobs['publish']['concurrency']['group'])
        # Homebrew offers a version only once its disk image is published.
        self.assertEqual(jobs['homebrew']['needs'], ['plan', 'publish'])
        self.assertIn('gh release download "$TAG" -p "$dmg"', runs['homebrew'])

        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        start = release['jobs']['apple']
        self.assertEqual(start['needs'], ['preflight', 'release'])
        self.assertIn("(!contains(needs.preflight.outputs.version, '-') || contains(needs.preflight.outputs.version, '-beta.'))", start['if'])
        self.assertIn('gh workflow run release-apple.yml', start['steps'][0]['run'])
        self.assertIn('-f wait_for_tests=true', start['steps'][0]['run'])
        publish = next(s['run'] for s in release['jobs']['release']['steps'] if s.get('id') == 'publish')
        # A beta's page says as well that they follow; only a full release carries AltStore's source over.
        says, full = publish.index('apple_release.py body'), publish.index('# AltStore reads')
        self.assertNotIn('if [[ $VERSION != *-* ]]', publish[publish.index('--out release-notes.md'):says])
        self.assertLess(says, full)
        self.assertLess(publish.index('gh release download --pattern nightjar-source.json'), publish.index('gh release create'))

    @unittest.skipUnless(os.name == 'posix' and shutil.which('bash') and shutil.which('jq'), 'runs the step with a stand-in for gh')
    def test_betas_get_apple_packages_beside_a_release(self):
        apple = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release-apple.yml').read_text(encoding='utf-8'))
        script = (ci.ROOT / 'client/scripts/apple_release.py').read_text(encoding='utf-8')
        # The script finds a beta's earlier runs by this name.
        self.assertIn("format('Apple packages for {0}', inputs.tag)", apple['run-name'])
        self.assertIn('f"Apple packages for {tag}"', script)
        # One beta at a time, the newest waits, and nothing is cancelled while it builds or publishes.
        self.assertIn("contains(inputs.tag, '-beta.') && 'beta' || inputs.tag", apple['concurrency']['group'])
        self.assertIs(apple['concurrency']['cancel-in-progress'], False)
        self.assertEqual(apple['jobs']['plan']['permissions'], {'contents': 'write', 'actions': 'read'})
        # Each Mac test that ends starts the newest beta's run, and no release waits for that.
        job = apple['jobs']['beta']
        self.assertEqual(job['if'], "github.event_name == 'repository_dispatch'")
        self.assertEqual(job['permissions'], {'contents': 'read', 'actions': 'write'})
        for name, other in apple['jobs'].items():
            self.assertNotIn('beta', other.get('needs', []), name)

        def started(*tags):
            with tempfile.TemporaryDirectory() as tmp:
                gh = pathlib.Path(tmp) / 'gh'
                gh.write_text('#!/bin/bash\nif [ "$1" = release ]; then echo "$RELEASES" | jq -r "${@: -1}"; else echo "$@"; fi\n', encoding='utf-8')
                gh.chmod(0o755)
                env = dict(os.environ, PATH=f"{tmp}{os.pathsep}{os.environ['PATH']}", RELEASES=json.dumps([dict(tagName=tag) for tag in tags]))
                return subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', job['steps'][0]['run']], env=env,
                                      capture_output=True, text=True, timeout=30, check=True).stdout.strip()

        self.assertEqual(started('v8.3.2-beta.2', 'v8.3.2-beta.1', 'v8.3.1-rc.70', 'v8.3.0'),
                         'workflow run release-apple.yml --ref main -f tag=v8.3.2-beta.2 -f wait_for_tests=true')
        self.assertEqual(started('v8.3.0', 'v8.2.1'), '')

    def test_main_takes_over_what_a_branch_already_tested(self):
        for name in ('android', 'ios', 'macos', 'webos', 'windows'):
            workflow = yaml.safe_load((ci.ROOT / f'.github/workflows/nightjar-{name}.yml').read_text(encoding='utf-8'))
            self.assertIn('schedule', workflow[True], name)
            # The weekly run never cancels a push's, nor does a newer push the Mac tests of a release.
            self.assertIn("github.event_name == 'schedule' && '-weekly'", workflow['concurrency']['group'], name)
            self.assertEqual("'release(') && github.sha" in workflow['concurrency']['group'], name in ('macos', 'ios'), name)
            for job_name, job in workflow['jobs'].items():
                if job_name in ('gate', 'trim-cache'):
                    continue
                self.assertIn('gate', job['needs'], f'{name}/{job_name}')
                self.assertIn("needs.gate.outputs.green != 'true'", job['if'], f'{name}/{job_name}')
                # Then a branch must build all that main would; only filling main's caches may differ.
                for step in job['steps']:
                    if 'refs/heads/main' in str(step.get('if', '')) + str(step.get('env', '')):
                        self.assertRegex(f"{step.get('uses', '')} {step.get('run', '')}",
                                         r'cache|:app:downloadDependencies\s*$', f'{name}/{job_name}')
        # The release's commit is built once, by the dry run that its tag publishes.
        mirror = (ci.ROOT / '.github/workflows/nightjar-mirror.yml').read_text(encoding='utf-8')
        self.assertIn('=~ ^release\\([0-9]+\\.[0-9]+\\.[0-9]+\\): ]] || exit 0', mirror)
        self.assertIn('-f event_type=release -f "client_payload[sha]=$NIGHTJAR"', mirror)
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        build = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release-build.yml').read_text(encoding='utf-8'))
        [step] = build['jobs']['start']['steps']
        newest = step['run']
        self.assertIn('--commit "$SHA"', newest)
        self.assertIn('.displayTitle == "Release dry run"', newest)
        self.assertIn("inputs.dry_run && 'Release dry run'", release['run-name'])
        self.assertNotIn('merge-base origin/main', (ci.ROOT / '.github/workflows/nightjar-macos.yml').read_text(encoding='utf-8'))
        self.assertIn('release.yml -R "$GITHUB_REPOSITORY" --ref main -f dry_run=true', newest)

    def test_main_takes_a_working_branchs_green_checks_over(self):
        for name in ('developer-tools', 'nightjar-windows-arm64'):
            jobs = yaml.safe_load((ci.ROOT / f'.github/workflows/{name}.yml').read_text(encoding='utf-8'))['jobs']
            gate = jobs.pop('gate')
            self.assertEqual(gate['steps'][-1]['uses'], './.github/actions/already-green', name)
            for job, spec in jobs.items():
                asked = " && (github.event_name != 'pull_request' || github.event.label.name == 'full checks')"
                self.assertEqual((spec['needs'], spec['if'].removesuffix(asked)),
                                 ('gate', "needs.gate.outputs.green != 'true'"), f'{name} {job}')

    @unittest.skipUnless(os.name == 'posix' and shutil.which('jq'), 'runs the action with bash and jq')
    def test_already_green_trusts_only_this_repositorys_own_runs(self):
        action = yaml.safe_load((ci.ROOT / '.github/actions/already-green/action.yml').read_text(encoding='utf-8'))
        script = action['runs']['steps'][0]['run']
        ours = dict(id=1, event='push', head_repository=dict(full_name='o/r'), html_url='https://example.org/1',
                    head_sha='abc', conclusion='success')

        def green(*runs, event='push', answers=True, jobs='', passed=None):
            with tempfile.TemporaryDirectory() as tmp:
                root = pathlib.Path(tmp)
                (root / 'runs.json').write_text(json.dumps(dict(workflow_runs=list(runs))))
                gh = root / 'gh'
                for run, names in (passed or {}).items():
                    (root / f'{run}.json').write_text(json.dumps(dict(jobs=[dict(name=n, conclusion=c) for n, c in names.items()])))
                gh.write_text('#!/usr/bin/env bash\n'
                              f'if [[ $2 =~ /runs/([0-9]+)/jobs ]]; then jq -r "$4" "{root}/${{BASH_REMATCH[1]}}.json"; exit; fi\n'
                              '[[ $2 == */nightjar-ios.yml/runs?head_sha=abc* ]] || exit 1\n'
                              + (f'jq -r "$4" {root}/runs.json\n' if answers else 'exit 1\n'))
                gh.chmod(0o755)
                env = dict(os.environ, PATH=f'{root}:{os.environ["PATH"]}', GITHUB_OUTPUT=str(root / 'out'), GITHUB_SHA='abc',
                           GITHUB_RUN_ID='9', GITHUB_REPOSITORY='o/r', GITHUB_EVENT_NAME=event, JOBS=jobs,
                           WORKFLOW_REF='o/r/.github/workflows/nightjar-ios.yml@refs/heads/main')
                subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', script], env=env, check=True, capture_output=True, timeout=30)
                return (root / 'out').read_text().strip()

        yes = 'run=https://example.org/1\ngreen=true'
        self.assertEqual(green(ours), yes)
        self.assertEqual(green(dict(ours, event='workflow_dispatch')), yes)
        self.assertEqual(green(dict(ours, head_sha='abd')), 'green=false')
        self.assertEqual(green(dict(ours, conclusion='failure')), 'green=false')
        # Each named job must have passed in one and the same run: a green run can have skipped it.
        full, partial = dict(test='success', lint='success', certum='skipped'), dict(test='success', lint='skipped')
        self.assertEqual(green(ours, jobs='test lint', passed={1: full}), yes)
        self.assertEqual(green(ours, jobs='test lint', passed={1: partial}), 'green=false')
        self.assertEqual(green(ours, jobs='test lint', passed={1: {'test': 'success', 'web-lint': 'success'}}), 'green=false')
        self.assertEqual(green(ours, jobs='test lint'), 'green=false')
        other = dict(ours, id=2, html_url='https://example.org/2')
        self.assertEqual(green(other, ours, jobs='test lint', passed={2: partial, 1: full}), yes)
        self.assertEqual(green(other, ours, jobs='test lint', passed={2: partial, 1: {'lint': 'success'}}), 'green=false')
        self.assertEqual(green(), 'green=false')
        self.assertEqual(green(dict(ours, id=9)), 'green=false')
        self.assertEqual(green(dict(ours, event='pull_request')), 'green=false')
        self.assertEqual(green(dict(ours, head_repository=dict(full_name='fork/r'))), 'green=false')
        self.assertEqual(green(ours, event='schedule'), 'green=false')
        self.assertEqual(green(ours, answers=False), 'green=false')

    def test_release_notes_do_not_promise_an_optional_file(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        preflight = '\n'.join(s.get('run', '') for s in release['jobs']['preflight']['steps'])
        required, optional = (re.findall(r'f?"([^"\s]+\.[a-z][\w.]*)"', preflight.split(f'{name} = {{', 1)[1].split('\n}\n', 1)[0])
                              for name in ('required_files', 'optional_files'))
        self.assertIn('nightjar-decky.zip', optional)
        # A note may shorten a name to what follows the version, if no required file ends the same way.
        names = {name.replace('{version}', '<version>') for name in optional}
        tails = {name.split('{version}')[1].lstrip('-_') for name in optional if '{version}' in name}
        names |= {tail for tail in tails if not any(name.endswith(tail) for name in required)}
        self.assertTrue(any(name.endswith('linux-aarch64.deb') for name in required))
        self.assertNotIn('linux-aarch64.deb', names)

        def promises(text):
            return [line for line in text.splitlines() if any(name in line for name in names)
                    and not re.search(r'when the release (has one|includes it)', line)]

        self.assertTrue(promises('- The plugin is now a download, `nightjar-decky.zip`.'))
        self.assertFalse(promises('- The plugin is `nightjar-decky.zip`, when the release includes it.'))
        for note in sorted((ci.ROOT / 'client/notes.d').glob('*.md')):
            self.assertEqual(promises(note.read_text(encoding='utf-8')), [], note.name)

    def _release_step(self, job, name):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        run = next(s['run'] for s in release['jobs'][job]['steps'] if s.get('name') == name)
        return run.split("python3 - <<'PY'\n")[1].split('\nPY\n')[0]

    def test_a_tag_promotes_only_a_dry_run_with_every_required_package(self):
        preflight = self._release_step('preflight', 'Check for a verified dry-run build to promote')
        packages = {}
        exec('version = "7.9.3"\n' + preflight[preflight.index('required_files = {'):preflight.index('required_artifacts = [')],
             packages)
        required, every = packages['required_files'], packages['all_known_files']
        body = {name: name.encode() for files in every.values() for name in files}

        def dry_run(tmp, run_id, artifacts):
            """The run's artifacts as folders, with a provenance as the release job writes it."""
            entries = {a: [dict(file=f, sha256=hashlib.sha256(body[f]).hexdigest(), size=len(body[f]))
                           for f in sorted(every[a])] for a in artifacts}
            provenance = dict(schema=1, run_id=run_id, event_name='workflow_dispatch', dry_run=True, head_sha='abc',
                              head_ref='refs/heads/main', workflow_sha='abc', version='7.9.3', version_code='457',
                              workflow_ref='o/r/.github/workflows/release.yml@refs/heads/main', artifacts=entries,
                              signing=dict(android_signed=True, android_cert_sha256='cert', windows_signed=True))
            for artifact in artifacts:
                folder = tmp / str(run_id) / artifact
                folder.mkdir(parents=True)
                for name in every[artifact]:
                    (folder / name).write_bytes(body[name])
            folder = tmp / str(run_id) / 'release-provenance'
            folder.mkdir()
            (folder / 'provenance.json').write_text(json.dumps(provenance))

        def run(script, tmp, **env):
            def gh(command, **_):
                if command[1:3] == ['run', 'list']:
                    return json.dumps([dict(databaseId=int(p.name), conclusion='success', event='workflow_dispatch',
                                            headBranch='main', headSha='abc')
                                       for p in sorted(tmp.iterdir(), reverse=True) if p.name.isdigit()])
                if command[1] == 'api':
                    folder = tmp / command[-1].split('/runs/')[1].split('/')[0]
                    return json.dumps([dict(artifacts=[dict(name=p.name, expired=False, expires_at='2999-01-01T00:00:00Z')
                                                       for p in folder.iterdir()])])
                shutil.copytree(tmp / command[3] / command[command.index('-n') + 1], command[-1], dirs_exist_ok=True)

            work = tmp / 'work'
            shutil.rmtree(work, ignore_errors=True)
            work.mkdir()
            env = dict(GITHUB_OUTPUT=str(work / 'output'), GH_REPO='o/r', GITHUB_SHA='abc', GITHUB_WORKFLOW_SHA='abc',
                       VERSION='7.9.3', VERSION_CODE='457', EXPECTED_WINDOWS_SIGNED='true', EXPECTED_CERT_SHA256='cert',
                       GITHUB_REF_TYPE='tag', WINDOWS_SIGNED='true', TMPDIR=str(work), **env)
            said, code, before = io.StringIO(), 0, os.getcwd()
            os.chdir(work)
            try:
                with mock.patch.dict(os.environ, env, clear=True), contextlib.redirect_stdout(said), \
                     mock.patch.object(subprocess, 'check_output', side_effect=gh), \
                     mock.patch.object(subprocess, 'run', side_effect=gh):
                    exec(script, {})
            except SystemExit as stop:
                code = stop.code
            finally:
                os.chdir(before)
            output = (work / 'output').read_text() if (work / 'output').exists() else ''
            return code, dict(line.split('=', 1) for line in output.splitlines()), said.getvalue()

        def chosen(*runs):
            with tempfile.TemporaryDirectory() as tmp:
                for run_id, artifacts in runs:
                    dry_run(pathlib.Path(tmp), run_id, artifacts)
                return run(preflight, pathlib.Path(tmp))[1]['run_id']

        self.assertEqual(chosen((1, set(every))), '1')
        self.assertEqual(chosen((1, set(required))), '1')
        for artifact in required:
            self.assertEqual(chosen((1, set(every) - {artifact})), '', artifact)
        # A broken newer run doesn't hide the complete one.
        self.assertEqual(chosen((1, set(every)), (2, set(every) - {'windows-release'})), '1')

        release = self._release_step('release', 'Download and verify promoted artifacts')
        pages = self._release_step('pages-repos', 'Fetch and verify promoted packages')
        for missing, release_ok, pages_ok in ((None, True, True), ('windows-release', False, True), ('webos-release', False, False)):
            with self.subTest(missing), tempfile.TemporaryDirectory() as tmp:
                tmp = pathlib.Path(tmp)
                dry_run(tmp, 1, set(every) - {missing})
                for script, ok in ((release, release_ok), (pages, pages_ok)):
                    code, _, said = run(script, tmp, PROMOTE_RUN='1')
                    self.assertEqual(code == 0, ok, said)

    def test_optional_decky_plugin_is_built_from_the_lockfile_and_survives_promotion(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        jobs = release['jobs']
        decky = jobs['decky']
        self.assertTrue(decky['continue-on-error'])
        self.assertEqual(decky['permissions'], {'contents': 'read'})
        runs = '\n'.join(s.get('run', '') for s in decky['steps'])
        self.assertIn('npm ci --ignore-scripts', runs)
        self.assertLess(runs.index('npm run build'), runs.index('package_plugin.py --version "$VERSION"'))
        self.assertIn('decky', jobs['release']['needs'])
        self.assertNotIn('needs.decky.result', jobs['release']['if'])
        steps = jobs['release']['steps']
        fetch = next(s for s in steps if s.get('with', {}).get('name') == 'decky-release')
        self.assertIn("needs.decky.outputs.package_id != ''", fetch['if'])
        self.assertEqual(fetch['with']['path'], 'decky-plugin')
        preflight = '\n'.join(s.get('run', '') for s in jobs['preflight']['steps'])
        self.assertIn('"decky-release"', preflight.split('optional_files = {', 1)[1].split('all_known_files =', 1)[0])
        runs = '\n'.join(s.get('run', '') for s in steps)
        self.assertIn('"decky-release": ["decky-plugin"]', runs)
        self.assertIn('("decky-release", "decky-plugin", [', runs)
        # One fixed name: Decky users type releases/latest/download/nightjar-decky.zip.
        self.assertIn('cp decky-plugin/nightjar-decky.zip out/', next(s['run'] for s in steps if s.get('id') == 'publish'))

    def test_release_builds_both_android_variants_with_a_runner_local_cache(self):
        android = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))['jobs']['android']
        steps = {step.get('name'): step for step in android['steps']}
        build = steps['Build the signed release']['run']
        self.assertEqual(build, steps['Build the Android candidate with the disposable key']['run'])
        self.assertEqual(build.count('--daemon --build-cache'), 2)
        self.assertLess(build.index(':app:assembleRelease'), build.index('apk-mapping/mapping.txt'))
        self.assertLess(build.index('apk-mapping/mapping.txt'), build.index('-PgithubUpdates=false :app:bundleRelease'))
        stop = steps['Stop the release Gradle daemon']
        self.assertIn('always()', stop['if'])
        self.assertEqual(stop['run'], 'bash gradlew --stop')

    def test_a_release_has_both_packages_for_lg_tvs(self):
        jobs = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))['jobs']
        self.assertEqual([name for name in jobs if 'webos' in name], ['webos'])
        self.assertNotIn('continue-on-error', jobs['webos'])
        self.assertEqual(jobs['webos']['strategy'], {'fail-fast': False, 'matrix': {'variant': ['standard', 'root']}})
        self.assertEqual(jobs['tv-packages']['needs'], ['preflight', 'webos'])
        self.assertIn('tv-packages', jobs['release']['needs'])
        self.assertIn("needs.tv-packages.result == 'success'", jobs['release']['if'])
        self.assertIn('webos-release', str(jobs['tv-packages']))
        self.assertIn("test -s", str(jobs['tv-packages']))
        # The first package alone took up to 14 minutes, and the second one's link another 6.
        self.assertGreaterEqual(jobs['webos']['timeout-minutes'], 45)
        self.assertIn("needs.webos.result == 'success'", jobs['release']['if'])
        preflight = '\n'.join(s.get('run', '') for s in jobs['preflight']['steps'])
        required = preflight.split('required_files = {', 1)[1].split('optional_files =', 1)[0]
        self.assertIn('"webos-release"', required)
        # Each list of the release's files names both, by the names release_nightjar.py expects.
        runs = [s.get('run', '') for s in jobs['release']['steps']]
        expected = {name for name in release_nightjar.published_files('{version}') if name.endswith('.ipk')}
        self.assertEqual(len(expected), 2)
        for where in (required, *(next(run for run in runs if mark in run) for mark in ('(\n        "LG webOS",', 'artifact_specs = ['))):
            for name in expected:
                self.assertIn(f'{name}"', where)
        checked = next(run for run in runs if 'check_webos_package.py' in run)
        for name in expected:
            self.assertIn(f'"webos/{name.replace("{version}", "${VERSION}")}"', checked)
        [upload] = [s for s in jobs['webos']['steps'] if 'upload-artifact@' in s.get('uses', '')]
        self.assertEqual({path.rsplit('/', 1)[-1] for path in upload['with']['path'].split()},
                         {name.replace('{version}', '*') for name in expected})
        publish = next(s['run'] for s in jobs['release']['steps'] if s.get('id') == 'publish')
        # The app catalog's entries point at these names in the latest release.
        self.assertIn('cp webos-meta/com.butterpollo.nightjar.manifest.json webos-meta/com.butterpollo.nightjar.root.manifest.json out/',
                      publish)
        self.assertIn('nightjar.flatpakref com.butterpollo.nightjar*', publish)

    def test_the_windows_app_is_built_on_every_push_as_the_release_builds_it(self):
        def load(path):
            return yaml.safe_load((ci.ROOT / path).read_text(encoding='utf-8'))

        def used(job, prefix):
            return [(s['uses'].rsplit('/', 1)[1], s['with']['arch']) for s in job['steps'] if s.get('uses', '').startswith(prefix)]

        workflow = load('.github/workflows/nightjar-windows.yml')
        arm = load('.github/workflows/nightjar-windows-arm64.yml')
        release = load('client/.github/workflows/release.yml')['jobs']['desktop-windows']
        self.assertEqual(used(release, './.github/actions/'),
                         [('windows-libraries', '${{ matrix.arch }}'), ('windows-package', '${{ matrix.arch }}')])
        shared = './client/.github/actions/'
        self.assertEqual(used(workflow['jobs']['windows-checks'], shared), [('windows-libraries', 'x86_64')])
        self.assertEqual(used(workflow['jobs']['windows-package'], shared), [('windows-libraries', 'x86_64'), ('windows-package', 'x86_64')])
        self.assertEqual(used(arm['jobs']['windows-arm64'], shared), [('windows-libraries', 'arm64')])
        rust = {leg['arch']: leg['rust'] for leg in release['strategy']['matrix']['include']}
        self.assertEqual(rust, {'x86_64': workflow['env']['RUSTUP_TOOLCHAIN'], 'arm64': arm['env']['RUSTUP_TOOLCHAIN']})
        # Read only, no secrets, and nothing leaves the jobs.
        self.assertEqual(workflow['permissions'], {'contents': 'read', 'actions': 'read'})
        self.assertEqual(arm['permissions'], {'contents': 'read'})
        for text in (str(workflow), str(arm)):
            self.assertNotIn('secrets.', text)
            self.assertNotIn('upload-artifact', text)
        # The release's own build and pins are in the actions, so they can't drift from a copy.
        runs = '\n'.join(s.get('run', '') for s in release['steps'])
        for moved in ('package-windows.ps1', 'pacman', 'ffmpeg-decode-only.sh', 'build-pyrowave-sdk.ps1'):
            self.assertNotIn(moved, runs)
        checks = workflow['jobs']['checks']
        self.assertIn(checks['name'], ci.CHECKS['windows'])
        self.assertEqual(set(checks['needs']), {'gate', 'windows-checks', 'windows-lint'})
        self.assertIn('cargo clippy', str(workflow['jobs']['windows-lint']))
        self.assertIn('cargo nextest run', str(workflow['jobs']['windows-checks']))
        for name, job in workflow['jobs'].items():
            if name in ('gate', 'checks'):
                continue
            [cache] = [s for s in job['steps'] if s.get('uses', '').startswith('Swatinem/rust-cache@')]
            self.assertEqual(cache['with']['save-if'], "${{ github.ref == 'refs/heads/main' }}")

    def test_the_lg_tv_package_is_built_on_every_push_as_the_release_builds_it(self):
        action = 'client/.github/actions/webos-package'
        workflow = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-webos.yml').read_text(encoding='utf-8'))
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        self.assertEqual(workflow['permissions'], {'contents': 'read'})
        self.assertNotIn('secrets.', str(workflow))
        [job] = [job for name, job in workflow['jobs'].items() if name != 'gate']

        def built(steps, uses):
            return len([s for s in steps if s.get('uses') == uses])

        self.assertEqual(built(job['steps'], f'./{action}'), 1)
        steps = release['jobs']['webos']['steps']
        self.assertEqual(built(steps, './.github/actions/webos-package'), 1)
        self.assertNotIn('build-webos.sh', '\n'.join(s.get('run', '') for s in steps))
        self.assertEqual(release['jobs']['webos']['env']['RUSTUP_TOOLCHAIN'], workflow['env']['RUSTUP_TOOLCHAIN'])
        # What it is linked for is what it is checked for.
        glibc = re.search(r'(?m)^glibc=(\S+)$', (ci.ROOT / 'client/protocol/build-webos.sh').read_text(encoding='utf-8'))[1]
        checked = (ci.ROOT / action / 'action.yml').read_text(encoding='utf-8') + str(release)
        self.assertEqual(set(re.findall(r'--max-glibc (\S+)', checked)), {glibc})
        # Nothing but the log leaves the job, and only main fills the repository's cache.
        uploads = [s for s in job['steps'] if 'upload-artifact@' in s.get('uses', '')]
        self.assertEqual([(s['if'], s['with']['path']) for s in uploads],
                         [('failure()', '${{ runner.temp }}/webos-package.log')])
        steps = {s['uses'].split('@')[0]: s for s in job['steps'] if 'uses' in s}
        restore, save = steps['actions/cache/restore'], steps['actions/cache/save']
        self.assertNotIn('actions/cache', steps)
        self.assertIn("github.ref == 'refs/heads/main'", save['if'])
        self.assertIn("github.ref == 'refs/heads/main'", steps['Swatinem/rust-cache']['with']['save-if'])
        self.assertEqual(restore['with']['path'], save['with']['path'])
        for pinned in (f'{action}/action.yml', 'client/protocol/build-webos.sh'):
            self.assertIn(pinned, restore['with']['key'])

    def test_lg_tv_build_runs_for_every_crate_the_app_is_made_of(self):
        root = (ci.ROOT / 'client/protocol').resolve()
        # A crate vendored through [patch.crates-io] has no path where it is depended on.
        patched = tomllib.loads((root / 'Cargo.toml').read_text(encoding='utf-8'))['patch']['crates-io']
        crates, todo = set(), [root / 'webos']
        while todo:
            crate = todo.pop()
            if crate in crates:
                continue
            crates.add(crate)
            manifest = tomllib.loads((crate / 'Cargo.toml').read_text(encoding='utf-8'))
            for table in (manifest, *manifest.get('target', {}).values()):
                for kind in ('dependencies', 'build-dependencies'):
                    todo += [(crate / d['path']).resolve() for d in table.get(kind, {}).values()
                             if isinstance(d, dict) and 'path' in d]
                    todo += [(root / patched[name]['path']).resolve() for name in table.get(kind, {}) if name in patched]
        self.assertGreater(len(crates), 5)
        self.assertIn(root / 'vendor/egui_glow', crates)
        files = [f'{crate.relative_to(ci.ROOT.resolve()).as_posix()}/src/lib.rs' for crate in crates]
        # What the app takes in from outside its crates, and what packs it.
        files += ['client/protocol/desktop/assets/Figtree-400.ttf', 'client/app/build.gradle', 'client/protocol/Cargo.lock',
                  'client/protocol/build-webos.sh', 'client/scripts/package-webos.py', 'client/scripts/gen_webos_repo.py',
                  'client/scripts/check_webos_package.py']
        _, paths = ci.path_filter('nightjar-webos.yml')
        self.assertEqual([f for f in files if not ci.triggers(paths, [f])], [])
        for other in ('client/protocol/android/src/lib.rs', 'client/protocol/desktop/src/main.rs',
                      'client/protocol/desktop-media/src/lib.rs', 'client/docs/webos.md', 'rust/core/session/src/lib.rs'):
            self.assertFalse(ci.triggers(paths, [other]), other)

    @unittest.skipUnless(sys.platform == 'linux', 'runs the action with bash')
    def test_lg_tv_action_finds_nightjar_in_both_repositories_and_fails_with_the_build(self):
        action = yaml.safe_load((ci.ROOT / 'client/.github/actions/webos-package/action.yml').read_text(encoding='utf-8'))
        build = next(s for s in action['runs']['steps'] if s.get('id') == 'build')
        for folder in ('client', '.'):
            packed = 'cd "$(dirname "$0")"; mkdir -p target/webos; touch target/webos/com.butterpollo.nightjar_8.0.2_arm.ipk'
            root_ipk = 'target/webos/com.butterpollo.nightjar.root_8.0.2_arm-rooted.ipk'
            for variant, script, code, said in (
                    ('both', f'{packed} {root_ipk}', 0, ''),
                    ('standard', packed, 0, ''),
                    ('root', f'{packed} {root_ipk}', 0, ''),
                    ('root', packed, 2, 'nightjar.root_*_arm-rooted.ipk'),
                    ('both', packed, 2, 'nightjar.root_*_arm-rooted.ipk'),
                    ('both', 'echo "error: no such crate"; exit 101', 101, 'no such crate')):
                with self.subTest(folder=folder, code=code, variant=variant), tempfile.TemporaryDirectory() as td:
                    root = pathlib.Path(td) / folder
                    for part in ('.github/actions/webos-package', 'protocol', 'scripts', 'zig'):
                        (root / part).mkdir(parents=True)
                    (root / 'zig/zig').write_text('#!/bin/sh\necho 0\n')
                    (root / 'zig/zig').chmod(0o755)
                    (root / 'protocol/build-webos.sh').write_text(script)
                    (root / 'scripts/check_webos_package.py').write_text('import sys; print("checked", *sys.argv[1:])')
                    ran = subprocess.run(
                        ['bash', '--noprofile', '--norc', '-e', '-o', 'pipefail', '-c', build['run']], cwd=td,
                        capture_output=True, text=True,
                        env=dict(os.environ, GITHUB_ACTION_PATH=str(root / '.github/actions/webos-package'), RUNNER_TEMP=td,
                                 VERSION='8.0.2', VARIANT=variant, ZIG=str(root / 'zig')))
                    log = (pathlib.Path(td) / 'webos-package.log').read_text()
                    self.assertEqual(ran.returncode, code, ran.stderr)
                    self.assertIn(said, log)
                    checked = [line for line in log.splitlines() if line.startswith('checked')]
                    self.assertEqual(checked, [] if code else [
                        f'checked protocol/target/webos/{name} --max-glibc 2.24 --version 8.0.2'
                        for kind, name in [('standard', 'com.butterpollo.nightjar_8.0.2_arm.ipk'),
                                           ('root', 'com.butterpollo.nightjar.root_8.0.2_arm-rooted.ipk')]
                        if variant in ('both', kind)])

    @unittest.skipUnless(sys.platform == 'linux' and shutil.which('jq'), 'runs the step with bash and jq')
    def test_a_releases_build_starts_once_and_only_for_mains_newest_commit(self):
        workflow = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release-build.yml').read_text(encoding='utf-8'))
        script = workflow['jobs']['start']['steps'][0]['run']
        sha = 'a' * 40

        def started(*runs, main=sha, event=sha):
            stub = """gh() {
              case "$1 $2" in
                "api repos/o/r/commits/main") echo "$MAIN" ;;
                "run list") echo "$RUNS" | jq -r "${@: -1}" ;;
                *) echo "$@" >> started ;;
              esac
            }
            """
            with tempfile.TemporaryDirectory() as td:
                ran = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', stub + script], cwd=td, capture_output=True, text=True, timeout=20,
                                     env=dict(os.environ, GITHUB_REPOSITORY='o/r', SHA=event, MAIN=main, RUNS=json.dumps(runs)))
                log = pathlib.Path(td) / 'started'
                return ran.returncode, log.read_text().strip() if log.exists() else ''
        dry = lambda status, conclusion=None, title='Release dry run': dict(displayTitle=title, status=status, conclusion=conclusion)
        build = (0, 'workflow run release.yml -R o/r --ref main -f dry_run=true')
        self.assertEqual(started(), build)
        self.assertEqual(started(dry('completed', 'failure'), dry('completed', 'success', 'Refresh the feeds')), build)
        self.assertEqual(started(dry('in_progress')), (0, ''))
        self.assertEqual(started(dry('completed', 'success')), (0, ''))
        self.assertEqual(started(main='b' * 40), (0, ''))
        self.assertEqual(started(event='main'), (1, ''))


def _git(cwd, *args):
    env = dict(os.environ, GIT_AUTHOR_NAME='t', GIT_AUTHOR_EMAIL='t@t',
               GIT_COMMITTER_NAME='t', GIT_COMMITTER_EMAIL='t@t',
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1')
    out = subprocess.run(['git', '-C', str(cwd), *args], env=env, capture_output=True, text=True)
    if out.returncode:
        raise AssertionError(f'git {args}: {out.stderr}')
    return out.stdout.strip()


class NightjarAutomationScripts(unittest.TestCase):
    def test_issue_version_check_respects_device_reports_and_maintainer_labels(self):
        # Both release trackers run this script standalone. Stub all reads and
        # let the built-in dry run report any attempted writes.
        with tempfile.TemporaryDirectory() as td:
            event = pathlib.Path(td) / 'event.json'
            mock_api = pathlib.Path(td) / 'api.cjs'
            mock_api.write_text("""
                globalThis.fetch = async (url) => {
                    if (url.endsWith('/releases/latest')) {
                        return {ok: true, json: () => ({tag_name: 'v8.0.1', html_url: 'release'})};
                    }
                    const page = Number(new URL(url).searchParams.get('page') ?? 1);
                    const comments = JSON.parse(process.env.FAKE_PAGES)[page - 1] ?? [];
                    return {ok: true, json: () => comments};
                };
            """, encoding='utf-8')
            def run(labels, version, pages=()):
                issue = {'number': 360, 'state': 'open', 'labels': [{'name': n} for n in ['bug', *labels]],
                         'body': '### App version\n\n' + version}
                event.write_text(json.dumps({'issue': issue}), encoding='utf-8')
                env = dict(os.environ, GITHUB_REPOSITORY='o/r', GITHUB_EVENT_PATH=str(event), DRY_RUN='1',
                           APP_NAME='App', APP_HEADING='App version', HOST_REPO='', FAKE_PAGES=json.dumps(pages))
                script = ci.ROOT / 'client/.github/scripts/issue-version-check.mjs'
                return subprocess.check_output(['node', '--require', str(mock_api), str(script)],
                                               env=env, text=True, timeout=10)

            first = run([], 'latest')
            self.assertIn('<!-- labels: needs info -->', first)
            self.assertIn('POST /repos/o/r/issues/360/labels', first)
            self.assertEqual(run(['device-results'], ''), '')
            human = run(['needs info'], 'latest')
            self.assertIn('has no version number', human)
            self.assertNotIn('<!-- labels: needs info -->', human)
            marker = '<!-- issue-version-check --><!-- labels: outdated version -->'
            user = {'user': {'login': 'reporter'}, 'body': marker, 'id': 42}
            bot = {'user': {'login': 'github-actions[bot]'}, 'body': marker, 'id': 101}
            fixed = run(['outdated version', 'needs info'], '8.0.1', [[user] * 100, [bot]])
            self.assertIn('DELETE /repos/o/r/issues/comments/101', fixed)
            self.assertIn('DELETE /repos/o/r/issues/360/labels/outdated%20version', fixed)
            self.assertNotIn('comments/42', fixed)
            self.assertNotIn('labels/needs%20info', fixed)
            self.assertEqual((ci.ROOT / '.github/scripts/issue-version-check.mjs').read_bytes(),
                             (ci.ROOT / 'client/.github/scripts/issue-version-check.mjs').read_bytes())

    def test_device_results_writes_data_branch_never_main_and_comments_on_failure(self):
        comments = []
        patches = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def _json(self, code, payload=None):
                raw = b'' if payload is None else json.dumps(payload).encode()
                self.send_response(code)
                if payload is not None:
                    self.send_header('Content-Type', 'application/json')
                    self.send_header('Content-Length', str(len(raw)))
                self.end_headers()
                if payload is not None:
                    self.wfile.write(raw)

            def do_GET(self):
                if '/comments' in self.path:
                    return self._json(200, comments)
                self._json(404, {})

            def do_POST(self):
                length = int(self.headers.get('Content-Length', '0'))
                body = json.loads(self.rfile.read(length))
                if self.path.endswith('/comments'):
                    entry = {'id': len(comments) + 1, 'user': {'login': 'github-actions[bot]'}, 'body': body['body']}
                    comments.append(entry)
                    return self._json(201, entry)
                self._json(404, {})

            def do_PATCH(self):
                length = int(self.headers.get('Content-Length', '0'))
                body = json.loads(self.rfile.read(length))
                patches.append((self.path, body))
                self._json(200, {})

            def log_message(self, *_args):
                pass

        srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        threading.Thread(target=srv.serve_forever, kwargs={'poll_interval': 0.01}, daemon=True).start()

        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            origin = root / 'origin.git'
            origin.mkdir()
            _git(origin, 'init', '-q', '--bare', '-b', 'main')
            seed = root / 'seed'
            seed.mkdir()
            _git(seed, 'init', '-q', '-b', 'main')
            (seed / 'site/data').mkdir(parents=True)
            (seed / 'docs').mkdir(parents=True)
            shutil.copyfile(ci.ROOT / 'client/site/data/device-results.json', seed / 'site/data/device-results.json')
            shutil.copyfile(ci.ROOT / 'client/docs/devices.md', seed / 'docs/devices.md')
            _git(seed, 'add', '-A')
            _git(seed, 'commit', '-q', '-m', 'seed main')
            _git(seed, 'remote', 'add', 'origin', str(origin))
            _git(seed, 'push', '-q', 'origin', 'main')
            main_before = _git(origin, 'rev-parse', 'refs/heads/main')

            work = root / 'work'
            _git(root, 'clone', '-q', str(origin), 'work')

            sample = json.loads((ci.ROOT / 'client/site/data/device-results.json').read_text(encoding='utf-8'))['entries'][0]['results']
            fresh_results = json.loads(json.dumps(sample))
            fresh_results['model'] = 'Pixel Test Device'
            fresh_results['host'] = 'Synthetic Host'
            fresh_results['decoderBenchmark']['results'][0]['decoder'] = 'c2.test.synth.dec'
            issue_body = '\n'.join([
                '### Device', 'Pixel Test Device',
                '### Results text', '```json', json.dumps(fresh_results), '```',
                '### Stream on this device (optional)', '_No response_',
                '### Publishing', '- [x] OK',
            ])
            event = root / 'event.json'
            event.write_text(json.dumps({
                'issue': {'number': 99, 'state': 'open', 'labels': [{'name': 'device-results'}], 'body': issue_body}
            }), encoding='utf-8')

            env = dict(os.environ,
                       GITHUB_API_URL=f'http://127.0.0.1:{srv.server_address[1]}',
                       GITHUB_SERVER_URL='https://github.com',
                       GITHUB_REPOSITORY='o/r', GITHUB_RUN_ID='777', GITHUB_TOKEN='tok',
                       RUNNER_TEMP=str(root / 'rtmp'))
            (root / 'rtmp').mkdir()
            env.update(TMPDIR=env['RUNNER_TEMP'], TEMP=env['RUNNER_TEMP'], TMP=env['RUNNER_TEMP'])
            script = str(ci.ROOT / 'client/.github/scripts/device-results-issue.mjs')
            ok = subprocess.run(['node', script, '--event', str(event), '--today', '2026-11-25'],
                                cwd=str(work), env=env, capture_output=True, text=True, timeout=30)
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
            # main stayed untouched while the device-results branch was updated.
            self.assertEqual(_git(origin, 'rev-parse', 'refs/heads/main'), main_before)
            data_tip = _git(origin, 'rev-parse', 'refs/heads/device-results')
            self.assertNotEqual(data_tip, main_before)
            self.assertEqual(_git(origin, 'log', '-1', '--format=%B', data_tip),
                             'docs(devices): add results from issue #99\n\n'
                             'Signed-off-by: github-actions[bot] <41898282+github-actions[bot]@users.noreply.github.com>')
            self.assertIn('Pixel Test Device', _git(origin, 'show', f'{data_tip}:site/data/device-results.json'))
            self.assertEqual(len(comments), 1)
            self.assertIn('<!-- device-results-bot -->', comments[0]['body'])
            self.assertTrue(any(p[0].endswith('/issues/99') and p[1]['state'] == 'closed' for p in patches))

            # When the server refuses the push, a comment explains it.
            refuse = origin / 'hooks/pre-receive'
            refuse.parent.mkdir(exist_ok=True)
            refuse.write_text('#!/bin/sh\nexit 1\n', encoding='utf-8')
            refuse.chmod(0o755)
            fail_results = json.loads(json.dumps(fresh_results))
            fail_results['model'] = 'Pixel Fail Case'
            fail_results['decoderBenchmark']['results'][0]['medianDecodeMs'] = 3.7
            fail_body = '\n'.join([
                '### Device', 'Pixel Fail Case',
                '### Results text', '```json', json.dumps(fail_results), '```',
                '### Stream on this device (optional)', '_No response_',
                '### Publishing', '- [x] OK',
            ])
            event2 = root / 'event2.json'
            event2.write_text(json.dumps({
                'issue': {'number': 100, 'state': 'open', 'labels': [{'name': 'device-results'}],
                          'body': fail_body}
            }), encoding='utf-8')
            comments.clear()
            fail = subprocess.run(['node', script, '--event', str(event2), '--today', '2026-11-25'],
                                  cwd=str(work), env=env, capture_output=True, text=True, timeout=30)
            self.assertNotEqual(fail.returncode, 0)
            self.assertEqual(list((root / 'rtmp').glob('commit-*')), [])
            self.assertEqual(len(comments), 1)
            self.assertIn('<!-- device-results-bot -->', comments[0]['body'])
            self.assertIn('/actions/runs/777', comments[0]['body'])

    @unittest.skipUnless(sys.platform == 'linux', "runs the publish step's own script")
    def test_the_signing_note_names_only_files_the_release_has(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        script = next(s['run'] for s in release['jobs']['release']['steps'] if s.get('id') == 'publish')
        script, rest = script.split('# Says that the Mac, iPhone and Apple TV apps follow', 1)
        self.assertIn('apple_release.py body', rest)
        optional = {
            'Decky plugin ZIP': 'decky-plugin/nightjar-decky.zip',
        }

        def note(signed, *missing):
            with tempfile.TemporaryDirectory() as td:
                root = pathlib.Path(td)
                files = ['desktop/nightjar-desktop-9.9.9-linux-x86_64.deb', 'android/nightjar.apk', 'webos/a_arm.ipk',
                         'webos-meta/com.butterpollo.nightjar.manifest.json',
                         'webos-meta/com.butterpollo.nightjar.root.manifest.json', 'flatpak-meta/nightjar.flatpakref', 'app/build.gradle']
                for file in files + [path for name, path in optional.items() if name not in missing]:
                    (root / file).parent.mkdir(parents=True, exist_ok=True)
                    (root / file).write_text('x', encoding='utf-8')
                stub = root / 'bin/python3'
                stub.parent.mkdir()
                stub.write_text('#!/bin/sh\nwhile [ "$1" != --signing-note ]; do shift; done\nprintf %s "$2" > note\n', encoding='utf-8')
                stub.chmod(0o755)
                subprocess.run(['bash', '--noprofile', '--norc', '-eo', 'pipefail', '-c', script], cwd=root, check=True,
                               env={**os.environ, 'PATH': f'{stub.parent}:{os.environ["PATH"]}', 'VERSION': '9.9.9',
                                    'WINDOWS_SIGNED': signed}, capture_output=True, text=True, timeout=30)
                return (root / 'note').read_text(encoding='utf-8')

        full = note('true')
        self.assertIn('the other packages (Linux .deb, .rpm, AppImage, Flatpak and tar.gz; LG webOS .ipk; '
                      'Decky plugin ZIP) are not signed.', full)
        self.assertIn('signed by Ramazan Kara (Certum', full)
        for name in optional:
            with self.subTest(missing=name):
                text = note('true', name)
                self.assertNotIn(name, text)
                self.assertEqual([n for n in optional if n in text], [n for n in optional if n != name])
        bare = note('false', *optional)
        self.assertNotIn('Certum', bare)
        self.assertIn('the desktop and TV packages (Windows installer and zip; Linux .deb, .rpm, AppImage, Flatpak and tar.gz; LG webOS .ipk) are not signed.', bare)

    def test_a_rerun_replaces_what_the_release_job_uploaded(self):
        jobs = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))['jobs']
        for job, artifact in (('release', 'release-provenance'),):
            upload = next(s for s in jobs[job]['steps'] if s.get('with', {}).get('name') == artifact
                          and s['uses'].startswith('actions/upload-artifact@'))
            self.assertIs(upload['with'].get('overwrite'), True, artifact)

    def test_the_decky_plugin_is_built_before_release_day(self):
        def commands(path):
            steps = yaml.safe_load((ci.ROOT / path).read_text(encoding='utf-8'))['jobs']['decky']['steps']
            runs = '\n'.join(s.get('run', '') for s in steps if s.get('working-directory') != 'rust/decky')
            node = next(s['with']['node-version'] for s in steps if s.get('uses', '').startswith('actions/setup-node@'))
            return node, [c for c in runs.splitlines() if c.startswith('npm ')]

        self.assertEqual(commands('.github/workflows/developer-tools.yml'), commands('client/.github/workflows/release.yml'))

    def test_host_decky_zip_reaches_linux_checksums_and_keeps_its_name_in_rcs(self):
        def jobs(workflow):
            return yaml.safe_load((ci.ROOT / '.github/workflows' / workflow).read_text(encoding='utf-8'))['jobs']

        checks = jobs('developer-tools.yml')['decky']['steps']
        release = jobs('rust-windows.yml')
        linux = release['linux-package']['steps']
        build = next(s for s in linux if s.get('working-directory') == 'rust/decky')
        check = next(s for s in checks if s.get('working-directory') == 'rust/decky')
        for step in (build, check):
            self.assertIn('npm ci --ignore-scripts --no-audit --no-fund\nnpm test\npython3 package_plugin.py', step['run'])
        self.assertIn('npm run test:preview', check['run'])
        self.assertIn('cp out/rubylight-decky.zip ../../dist/', build['run'])
        upload = next(s for s in linux if s.get('with', {}).get('name') == 'rubylight-linux-x86_64')
        self.assertLess(linux.index(build), linux.index(upload))
        self.assertEqual(upload['with']['path'], 'dist/')
        publish = next(s['run'] for s in release['publish']['steps'] if s.get('name') == 'Publish the release')
        self.assertLess(publish.index('test -s linux/rubylight-decky.zip'), publish.index('sha256sum * > SHA256SUMS-linux'))

    def test_release_extracts_full_release_notes_with_play_fallback(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        steps = release['jobs']['release']['steps']
        checkout = next(s for s in steps if s.get('name') == 'Check out release scripts and changelog')
        self.assertFalse(checkout['with'].get('sparse-checkout-cone-mode', True))
        sparse = checkout['with']['sparse-checkout']
        self.assertIn('RELEASE_NOTES.md', sparse)
        self.assertIn('scripts/extract_release_notes.py', sparse)
        self.assertIn('fastlane/metadata/android/en-US/changelogs', sparse)
        publish = next(s['run'] for s in steps if s.get('id') == 'publish')
        self.assertIn('python3 scripts/extract_release_notes.py', publish)
        self.assertIn('--version "$VERSION"', publish)
        self.assertIn('--version-code "$VERSION_CODE"', publish)
        self.assertIn('--signing-note "$SIGNING_NOTE"', publish)
        self.assertIn('--out release-notes.md', publish)
        self.assertTrue((ci.ROOT / 'client/scripts/extract_release_notes.py').is_file())

    @unittest.skipUnless(os.name == 'posix' and shutil.which('bash'), 'runs the step with bash')
    def test_the_release_job_checks_out_everything_its_scripts_read(self):
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        steps = release['jobs']['release']['steps']
        checkout = next(s for s in steps if s.get('name') == 'Check out release scripts and changelog')
        with tempfile.TemporaryDirectory() as tmp:
            work = pathlib.Path(tmp)
            for name in checkout['with']['sparse-checkout'].split():
                source, target = ci.ROOT / 'client' / name, work / name
                target.parent.mkdir(parents=True, exist_ok=True)
                (shutil.copytree if source.is_dir() else shutil.copy)(source, target)
            scripts = set(re.findall(r'python3 (scripts/\S+)', '\n'.join(s.get('run', '') for s in steps)))
            self.assertIn('scripts/gen_packages.py', scripts)
            for script in sorted(scripts):
                run = subprocess.run([sys.executable, script, '--help'], cwd=work, capture_output=True, text=True, timeout=30)
                self.assertEqual(run.returncode, 0, f'{script}: {run.stderr}')
            # This step may fail without stopping a release, so nobody would see that a file is missing.
            (work / 'out').mkdir()
            shutil.copy(ci.ROOT / 'client/scripts/fixtures/SHA256SUMS-8.0.1.txt', work / 'out')
            step = next(s['run'] for s in steps if s.get('id') == 'packages')
            run = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', step], cwd=work, env=dict(os.environ, VERSION='8.0.1'),
                                 capture_output=True, text=True, timeout=30)
            self.assertEqual(run.returncode, 0, run.stderr)
            made = {path.relative_to(work / 'packages').parts[0] for path in (work / 'packages').rglob('*') if path.is_file()}
        self.assertEqual(made, {'winget', 'scoop', 'chocolatey', 'nixpkgs', 'obtainium'})


if __name__ == '__main__':
    unittest.main()
