import contextlib, hashlib, http.server, io, json, os, pathlib, re, shlex, shutil, subprocess, sys, tempfile, threading, tomllib, unittest, zipfile
from unittest import mock

import yaml

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import ci  # noqa: E402
import release_nightjar  # noqa: E402

from ci_tests.common import CACHE_KEYS, cache_key  # noqa: E402


class MirrorWorkflows(unittest.TestCase):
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
                         "${{ startsWith(github.ref, 'refs/heads/wip/') || "
                         "(github.event_name == 'workflow_dispatch' && !inputs.publish && "
                         "github.ref_type != 'tag' && github.ref != 'refs/heads/main') }}")
        self.assertNotIn('CARGO_PROFILE_RELEASE_CODEGEN_UNITS', jobs['windows']['env'])
        # A profile-wide or "*" override also changes build scripts and proc macros, and then every cached
        # dependency is compiled again; only this repository's packages may be named.
        build = (ci.ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        self.assertEqual(re.findall(r'profile\.release\.[^\s\'"]*codegen-units=\d+', build),
                         ['profile.release.package.$($own.name).codegen-units=16'])
