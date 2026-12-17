import contextlib, http.server, io, json, os, pathlib, re, shlex, shutil, subprocess, sys, tempfile, threading, tomllib, unittest
from unittest import mock

import yaml

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import ci  # noqa: E402


class Filters(unittest.TestCase):
    def test_glob_syntax_matches_githubs(self):
        self.assertTrue(ci.glob_regex('rust/**').match('rust/core/session/src/lib.rs'))
        self.assertTrue(ci.glob_regex('Cargo.*').match('Cargo.lock'))
        self.assertFalse(ci.glob_regex('Cargo.*').match('rust/Cargo.lock'))
        self.assertTrue(ci.glob_regex('!rust/**/*.md'.lstrip('!')).match('rust/core/README.md'))
        self.assertTrue(ci.glob_regex('wip/**').match('wip/faster-checks'))
        self.assertFalse(ci.glob_regex('wip/**').match('main'))

    def test_wip_branches_run_what_main_runs_and_docs_only_runs_nothing(self):
        for key in ci.WORKFLOWS:
            branches, _ = ci.path_filter(ci.WORKFLOWS[key])
            self.assertEqual(branches[0], 'main', key)
            self.assertTrue(ci.branch_matches(branches, 'wip/x'), key)
            self.assertFalse(ci.branch_matches(branches, 'RamazanKara/nj-redesign'), key)
        self.assertEqual(ci.expected('wip/x', ['docs/building.md', 'rust/RELEASE_NOTES.md', 'client/docs/settings.md']), [])
        self.assertEqual(ci.expected('wip/x', ['rust/core/session/src/lib.rs']), ['host', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['client/protocol/core/src/lib.rs']), ['host', 'android', 'macos', 'ios', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['client/protocol/desktop-ui/src/lib.rs']), ['android', 'macos', 'ios', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['client/protocol/android/src/lib.rs']), ['android', 'macos', 'ios', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['client/protocol/build-android.sh']), ['android', 'macos', 'ios', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['client/app/src/main/java/A.java']), ['android', 'tools'])
        self.assertEqual(ci.expected('wip/x', ['tools/dev.py']), ['tools'])
        self.assertEqual(ci.expected('feature/x', ['rust/core/session/src/lib.rs']), [])

    def test_main_keeps_its_triggers(self):
        # The lane adds wip/**; main, tags and the path filters stay as they were.
        branches, paths = ci.path_filter('rust-windows.yml')
        self.assertEqual(branches, ['main', 'wip/**'])
        self.assertIn('!rust/**/*.md', paths)
        self.assertIn('!client/docs/**', ci.path_filter('nightjar-android.yml')[1])

    def test_rust_windows_and_macos_cache_keys_stay_aligned(self):
        rw = yaml.safe_load((ci.ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8'))
        key_exprs = []
        for job_name in ('test', 'lint', 'windows'):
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
            m = re.search(r'python -c "([^"]+)"', key_step['run'])
            self.assertIsNotNone(m, f'{job_name}: missing python -c snippet in rust-cache-key')
            key_exprs.append(m.group(1))
            sh_restore = next(s for s in steps if s.get('id') == 'shader-cache')
            self.assertIn('shader-cache', sh_restore['with']['path'], job_name)
            if job_name == 'windows':
                self.assertIn("SIGNPATH_ENABLED != 'true'", key_step['if'])
                self.assertIn("SIGNPATH_ENABLED != 'true'", rc_step['if'])
                self.assertIn("SIGNPATH_ENABLED != 'true'", sh_restore['if'])
        # All three jobs compute the exact same normalized digest.
        self.assertEqual(len(set(key_exprs)), 1)
        expr = key_exprs[0]
        with tempfile.TemporaryDirectory() as td:
            tmp = pathlib.Path(td)
            cargo_text = (ci.ROOT / 'Cargo.toml').read_text(encoding='utf-8')
            toolchain_text = (ci.ROOT / 'rust-toolchain.toml').read_text(encoding='utf-8')
            (tmp / 'Cargo.toml').write_text(cargo_text, encoding='utf-8')
            (tmp / 'rust-toolchain.toml').write_text(toolchain_text, encoding='utf-8')

            def run_key():
                out = subprocess.run([sys.executable, '-c', expr], cwd=tmp, capture_output=True, text=True, check=True)
                digest = out.stdout.strip()
                self.assertRegex(digest, r'^[0-9a-f]{16}$')
                return digest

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
        for wf_path in ('.github/workflows/nightjar-macos.yml', 'client/.github/workflows/macos.yml',
                        'client/.github/workflows/release.yml'):
            text = (ci.ROOT / wf_path).read_text(encoding='utf-8')
            for line in text.splitlines():
                if 'key: macos-media-' in line:
                    self.assertIn('metal-command-queue.patch', line, f'{wf_path}: {line}')
        for wf_path in ('.github/workflows/nightjar-ios.yml', 'client/.github/workflows/ios.yml'):
            text = (ci.ROOT / wf_path).read_text(encoding='utf-8')
            for line in text.splitlines():
                if 'key: ios-media-' in line:
                    self.assertIn('ios-deps.sh', line, f'{wf_path}: {line}')
                    self.assertIn('metal-command-queue.patch', line, f'{wf_path}: {line}')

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
        self.assertEqual(web_job['if'], lint_job['if'])

        # Windows-only release tests remain in lint; web console checks moved to web-lint.
        lint_runs = '\n'.join(s.get('run', '') for s in lint_job['steps'])
        self.assertIn('python tools/dev.py test-suite rust/release', lint_runs)
        self.assertFalse(any(str(s.get('uses', '')).startswith('actions/setup-node@') for s in lint_job['steps']))
        self.assertFalse(any(s.get('name') == 'Check the web console' for s in lint_job['steps']))

        node_step = next(s for s in web_job['steps'] if str(s.get('uses', '')).startswith('actions/setup-node@'))
        self.assertEqual(node_step['with']['cache-dependency-path'], 'rust/web/package-lock.json')
        web_step = next(s for s in web_job['steps'] if s.get('name') == 'Check the web console')
        self.assertEqual(web_step['working-directory'], 'rust/web')
        for cmd in ('npm ci --no-audit --no-fund', 'npm run check', 'node --test "*.test.mjs"'):
            self.assertIn(cmd, web_step['run'])

        # SignPath wait loop still watches exact job names test and lint.
        wait_step = next(s for s in jobs['windows']['steps'] if s.get('name') == 'Wait for tests and clippy')
        self.assertIn('.name == "test" or .name == "lint"', wait_step['run'])

        # rc, certum, and publish all require web-lint to pass.
        for downstream in ('rc', 'certum', 'publish'):
            self.assertIn('web-lint', jobs[downstream]['needs'], downstream)
            self.assertIn("needs.web-lint.result == 'success'", jobs[downstream]['if'], downstream)


class Watch(unittest.TestCase):
    def runs(self, *items):
        return json.dumps([dict(databaseId=i, workflowName=name, headSha='abc', status=status, conclusion=conclusion,
                                event=event, url=f'https://x/{i}', createdAt='2026-11-18T00:00:00Z',
                                updatedAt='2026-11-18T00:10:00Z') for i, (name, status, conclusion, event) in enumerate(items)])

    def main(self, gh_outputs, *argv):
        calls = []

        def gh(*args, check=True):
            calls.append(args)
            if args[0] == 'run' and args[1] == 'list':
                return gh_outputs.pop(0) if len(gh_outputs) > 1 else gh_outputs[0]
            if args[0] == 'run' and args[1] == 'view':
                return json.dumps(dict(jobs=[dict(name='lint', conclusion='failure'), dict(name='test', conclusion='success')]))
            return ''
        out = io.StringIO()
        with mock.patch.object(ci, 'gh', side_effect=gh), mock.patch.object(ci, 'remote_head', return_value='abc'), \
                mock.patch.object(ci, 'branch_files', getattr(ci.branch_files, 'return_value', None) and ci.branch_files
                                  or mock.Mock(return_value=['rust/core/session/src/lib.rs'])), \
                mock.patch.object(ci.time, 'sleep'), contextlib.redirect_stdout(out):
            code = ci.main(['wip/x', '--poll', '0', *(['--settle', '0'] if '--settle' not in argv else []), *argv])
        return code, out.getvalue(), calls

    def test_passed_runs_exit_zero(self):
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

    def test_an_expected_workflow_that_did_not_run_is_no_pass(self):
        with mock.patch.object(ci, 'branch_files', return_value=['rust/core/session/src/lib.rs', 'tools/dev.py']):
            code, out, _ = self.main([self.runs(('Developer workflow checks', 'completed', 'success', 'push'))])
        self.assertEqual(code, 2, out)
        self.assertIn('Not started: Rubylight Windows', out)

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
        self.assertIn("!contains(inputs.tag, '-')", upload_if)
        self.assertIn("'-rc.'", upload_if)

        release_job = release['jobs']['release']
        self.assertIn('published', release_job['outputs'])
        play_job = release['jobs']['play']
        self.assertEqual(play_job['uses'], './.github/workflows/play.yml')
        self.assertEqual(play_job['secrets'], 'inherit')
        self.assertEqual(play_job['needs'], ['preflight', 'release'])
        self.assertIn("needs.release.outputs.published == 'true'", play_job['if'])
        self.assertIn("!contains(needs.preflight.outputs.version, '-')", play_job['if'])


class MirrorAndReleaseWorkflows(unittest.TestCase):
    def _apple_retry(self, workflow_path, *, release_build):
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
                   head_branch='main', run_attempt=1,
                   conclusion='failure', html_url='https://example.org/run')
        mac = dict(id=7, name='desktop-macos-universal', conclusion='cancelled',
                   runner_name='', steps=[], labels=['macos-26'])
        ios = dict(mac, id=8, name='ios', labels=['xcode-27'])
        message = 'The job was not acquired by Runner of type hosted even after multiple attempts'

        def replay(*jobs, annotation=message, release='skipped', stale=False, latest=42, newer=None, **changes):
            event = dict(run, **changes)
            jobs = [*jobs, dict(name='desktop', conclusion='success')]
            if release_build:
                jobs.append(dict(name='release', conclusion=release))
            responses = {
                'actions/workflows/99/runs?branch=main&event=push&per_page=1': dict(workflow_runs=[dict(id=latest)]),
                'actions/runs/42/jobs?per_page=100': dict(total_count=len(jobs), jobs=jobs),
                'check-runs/7/annotations': [dict(message=annotation)],
                'check-runs/8/annotations': [dict(message=annotation)],
                'actions/runs/42': dict(event, run_attempt=event['run_attempt'] + int(stale)),
                'actions/runs/42/rerun-failed-jobs': {},
            }

            if newer is not None:
                responses['actions/workflows/release.yml/runs?per_page=100'] = dict(workflow_runs=[
                    dict(id=42, run_number=263, head_branch=event['head_branch']),
                    dict(id=43, run_number=264, head_branch=newer),
                ])

            def gh(command):
                self.assertEqual(command[:2], ['gh', 'api'])
                return json.dumps(responses[command[2].removeprefix('repos/test/nightjar/')])

            with tempfile.TemporaryDirectory() as folder:
                path = pathlib.Path(folder) / 'event.json'
                path.write_text(json.dumps(dict(workflow_run=event)))
                with mock.patch.dict(os.environ, GITHUB_EVENT_PATH=str(path), GITHUB_REPOSITORY='test/nightjar'), \
                     mock.patch.object(subprocess, 'check_output', side_effect=gh) as api, \
                     contextlib.redirect_stdout(io.StringIO()), contextlib.suppress(SystemExit):
                    exec(step['run'], {})
            return [c.args[0][2:] for c in api.call_args_list if 'POST' in c.args[0]]

        retry = [['repos/test/nightjar/actions/runs/42/rerun-failed-jobs', '--method', 'POST']]
        self.assertEqual(replay(mac, ios), retry)
        self.assertEqual(replay(), [])
        self.assertEqual(replay(mac, run_attempt=4), [])
        self.assertEqual(replay(mac, stale=True), [])
        self.assertEqual(replay(mac, annotation='Cancelled by user'), [])
        self.assertEqual(replay(mac, dict(ios, conclusion='failure')), [])
        self.assertEqual(replay(dict(mac, runner_name='Mac')), [])
        self.assertEqual(replay(dict(mac, steps=[{}])), [])
        self.assertEqual(replay(dict(mac, labels=['ubuntu-latest'])), [])
        return replay, mac, retry

    def test_retry_only_unassigned_apple_jobs_before_publication(self):
        replay, mac, retry = self._apple_retry('client/.github/workflows/retry-apple-runner.yml', release_build=True)
        self.assertEqual(replay(mac, event='push', head_branch='v7.9.1', run_attempt=3), retry)
        rc = 'v7.9.3-rc.8'
        self.assertEqual(replay(mac, head_branch=rc, newer='main'), retry)
        self.assertEqual(replay(mac, head_branch=rc, newer='v7.9.3-rc.9'), [])
        self.assertEqual(replay(mac, head_branch=rc, newer='v7.9.3'), [])
        self.assertEqual(replay(mac, head_branch=rc, event='push'), [])
        self.assertEqual(replay(mac, head_branch='v7.9.3-beta.1'), [])
        self.assertEqual(replay(mac, release='success'), [])

    def test_retry_unassigned_apple_jobs_on_latest_main_push(self):
        replay, mac, retry = self._apple_retry('.github/workflows/retry-apple-runner.yml', release_build=False)
        self.assertEqual(replay(dict(mac, name='KosmicKrisp on macos-26'), run_attempt=3), retry)
        self.assertEqual(replay(mac, latest=43), [])

    def test_stable_dry_run_requires_both_apple_packages_even_with_override(self):
        workflow = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        steps = workflow['jobs']['release']['steps']
        audit = next(s['run'] for s in steps if s.get('name') == 'Check the release packages')
        script = audit.split("python3 - <<'PY'\n")[1].split('\nPY\n')[0]

        def check(missing='', version='7.9.3', publish='false', override='false'):
            env = dict(VERSION=version, PUBLISH=publish, ALLOW_INCOMPLETE=override)
            with mock.patch.dict(os.environ, env, clear=True), contextlib.redirect_stdout(io.StringIO()), \
                 mock.patch.object(pathlib.Path, 'is_file', lambda p: not (missing and p.name.endswith(missing))), \
                 mock.patch.object(pathlib.Path, 'stat', return_value=mock.Mock(st_size=1)):
                exec(script, {})

        check()
        for suffix in ('macos-universal.dmg', '.ipa'):
            with self.assertRaises(SystemExit):
                check(suffix, override='true')
            with self.assertRaises(SystemExit):
                check(suffix, publish='true')
            check(suffix, publish='true', override='true')
            check(suffix, version='7.9.3-rc.1', publish='true')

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

    def test_mirror_gate_watches_nextest_and_returns_from_function(self):
        mirror = yaml.safe_load((ci.ROOT / '.github/workflows/nightjar-mirror.yml').read_text(encoding='utf-8'))
        gate = next(s['run'] for s in mirror['jobs']['mirror']['steps'] if s.get('id') == 'gate')
        android = gate[gate.index('check nightjar-android.yml'):gate.index('check nightjar-macos.yml')]
        macos = gate[gate.index('check nightjar-macos.yml'):gate.index('check nightjar-ios.yml')]
        self.assertIn('.config/nextest.toml', android)
        self.assertIn('.config/nextest.toml', macos)
        self.assertIn('client/packaging/homebrew', macos)
        body = gate[gate.index('check()'):gate.index('check nightjar-android.yml')]
        self.assertNotIn('exit 0', body)
        self.assertIn('return 1', body)
        loop_body = body[body.index('run="$status $conclusion"'):body.index('done <')]
        self.assertIn('break', loop_body)

    def test_release_homebrew_token_is_masked_via_git_config_and_signing_script_matches(self):
        release_text = (ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8')
        release = yaml.safe_load(release_text)
        pages_steps = release['jobs']['pages-repos']['steps']
        tap_run = next(s['run'] for s in pages_steps if s.get('name') == 'Publish Homebrew Cask to RamazanKara/homebrew-tap')
        self.assertIn('::add-mask::$auth', tap_run)
        self.assertIn('GIT_CONFIG_COUNT=1', tap_run)
        self.assertIn('GIT_CONFIG_KEY_0=', tap_run)
        self.assertIn('GIT_CONFIG_VALUE_0=', tap_run)
        self.assertNotIn('git -c ', tap_run)
        self.assertNotIn(' -c "http.', tap_run)

        sign_ps1 = (ci.ROOT / 'client/scripts/sign-windows-release.ps1').read_text(encoding='utf-8')
        unsigned_marker = 'the desktop, iOS/iPadOS and TV packages (Windows installer and zip; '
        self.assertIn(f"$unsigned = '{unsigned_marker}'", sign_ps1)
        self.assertIn(unsigned_marker, release_text)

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
        release = yaml.safe_load((ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))
        ios_job = release['jobs']['ios']
        self.assertEqual(ios_job['runs-on'], 'xcode-27')
        self.assertEqual(ios_job['env']['IPHONEOS_DEPLOYMENT_TARGET'], '16.0')

    def test_release_workflow_builds_verifies_and_publishes_ios_ipa(self):
        release_text = (ci.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8')
        release = yaml.safe_load(release_text)
        ios_job = release['jobs']['ios']
        self.assertEqual(ios_job['needs'], 'preflight')
        self.assertTrue(ios_job['continue-on-error'])
        ios_runs = '\n'.join(s.get('run', '') for s in ios_job['steps'])
        self.assertIn('package-ios.py --ipa', ios_runs)
        self.assertIn('verify_ios_bundle.py --platform device --arch arm64', ios_runs)
        self.assertIn('nightjar-ios-${VERSION}-arm64.ipa', ios_runs)
        release_job = release['jobs']['release']
        self.assertIn('ios', release_job['needs'])
        publish_run = next(s['run'] for s in release_job['steps'] if s.get('id') == 'publish')
        self.assertIn('ios/nightjar-ios-*.ipa', publish_run)

    def test_rc_workflow_deletes_draft_and_tag_on_dispatch_failure_and_keeps_scripts_synced(self):
        rc_wf = yaml.safe_load((ci.ROOT / 'client/.github/workflows/rc.yml').read_text(encoding='utf-8'))
        last_step = rc_wf['jobs']['rc']['steps'][-1]['run']
        self.assertIn('gh release create', last_step)
        self.assertIn('gh workflow run release.yml', last_step)
        self.assertLess(last_step.index('gh workflow run release.yml'), last_step.rindex('refs/tags/$TAG'))
        self.assertEqual(
            (ci.ROOT / '.github/scripts/rc.mjs').read_bytes(),
            (ci.ROOT / 'client/.github/scripts/rc.mjs').read_bytes(),
        )


def _git(cwd, *args):
    env = dict(os.environ, GIT_AUTHOR_NAME='t', GIT_AUTHOR_EMAIL='t@t',
               GIT_COMMITTER_NAME='t', GIT_COMMITTER_EMAIL='t@t',
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1')
    out = subprocess.run(['git', '-C', str(cwd), *args], env=env, capture_output=True, text=True)
    if out.returncode:
        raise AssertionError(f'git {args}: {out.stderr}')
    return out.stdout.strip()


class NightjarAutomationScripts(unittest.TestCase):
    def test_rc_prune_removes_superseded_failed_draft_and_keeps_full_release(self):
        requests = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                requests.append(('GET', self.path))
                if self.path.startswith('/repos/o/r/releases'):
                    data = [
                        {'id': 1, 'tag_name': 'v6.4.1', 'draft': False, 'prerelease': False, 'created_at': '2026-11-01T00:00:00Z'},
                        {'id': 2, 'tag_name': 'v6.4.2-rc.10', 'draft': False, 'prerelease': True, 'created_at': '2026-11-10T00:00:00Z'},
                        # Failed draft created after rc.10 whose version key sorts below rc.10.
                        {'id': 3, 'tag_name': 'v6.4.2-rc.9', 'draft': True, 'prerelease': True, 'created_at': '2026-11-11T00:00:00Z'},
                    ]
                    raw = json.dumps(data).encode()
                    self.send_response(200)
                    self.send_header('Content-Type', 'application/json')
                    self.send_header('Content-Length', str(len(raw)))
                    self.end_headers()
                    self.wfile.write(raw)
                    return
                self.send_response(404)
                self.end_headers()

            def do_DELETE(self):
                requests.append(('DELETE', self.path))
                self.send_response(204)
                self.end_headers()

            def log_message(self, *_args):
                pass

        srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.addCleanup(srv.server_close)
        self.addCleanup(srv.shutdown)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        env = dict(os.environ, GITHUB_API_URL=f'http://127.0.0.1:{srv.server_address[1]}',
                   GITHUB_REPOSITORY='o/r', GITHUB_TOKEN='tok')
        res = subprocess.run(['node', str(ci.ROOT / 'client/.github/scripts/rc.mjs'), 'prune'],
                             capture_output=True, text=True, env=env, timeout=20)
        self.assertEqual(res.returncode, 0, res.stderr)
        deletes = [p for m, p in requests if m == 'DELETE']
        self.assertEqual(deletes, ['/repos/o/r/releases/3', '/repos/o/r/git/refs/tags/v6.4.2-rc.9'])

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
        threading.Thread(target=srv.serve_forever, daemon=True).start()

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

            pages = root / 'pages'
            pages.mkdir()
            _git(pages, 'init', '-q', '-b', 'gh-pages')
            (pages / 'index.html').write_text('ok\n', encoding='utf-8')
            _git(pages, 'add', '-A')
            _git(pages, 'commit', '-q', '-m', 'seed pages')
            _git(pages, 'remote', 'add', 'origin', str(origin))
            _git(pages, 'push', '-q', 'origin', 'gh-pages')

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
            script = str(ci.ROOT / 'client/.github/scripts/device-results-issue.mjs')
            ok = subprocess.run(['node', script, '--event', str(event), '--today', '2026-11-25'],
                                cwd=str(work), env=env, capture_output=True, text=True, timeout=30)
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
            # main stayed untouched while device-results branch & gh-pages were updated.
            self.assertEqual(_git(origin, 'rev-parse', 'refs/heads/main'), main_before)
            data_tip = _git(origin, 'rev-parse', 'refs/heads/device-results')
            self.assertNotEqual(data_tip, main_before)
            self.assertIn('Pixel Test Device', _git(origin, 'show', f'{data_tip}:site/data/device-results.json'))
            self.assertIn('Pixel Test Device', _git(origin, 'show', 'gh-pages:data/device-results.json'))
            self.assertEqual(len(comments), 1)
            self.assertIn('<!-- device-results-bot -->', comments[0]['body'])
            self.assertTrue(any(p[0].endswith('/issues/99') and p[1]['state'] == 'closed' for p in patches))

            # Now test unexpected push/pages failure posts an explanatory failure comment.
            _git(origin, 'branch', '-D', 'gh-pages')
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
            self.assertEqual(len(comments), 1)
            self.assertIn('<!-- device-results-bot -->', comments[0]['body'])
            self.assertIn('/actions/runs/777', comments[0]['body'])


if __name__ == '__main__':
    unittest.main()
