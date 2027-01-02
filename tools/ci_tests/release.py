import contextlib, hashlib, http.server, io, json, os, pathlib, re, shlex, shutil, subprocess, sys, tempfile, threading, tomllib, unittest, zipfile
from unittest import mock

import yaml

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import ci  # noqa: E402
import release_nightjar  # noqa: E402

from ci_tests.common import CACHE_KEYS, _git, cache_key  # noqa: E402


class ReleaseWorkflows(unittest.TestCase):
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
                self.assertEqual((spec['needs'], spec['if']),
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
