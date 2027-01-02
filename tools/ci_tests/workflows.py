import contextlib, hashlib, http.server, io, json, os, pathlib, re, shlex, shutil, subprocess, sys, tempfile, threading, tomllib, unittest, zipfile
from unittest import mock

import yaml

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import ci  # noqa: E402
import release_nightjar  # noqa: E402

from ci_tests.common import CACHE_KEYS, _expression, _filled, _git, cache_key  # noqa: E402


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


class PullRequestRunners(unittest.TestCase):
    """Pull requests start no workflows; main and dispatch runs still run every check."""

    PUSH = {'github.event_name': 'push', 'github.ref': 'refs/heads/main', 'github.run_id': '77'}
    DISPATCH = {'github.event_name': 'workflow_dispatch', 'github.ref': 'refs/heads/main', 'github.run_id': '77'}

    @staticmethod
    def _workflow(name, root=ci.ROOT):
        return yaml.safe_load((root / '.github/workflows' / f'{name}.yml').read_text(encoding='utf-8'))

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

    def test_no_workflow_starts_on_pull_requests(self):
        checked = 0
        for folder in ('.github/workflows', 'client/.github/workflows'):
            for path in sorted((ci.ROOT / folder).glob('*.yml')):
                checked += 1
                workflow = yaml.safe_load(path.read_text(encoding='utf-8'))
                events = workflow.get('on', workflow.get(True))
                triggers = set(events) if isinstance(events, dict) else ({events} if isinstance(events, str) else set(events))
                self.assertNotIn('pull_request', triggers, f'{folder}/{path.name}')
                self.assertNotIn('pull_request_target', triggers, f'{folder}/{path.name}')
        self.assertGreater(checked, 20)

    def test_the_shared_client_crates_are_tested_once_with_the_app(self):
        for root, name, event in ((ci.ROOT, 'nightjar-android', self.PUSH),
                                  (ci.ROOT / 'client', 'android', self.DISPATCH)):
            workflow = self._workflow(name, root)
            tested = [job for job in self._started(workflow, event) for step in workflow['jobs'][job]['steps']
                      if 'protocol/build-android.sh' in step.get('run', '') and _expression(str(step.get('if', 'true')), event)]
            self.assertEqual(len(tested), 1, f'{name} {event}: {tested}')

    def test_main_still_runs_every_check(self):
        started = {name: self._started(self._workflow(name), self.PUSH)
                   for name in ('rust-windows', 'developer-tools', 'nightjar-ios', 'nightjar-macos',
                                'nightjar-android', 'nightjar-webos', 'nightjar-windows',
                                'nightjar-windows-arm64', 'macos-host', 'www')}
        self.assertLessEqual({'gate', 'wincheck', 'linux', 'web-lint', 'linux-package', 'test', 'lint', 'checks',
                              'windows', 'installed', 'nvidia'}, started['rust-windows'])
        self.assertEqual(started['developer-tools'], {'gate', 'checks', 'login', 'linux', 'decky'})
        self.assertEqual(started['nightjar-ios'], {'gate', 'ios-device', 'ios-simulator', 'tvos'})
        self.assertLessEqual({'desktop', 'universal', 'kosmickrisp'}, started['nightjar-macos'])

    def test_host_mac_pushes_replace_only_each_other_and_never_sign(self):
        workflow = self._workflow('macos-host')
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
                              (self.PUSH, manual, manual | {'github.run_id': '78'})}), 3)
        package = workflow['jobs']['package']
        self.assertEqual(_filled(package['environment'], self.PUSH), 'macos-host-test')
        for step in package['steps']:
            if 'secrets.' in str(step):
                self.assertEqual(step['if'], 'inputs.release')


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

    def test_main_pushes_check_shared_code_and_no_workflow_triggers_on_pull_requests(self):
        source = 'client/protocol/core/src/lib.rs'
        for name in ('rust-windows', 'developer-tools', 'nightjar-android',
                     'nightjar-windows', 'nightjar-windows-arm64',
                     'nightjar-webos', 'nightjar-macos', 'nightjar-ios'):
            with self.subTest(workflow=name):
                events, _ = self._workflow(name)
                self.assertNotIn('pull_request_target', events)
                self.assertNotIn('pull_request', events)
                push = events['push']
                self.assertTrue(ci.triggers(push.get('branches'), ['main']))
                self.assertTrue(ci.triggers(push.get('paths'), [source]))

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

    def test_nightjar_mirror_android_only_runs_on_dispatch_and_can_request_a_prerelease(self):
        events, jobs = self._workflow('android', client=True)
        self.assertEqual(set(events), {'workflow_dispatch'})
        self.assertEqual(events['workflow_dispatch']['inputs']['prerelease_tag']['default'], '')
        steps = {step.get('name'): step for step in jobs['build']['steps']}
        self.assertIn('Build debug and release APKs', steps)
        self.assertNotIn('Build single-ABI debug APK', steps)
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
