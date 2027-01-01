import contextlib, io, json, pathlib, sys, tempfile, unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import ci  # noqa: E402


def _run_item(run_id, workflow, status='completed', conclusion='success', event='push'):
    return {
        'databaseId': run_id,
        'attempt': 1,
        'workflowName': workflow,
        'headSha': 'abcdef1234567890',
        'status': status,
        'conclusion': conclusion,
        'event': event,
        'url': f'https://github.com/RamazanKara/Rubylight/actions/runs/{run_id}',
        'createdAt': '2026-12-01T10:00:00Z',
        'updatedAt': '2026-12-01T10:05:30Z',
    }


def _jobs(*names, conclusion='success'):
    return [dict(name=n, conclusion=conclusion) for n in names]


HOST = _jobs('test', 'lint', 'web-lint', 'linux', 'checks')
TOOLS = _jobs('checks', 'login (windows-2022)', 'login (windows-latest)', 'linux', 'decky')


class CiJsonAndDigest(unittest.TestCase):
    def _invoke(self, argv, *snapshots, jobs_by_id=None, logs_by_id=None,
                sha='abcdef1234567890', files=('rust/core/session/src/lib.rs',), branch='wip/test',
                heads=None, sources=None, gate_log=()):
        runs_seq = [json.dumps(runs) for runs in snapshots] or ['[]']
        jobs_by_id = jobs_by_id or {}
        logs_by_id = logs_by_id or {}
        calls = []

        def fake_gh(*args, check=True):
            calls.append(args)
            if args[:2] == ('run', 'list'):
                return runs_seq.pop(0) if len(runs_seq) > 1 else runs_seq[0]
            if args[:2] == ('run', 'view'):
                run_id = int(args[2])
                if '--log-failed' in args:
                    return logs_by_id.get(run_id, '')
                if '--json' in args:
                    return json.dumps(dict(jobs=jobs_by_id.get(run_id, []), attempt=1, status='completed', conclusion='success'))
            return ''

        out = io.StringIO()
        with mock.patch.object(ci, 'gh', side_effect=fake_gh), \
                mock.patch.object(ci, 'remote_head', return_value=sha, side_effect=heads), \
                mock.patch.object(ci, 'branch_files', return_value=files), \
                mock.patch.object(ci, 'main_files', return_value=files), \
                mock.patch.object(ci, 'api', side_effect=(sources or {}).get), \
                mock.patch.object(ci, 'job_log', return_value=gate_log), \
                mock.patch.object(ci, 'run', side_effect=AssertionError('unexpected command')), \
                mock.patch.object(ci.time, 'sleep'), \
                contextlib.redirect_stdout(out):
            code = ci.main([*([branch] if branch else []), '--poll', '0', '--settle', '0', *argv])
        return code, out.getvalue(), calls

    def test_json_pass_emits_pure_json_summary(self):
        runs = [_run_item(101, 'Rubylight Windows'), _run_item(102, 'Developer workflow checks')]
        code, out, calls = self._invoke(['--json'], runs, jobs_by_id={101: HOST, 102: TOOLS})
        self.assertEqual(code, 0, out)
        payload = json.loads(out)
        self.assertEqual(payload['branch'], 'wip/test')
        self.assertEqual(payload['sha'], 'abcdef1234567890')
        self.assertEqual(payload['status'], 'passed')
        self.assertTrue(payload['ready'])
        self.assertEqual(payload['readiness'], 'ready')
        self.assertEqual(payload['exit_code'], 0)
        self.assertEqual(payload['missing'], [])
        self.assertEqual(payload['failure_digest'], [])
        self.assertEqual(len(payload['runs']), 2)
        self.assertEqual(payload['runs'][0]['seconds'], 330)
        self.assertFalse(any('--log-failed' in c for c in calls))

    def test_json_failure_fetches_failed_logs_and_builds_structured_digest(self):
        runs = [_run_item(201, 'Rubylight Windows', conclusion='failure'), _run_item(202, 'Developer workflow checks')]
        jobs = {
            201: [
                {
                    'name': 'lint',
                    'conclusion': 'failure',
                    'steps': [
                        {'name': 'Checkout', 'conclusion': 'success'},
                        {'name': 'Run clippy', 'conclusion': 'failure'},
                    ],
                },
                {'name': 'test', 'conclusion': 'success', 'steps': []},
            ],
        }
        logs = {
            201: '\n'.join([
                'lint\tRun clippy\t2026-12-01T10:04:00.123Z ##[group]Running clippy',
                'lint\tRun clippy\t2026-12-01T10:04:01.000Z \x1b[31merror[E0308]: mismatched types\x1b[0m',
                'lint\tRun clippy\t2026-12-01T10:04:01.001Z  --> rust/core/session/src/lib.rs:42:9',
                'lint\tRun clippy\t2026-12-01T10:04:01.002Z ##[error]Process completed with exit code 101.',
            ]),
        }
        code, out, calls = self._invoke(['--json'], runs, jobs_by_id=jobs, logs_by_id=logs)
        self.assertEqual(code, 1, out)
        payload = json.loads(out)
        self.assertEqual(payload['status'], 'failed')
        self.assertEqual(payload['exit_code'], 1)
        win_run = next(r for r in payload['runs'] if r['workflow'] == 'Rubylight Windows')
        self.assertEqual(win_run['failed_jobs'], [{
            'id': None,
            'name': 'lint',
            'conclusion': 'failure',
            'failed_steps': ['Run clippy'],
        }])
        digest = payload['failure_digest']
        self.assertLessEqual(len(digest), ci.DIGEST_MAX_LINES)
        self.assertIn('FAIL Rubylight Windows / lint', digest[0])
        self.assertIn('rust/core/session/src/lib.rs:42:9: error[E0308]: mismatched types', '\n'.join(digest))
        self.assertTrue(any('--log-failed' in c for c in calls))

    def test_human_mode_prints_failure_digest_and_digest_lines_zero_skips_log_fetch(self):
        runs = [_run_item(301, 'Nightjar Android', conclusion='failure')]
        jobs = {301: [{'name': 'unit-tests', 'conclusion': 'failure', 'steps': []}]}
        logs = {
            301: '\n'.join([
                'unit-tests\tGradle\t2026-12-01T10:04:00Z com.limelight.GameQualityTest > testScale FAILED',
                'unit-tests\tGradle\t2026-12-01T10:04:01Z client/app/src/main/java/A.java:15: error: cannot find symbol',
            ]),
        }
        inputs = dict(jobs_by_id=jobs, logs_by_id=logs, files=('client/app/src/main/java/A.java',))
        code, out, calls = self._invoke([], runs, **inputs)
        self.assertEqual(code, 1)
        self.assertIn('failed job: unit-tests', out)
        self.assertIn('com.limelight.GameQualityTest > testScale FAILED', out)
        self.assertIn('client/app/src/main/java/A.java:15:1: error: cannot find symbol', out)
        self.assertTrue(any('--log-failed' in c for c in calls))

        code0, out0, calls0 = self._invoke(['--json', '--digest-lines', '0'], runs, **inputs)
        self.assertEqual(code0, 1)
        self.assertEqual(json.loads(out0)['failure_digest'], [])
        self.assertFalse(any('--log-failed' in c for c in calls0))

    def test_failure_digest_caps_strictly_at_40_lines_for_single_and_multi_job_failures(self):
        noisy_lines = []
        for idx in range(1, 70):
            noisy_lines.append(f'error[E0425]: missing item {idx}')
            noisy_lines.append(f'  --> rust/core/src/f.rs:{idx}:1')
        digest_single = ci.format_failure_digest([
            ('Rubylight Windows', 'https://x/1', [{'name': 'test', 'conclusion': 'failure', 'failed_steps': []}],
             {'test': noisy_lines}),
        ])
        self.assertEqual(len(digest_single), 40)
        self.assertIn('more diagnostic lines', digest_single[-1])

        digest_multi = ci.format_failure_digest([
            ('Rubylight Windows', 'https://x/1',
             [{'name': 'lint', 'conclusion': 'failure', 'failed_steps': []},
              {'name': 'test', 'conclusion': 'failure', 'failed_steps': []}],
             {'lint': noisy_lines, 'test': noisy_lines}),
            ('Nightjar Android', 'https://x/2',
             [{'name': 'android', 'conclusion': 'failure', 'failed_steps': []}],
             {'android': [f'FAIL: test_case_{i} (suite.Test)' for i in range(30)]}),
        ])
        self.assertEqual(len(digest_multi), 40)
        joined = '\n'.join(digest_multi)
        self.assertIn('FAIL Rubylight Windows / lint', joined)
        self.assertIn('FAIL Rubylight Windows / test', joined)
        self.assertIn('FAIL Nightjar Android / android', joined)
        self.assertIn('more diagnostic lines', digest_multi[-1])

    def test_parse_failed_log_and_tail_fallback_handle_noise_and_json_mocks(self):
        self.assertEqual(ci.parse_failed_log('{"jobs": [{"name": "lint"}]}'), {})
        parsed = ci.parse_failed_log('jobA\tstep1\t2026-12-01T00:00:00Z \x1b[32mplain output line\x1b[0m\n')
        self.assertEqual(parsed, {'jobA': ['plain output line']})

        unstructured = [f'##[group]g{i}' for i in range(3)] + [f'step line {i}' for i in range(15)]
        tail = ci.extract_log_diagnostics(unstructured, tail_fallback=6)
        self.assertEqual(tail, [f'step line {i}' for i in range(9, 15)])

        only_exit = ['##[error]Process completed with exit code 1.']
        self.assertEqual(ci.extract_log_diagnostics(only_exit), ['Process completed with exit code 1.'])

        empty_logs_digest = ci.format_failure_digest([
            ('Rubylight Windows', 'https://x/9',
             [{'name': 'lint', 'conclusion': 'failure', 'failed_steps': ['Run clippy']}],
             {}),
        ])
        self.assertEqual(empty_logs_digest, [
            'FAIL Rubylight Windows / lint (https://x/9):',
            '  failed step: Run clippy',
        ])

    def test_json_edge_exit_paths_no_branch_no_runs_missing_in_progress_timeout(self):
        code, out, _ = self._invoke(['--json'], sha=None)
        self.assertEqual(code, 2)
        self.assertEqual(json.loads(out)['status'], 'no_branch')

        code, out, _ = self._invoke(['--json'])
        self.assertEqual(code, 2)
        self.assertEqual(json.loads(out)['status'], 'no_runs')

        code, out, _ = self._invoke(['--json'], [_run_item(401, 'Developer workflow checks')])
        self.assertEqual(code, 2)
        data = json.loads(out)
        self.assertEqual(data['status'], 'missing')
        self.assertEqual(data['missing'], ['Rubylight Windows'])

        running = [_run_item(402, 'Rubylight Windows', 'in_progress', '')]
        code, out, _ = self._invoke(['--json', '--no-wait'], running)
        self.assertEqual(code, 0)
        self.assertEqual(json.loads(out)['status'], 'in_progress')

        with mock.patch.object(ci.time, 'monotonic', side_effect=[0.0, 0.0, 10.0]):
            code, out, _ = self._invoke(['--json', '--timeout', '5', '--settle', '100'], running)
        self.assertEqual(code, 3)
        self.assertEqual(json.loads(out)['status'], 'timeout')

    def snapshot(self, *runs, **kwargs):
        code, out, _ = self._invoke(['--json', '--no-wait'], runs, **kwargs)
        data = json.loads(out)
        self.assertEqual(code, data['exit_code'])
        self.assertEqual(data['ready'], data['readiness'] == 'ready')
        return data

    def test_polling_is_not_a_pass_with_missing_pending_or_stale_evidence(self):
        tools = _run_item(1, 'Developer workflow checks')
        host = _run_item(2, 'Rubylight Windows')
        jobs = {1: TOOLS, 2: HOST}
        partial = self.snapshot(tools, jobs_by_id=jobs)
        self.assertEqual((partial['exit_code'], partial['status'], partial['readiness']), (0, 'missing', 'missing'))
        self.assertEqual(partial['missing'], ['Rubylight Windows'])
        for invalid in (dict(host, headSha='old'), dict(host, event='schedule'), dict(host, event='pull_request')):
            self.assertEqual(self.snapshot(tools, invalid, jobs_by_id=jobs)['readiness'], 'missing')
        self.assertEqual(self.snapshot(tools, dict(host, status='queued', conclusion=''), jobs_by_id=jobs)['readiness'],
                         'in_progress')
        moved = self.snapshot(tools, host, jobs_by_id=jobs, heads=[host['headSha'], 'new'])
        self.assertEqual((moved['readiness'], moved['head_sha']), ('stale', 'new'))
        self.assertEqual(self.snapshot(tools, host, jobs_by_id=jobs, files=None)['readiness'], 'unknown_scope')
        self.assertEqual(self.snapshot(files=['client/LICENSE.txt'])['readiness'], 'not_applicable')
        incomplete = self.snapshot(tools, host, jobs_by_id={1: TOOLS, 2: HOST[1:]})
        self.assertEqual(incomplete['readiness'], 'missing')
        self.assertEqual(incomplete['runs'][1]['missing_jobs'], ['test'])

    def test_failed_attempt_wins_over_the_old_pass_regardless_of_list_order(self):
        green = _run_item(20, 'Developer workflow checks')
        rerun = dict(green, conclusion='failure', attempt=2)
        for items in ((green, rerun), (rerun, green)):
            data = self.snapshot(*items, files=['tools/dev.py'])
            self.assertEqual((data['readiness'], data['status'], data['exit_code']), ('failed', 'failed', 1))
            self.assertEqual(data['runs'][0]['attempt'], 2)
        # Rerunning an older workflow keeps its creation date.
        old = dict(rerun, databaseId=10, createdAt='2026-11-30T00:00:00Z', startedAt='2026-12-01T10:06:00Z')
        self.assertEqual(self.snapshot(old, green, files=['tools/dev.py'])['readiness'], 'failed')

    def test_a_reverted_file_can_trigger_more_required_checks_than_the_diff_predicts(self):
        tools = _run_item(1, 'Developer workflow checks')
        host = _run_item(2, 'Rubylight Windows')
        for state, result, why in [('completed', 'failure', 'failed'), ('queued', '', 'in_progress'),
                                   ('completed', 'success', 'missing')]:
            data = self.snapshot(tools, dict(host, status=state, conclusion=result),
                                 files=['tools/dev.py'], jobs_by_id={1: TOOLS})
            self.assertIn('Rubylight Windows', data['expected'])
            self.assertEqual(data['readiness'], why)
        code, out, _ = self._invoke(['--json'], [tools], jobs_by_id={1: TOOLS}, files=None)
        self.assertEqual((code, json.loads(out)['status']), (2, 'unknown_scope'))

    def test_docs_require_website_and_client_docs_also_require_the_main_mirror(self):
        website = _run_item(1, 'Website')
        mirror = _run_item(2, 'Nightjar mirror', event='workflow_run')
        jobs = {1: _jobs('Pages'), 2: _jobs('mirror')}
        args = dict(files=['client/docs/settings.md'], jobs_by_id=jobs)
        self.assertTrue(self.snapshot(website, **args)['ready'])
        self.assertEqual(self.snapshot(website, branch='main', **args)['missing'], ['Nightjar mirror'])
        self.assertFalse(self.snapshot(website, mirror, branch='main', **args)['ready'])
        jobs[2][0]['steps'] = _jobs('Run actions/create-github-app-token@abc', 'Run auth=...')
        self.assertTrue(self.snapshot(website, mirror, branch='main', **args)['ready'])
        unrelated = dict(mirror, databaseId=3, conclusion='skipped')
        self.assertTrue(self.snapshot(website, mirror, unrelated, branch='main', **args)['ready'])

    def test_arm_compile_is_optional_and_dispatch_is_not_a_batch_verdict(self):
        tools = _run_item(1, 'Developer workflow checks')
        arm = _run_item(2, 'Nightjar Windows ARM64', 'queued', '')
        args = dict(files=['.github/workflows/nightjar-windows-arm64.yml'], jobs_by_id={1: TOOLS})
        failed = dict(arm, status='completed', conclusion='failure')
        for result, items in [('missing', ()), ('queued', (arm,)), ('failure', (failed,))]:
            data = self.snapshot(tools, *items, **args)
            self.assertEqual(data['optional'], {'Nightjar Windows ARM64': result})
            self.assertEqual(data['missing'], [])
            self.assertTrue(data['ready'])
        started = dict(tools, event='workflow_dispatch')
        code, out, _ = self._invoke(['--json', '--dispatch', 'tools'], [], [started])
        self.assertEqual((code, json.loads(out)['readiness']), (0, 'dispatch_only'))

    mac = _run_item(10, 'Nightjar macOS', event='workflow_dispatch')
    ios = _run_item(11, 'Nightjar iOS', event='workflow_dispatch')
    android = _run_item(12, 'Nightjar Android')
    batch_jobs = {10: _jobs(*ci.CHECKS['macos'], 'Desktop on macos-15-intel'),
                  11: _jobs(*ci.CHECKS['ios']), 12: _jobs(*ci.CHECKS['android'])}

    def resume(self, *snapshots, wanted='macos,ios', extra=(), files=(), jobs=None, **options):
        argv = ['--resume', '--json', *extra]
        if wanted:
            argv.extend(['--dispatch', wanted])
        runs = [[{'headBranch': 'wip/test', **r} for r in group] for group in snapshots]
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(ci.build_lock, 'lock_directory', return_value=pathlib.Path(tmp)):
            code, out, calls = self._invoke(argv, *runs, files=files, jobs_by_id=jobs or self.batch_jobs, **options)
        data = json.loads(out)
        self.assertEqual(code, data['exit_code'])
        self.assertEqual(data['ready'], data['readiness'] == 'ready')
        return data, [c for c in calls if c[:2] in (('workflow', 'run'), ('run', 'rerun'))]

    def test_resume_attaches_to_both_macs_and_verifies_the_whole_batch(self):
        tools = _run_item(1, 'Developer workflow checks')
        waiting = [dict(self.mac, status='queued', conclusion=''), self.ios, tools]
        passed = [self.mac, self.ios, tools]
        jobs = {**self.batch_jobs, 1: TOOLS}
        data, started = self.resume(waiting, waiting, passed, files=['tools/dev.py'], jobs=jobs)
        self.assertEqual((data['exit_code'], data['ready'], started), (0, True, []))
        self.assertEqual(data['expected'], ['Developer workflow checks', 'Nightjar iOS', 'Nightjar macOS'])
        self.assertEqual(data['optional'], {})
        for runs, kwargs, reason in (
                (passed, dict(jobs=jobs, files=None), 'unknown_scope'),
                (passed, dict(jobs=jobs, heads=[self.mac['headSha'], 'new']), 'stale'),
                (passed, dict(jobs={**jobs, 11: jobs[11][:-1]}), 'missing'),
                (passed, dict(jobs={**jobs, 1: TOOLS[1:]}), 'missing'),
                (passed[:2], dict(files=['tools/dev.py']), 'missing')):
            data, started = self.resume(runs, **kwargs)
            self.assertEqual((data['exit_code'], data['readiness'], started), (2, reason, []))

    def test_resume_only_starts_missing_dispatch_after_linux_compiles(self):
        others = [self.mac, self.android, dict(self.ios, headSha='old'),
                  dict(self.ios, headBranch='wip/other'), dict(self.ios, event='push')]
        data, started = self.resume(others, others, others, [*others, self.ios], wanted='macos,ios,ios')
        self.assertEqual(started, [('workflow', 'run', 'nightjar-ios.yml', '--ref', 'wip/test')])
        self.assertTrue(data['ready'])
        data, started = self.resume(others, jobs={12: _jobs('desktop-lint', conclusion='failure')})
        self.assertEqual((data['exit_code'], data['status'], started), (1, 'not_compiled', []))
        data, started = self.resume(others, others, [*others, self.ios])
        self.assertTrue(data['ready'])
        self.assertEqual(started, [], 'an iOS run appeared while waiting for Linux')
        data, started = self.resume(others, heads=[self.mac['headSha'], 'new'], extra=['--anyway'])
        self.assertEqual((data['readiness'], started), ('stale', []))

    def test_resume_uses_latest_push_or_dispatch_for_non_mac_workflows(self):
        data, started = self.resume([self.android], wanted='android')
        self.assertEqual((data['ready'], started), (True, []))
        earlier = dict(self.android, event='workflow_dispatch')
        later = dict(self.android, databaseId=13, conclusion='failure')
        data, started = self.resume([later, earlier], wanted='android')
        self.assertEqual((data['readiness'], started), ('failed', []))
        self.assertEqual(data['runs'][0]['database_id'], 13)

    def test_resume_requires_intel_on_a_mac_batch_but_main_pushes_do_not(self):
        jobs = {10: _jobs(*ci.CHECKS['macos'])}
        data, started = self.resume([self.mac], wanted='macos', jobs=jobs)
        self.assertEqual((data['readiness'], started), ('missing', []))
        self.assertEqual(data['runs'][0]['missing_jobs'], ['Desktop on macos-15-intel'])
        _, out, _ = self._invoke(['--json', '--resume'], [dict(self.mac, event='push')],
                                 branch='main', files=(), jobs_by_id=jobs)
        self.assertEqual(json.loads(out)['optional'], {'Nightjar macOS': 'success'})

    def test_resume_stops_before_starting_the_other_mac_unless_keep_going(self):
        for failed, missing in ((self.mac, 'ios'), (self.ios, 'macos')):
            runs = [dict(failed, conclusion='failure'), self.android]
            data, started = self.resume(runs)
            self.assertEqual((data['readiness'], started), ('failed', []))
            self.assertEqual(self.resume(runs, wanted=missing)[1], [])
            data, started = self.resume(runs, extra=['--keep-going'])
            self.assertEqual(started, [('workflow', 'run', ci.WORKFLOWS[missing], '--ref', 'wip/test')])
            self.assertEqual(data['readiness'], 'failed')
        red = [dict(self.mac, conclusion='failure'), self.android]
        data, started = self.resume([self.android], [self.android], red)
        self.assertEqual((data['readiness'], started), ('failed', []), 'the failure appeared while waiting for Linux')

    def test_resume_checks_other_required_workflows_before_spending_a_mac(self):
        failed = dict(self.android, conclusion='failure')
        red = dict(self.android, status='in_progress', conclusion=None)
        jobs = {12: [*_jobs('desktop-lint'), *_jobs('lint', conclusion='failure')]}
        for snapshots in (([failed],), ([red],), ([self.android], [self.android], [failed])):
            data, started = self.resume(*snapshots, jobs=jobs)
            self.assertEqual((data['readiness'], started), ('failed', []))
        _, started = self.resume([failed], jobs=jobs, extra=['--keep-going'])
        self.assertEqual(len(started), 2)

    def test_resume_mac_after_verified_android_reuse_across_branches(self):
        sha = self.android['headSha']
        source = dict(id=8, head_sha=sha, head_branch='wip/earlier', path='.github/workflows/nightjar-android.yml',
                      event='push', head_repository=dict(full_name=ci.REPO), status='completed',
                      conclusion='success', run_attempt=1)
        gate = dict(name='gate', databaseId=123, conclusion='success')
        jobs = {**self.batch_jobs, 12: [gate, *_jobs('desktop-lint', conclusion='skipped')],
                8: _jobs(*ci.CHECKS['android'])}
        options = dict(wanted='android,macos', jobs=jobs, sources={'actions/runs/8': source},
                       gate_log=[f'{sha} already passed in https://github.com/{ci.REPO}/actions/runs/8'])
        base = [self.android]
        data, started = self.resume(base, base, base, [*base, self.mac], **options)
        self.assertEqual(started, [('workflow', 'run', ci.WORKFLOWS['macos'], '--ref', 'wip/test')])
        self.assertTrue(data['ready'])
        for changes in (dict(extra=['--digest-lines', '0']), dict(sources={}), dict(jobs={**jobs, 8: jobs[8][1:]})):
            data, started = self.resume(base, **(options | changes))
            self.assertEqual((data['readiness'], started), ('not_compiled', []))

    def test_resuming_before_a_dispatch_appears_does_not_send_it_twice(self):
        args = ['--json', '--resume', '--dispatch', 'ios', '--anyway', '--no-wait']
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(ci.build_lock, 'lock_directory', return_value=pathlib.Path(tmp)):
            for expected in (1, 0):
                _, out, calls = self._invoke(args, [])
                self.assertEqual(sum(call[:2] == ('workflow', 'run') for call in calls), expected)
                self.assertFalse(json.loads(out)['ready'])

    def test_resume_does_not_restart_failed_attempts_even_without_a_machine(self):
        failed = dict(self.mac, attempt=2, conclusion='failure')
        jobs = {**self.batch_jobs, 10: [dict(name='DMG', conclusion='cancelled', steps=[])]}
        for wanted in ('macos,ios', ''):
            data, started = self.resume([failed, self.mac, self.ios], wanted=wanted, jobs=jobs)
            self.assertEqual((data['exit_code'], data['status'], started), (1, 'failed', []))
        self.assertFalse(self.resume([failed, self.mac, self.ios], jobs=jobs)[0]['ready'])

    def test_resume_follows_another_local_watcher_and_times_out_without_relaunching(self):
        with mock.patch.object(ci.build_lock.HandleSlot, 'try_take', return_value=False):
            data, started = self.resume([self.mac], [self.mac, self.ios])
            self.assertEqual((data['ready'], started), (True, []))
            data, started = self.resume([self.mac], extra=['--timeout', '0', '--settle', '60'])
            self.assertEqual((data['exit_code'], data['ready'], started), (3, False, []))
            self.assertEqual(data['missing'], ['Nightjar iOS'])
        for branch in ('main', 'topic'):
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                ci.main([branch, '--resume', '--dispatch', 'macos'])

    def test_events_are_change_only_with_one_verified_terminal_verdict(self):
        sha = 'a' * 40
        green = dict(self.android, headSha=sha)
        busy = dict(green, status='in_progress', conclusion=None)
        argv = ['--resume', '--events', '--expect-head', sha]
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(ci.build_lock, 'lock_directory', return_value=pathlib.Path(tmp)):
            code, out, _ = self._invoke(argv, [busy], [busy], [green], sha=sha,
                                       files=(), jobs_by_id=self.batch_jobs)
            events = [json.loads(line) for line in out.splitlines()]
            self.assertEqual([e['event'] for e in events], ['changed', 'changed', 'finished'])
            self.assertEqual([e['status'] for e in events], ['in_progress', 'success', 'passed'])
            self.assertEqual((code, events[-1]['ready']), (0, True))
            with mock.patch.object(ci.build_lock.HandleSlot, 'try_take', return_value=False):
                code, out, calls = self._invoke(argv, [green], sha=sha)
                self.assertEqual((code, json.loads(out)['event'], calls), (2, 'busy', []))
            code, out, _ = self._invoke(argv, sha='f' * 40)
            self.assertEqual((code, json.loads(out)['readiness']), (2, 'stale'))

    def test_expect_head_refuses_the_wrong_candidate_before_reading_or_starting_runs(self):
        sha = 'a' * 40
        args = ['--json', '--expect-head', sha.upper(), '--resume', '--dispatch', 'macos,ios']
        code, out, calls = self._invoke(args, sha='b' * 40)
        self.assertEqual((code, json.loads(out)['readiness'], calls), (2, 'stale', []))
        runs = [dict(r, headSha=sha) for r in (self.mac, self.ios)]
        data, started = self.resume(runs, sha=sha, extra=['--expect-head', sha.upper()])
        self.assertEqual((data['ready'], started), (True, []))
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            ci.main(['wip/test', '--expect-head', sha[:9]])

    def test_only_the_same_commits_verified_gate_source_can_supply_skipped_tests(self):
        host = _run_item(9, 'Rubylight Windows')
        sha = host['headSha']
        earlier = dict(id=8, head_sha=sha, head_branch='wip/test', path='.github/workflows/rust-windows.yml',
                       event='push', head_repository=dict(full_name=ci.REPO), status='completed',
                       conclusion='success', run_attempt=1)
        gate = dict(name='gate', databaseId=123, conclusion='success')
        local = _jobs('checks', 'windows', 'linux-package', 'installed')
        jobs = {9: [gate, *_jobs('test', 'lint', 'linux', 'web-lint', conclusion='skipped'), *local], 8: HOST, 10: TOOLS}
        url = f'https://github.com/{ci.REPO}/actions/runs/8'

        def replay(source, log=(f'##[notice]{sha} already passed in {url}',)):
            return self.snapshot(host, _run_item(10, 'Developer workflow checks'), branch='main',
                                 files=['packaging/linux/a'], jobs_by_id=jobs,
                                 sources={'actions/runs/8': source}, gate_log=log)
        good = replay(earlier)
        self.assertTrue(good['ready'], good)
        windows = next(run for run in good['runs'] if run['workflow'] == 'Rubylight Windows')
        self.assertEqual(windows['reused_from'], dict(database_id=8, branch='wip/test', sha=sha, url=url, attempt=1))
        for changes in (dict(head_sha='other'), dict(event='pull_request'), dict(head_repository=dict(full_name='fork/r')),
                        dict(path='.github/workflows/developer-tools.yml'), dict(conclusion='failure', run_attempt=2)):
            self.assertEqual(replay(dict(earlier, **changes))['readiness'], 'missing')
        self.assertFalse(replay(earlier, log=())['ready'])
        jobs[8] = HOST[1:]
        self.assertFalse(replay(earlier)['ready'])
        jobs[8] = HOST
        jobs[9].pop()  # main cannot take its own package checks from the branch.
        self.assertFalse(replay(earlier)['ready'])

    def test_gate_can_skip_a_matrix_only_if_the_source_passed_every_shard(self):
        run = _run_item(2, 'Developer workflow checks')
        sha = run['headSha']
        source = dict(id=1, head_sha=sha, head_branch='wip/test', path='.github/workflows/developer-tools.yml',
                      event='workflow_dispatch', head_repository=dict(full_name=ci.REPO), status='completed',
                      conclusion='success', run_attempt=1)
        gate = dict(name='gate', databaseId=123, conclusion='success')
        jobs = {1: TOOLS, 3: _jobs('package'), 2: [gate, *_jobs('checks', 'login', 'linux', 'decky', conclusion='skipped')]}
        args = dict(branch='main', files=['tools/dev.py'], jobs_by_id=jobs, sources={'actions/runs/1': source},
                    gate_log=[f'{sha} already passed in https://github.com/{ci.REPO}/actions/runs/1'])
        self.assertTrue(self.snapshot(run, _run_item(3, 'macOS host'), **args)['ready'])
        jobs[1] = [j for j in TOOLS if j['name'] != 'login (windows-latest)']
        self.assertFalse(self.snapshot(run, _run_item(3, 'macOS host'), **args)['ready'])

    def test_main_reads_large_release_pushes_locally_without_a_truncated_compare(self):
        before, head = 'a' * 40, 'b' * 40
        push = dict(type='PushEvent', payload=dict(head=head, before=before, ref='refs/heads/main'))
        files = [f'client/{i}.rs' for i in range(385)]
        with mock.patch.object(ci, 'api', return_value=[push]) as api, \
                mock.patch.object(ci, 'run', side_effect=['', '\0'.join(files) + '\0']) as run:
            self.assertEqual(ci.main_files(head), files)
            run.assert_called_with('git', 'diff', '--name-only', '-z', '--no-renames', before, head)
            api.assert_called_once()

    def test_busy_main_keeps_builds_visible_beside_issue_events_and_mirror_runs(self):
        host = _run_item(1, 'Rubylight Windows')
        mirror = _run_item(2, 'Nightjar mirror', event='workflow_run')
        def gh(*args):
            if '--event' not in args:
                return json.dumps([_run_item(i, 'Issue version check', event='issues') for i in range(50)])
            event = args[args.index('--event') + 1]
            return json.dumps([r for r in (host, mirror) if r['event'] == event])

        with mock.patch.object(ci, 'gh', side_effect=gh):
            self.assertEqual(ci.runs_for('main', host['headSha']), [host, mirror])

    def test_main_needs_the_entire_push_diff_including_renames(self):
        push = dict(type='PushEvent', payload=dict(head='new', before='base', ref='refs/heads/main'))
        diff = dict(status='ahead', files=[dict(filename='docs/readme.md', previous_filename='tools/dev.py')])
        with mock.patch.object(ci, 'api', side_effect=[[push], diff]) as api:
            self.assertEqual(ci.main_files('new'), ['docs/readme.md', 'tools/dev.py'])
            api.assert_called_with('compare/base...new')
        with mock.patch.object(ci, 'api', side_effect=[[push], dict(diff, files=diff['files'] * 300)]):
            self.assertIsNone(ci.main_files('new'))
        with mock.patch.object(ci, 'api', return_value=[push]):
            self.assertIsNone(ci.main_files('other'))

    def test_default_branch_and_main_read_only_status(self):
        runs = [_run_item(501, 'Rubylight Windows'), _run_item(502, 'Developer workflow checks')]
        manual = _run_item(503, 'macOS host', event='workflow_dispatch')
        self.assertEqual(self.snapshot(*runs, manual, branch='main')['missing'], ['macOS host'])
        runs.append(_run_item(503, 'macOS host'))
        with mock.patch.object(ci, 'current_branch', return_value='main'):
            code, out, _ = self._invoke(['--json', '--no-wait'], runs, branch=None,
                                        jobs_by_id={501: HOST + _jobs('windows', 'linux-package', 'installed'), 502: TOOLS, 503: _jobs('package')})
        self.assertEqual(code, 0, out)
        payload = json.loads(out)
        self.assertEqual(payload['branch'], 'main')
        self.assertEqual(payload['status'], 'passed')
        self.assertTrue(payload['ready'])
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            ci.main(['main', '--dispatch', 'host'])


if __name__ == '__main__':
    unittest.main()
