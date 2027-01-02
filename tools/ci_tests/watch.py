import contextlib, hashlib, http.server, io, json, os, pathlib, re, shlex, shutil, subprocess, sys, tempfile, threading, tomllib, unittest, zipfile
from unittest import mock

import yaml

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import ci  # noqa: E402
import release_nightjar  # noqa: E402

from ci_tests.common import CACHE_KEYS, cache_key  # noqa: E402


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


