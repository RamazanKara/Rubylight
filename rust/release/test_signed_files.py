import sys
import contextlib, json, hashlib, io, pathlib, re, tempfile, types, unittest, zipfile
from unittest.mock import patch
import signed_files as sf

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.path.append(str(ROOT / 'client/scripts'))
import signing_logins
BUILD, SIGNED, TEST = 100, 200, 300
COMMIT, VERSION = 'c' * 40, '9.9.9'
BETA, BETA_VERSION = 400, '9.9.10-beta.1'


def made(run, event='workflow_dispatch', **other):
    return {'id': run, 'attempt': 1, 'event': event, 'branch': 'main', 'conclusion': 'success', 'own': True, 'sha': COMMIT, **other}


def digest(content):
    return hashlib.sha256(content).hexdigest()


def package(version=VERSION, body=b'signed'):
    files = {f'rubylight-{version}-windows-x64.zip': b'zip ' + body, f'rubylight-setup-{version}.exe': b'setup ' + body}
    return {**files, 'SHA256SUMS': ''.join(f'{digest(content)}  {name}\n' for name, content in files.items()).encode()}


class GitHub:
    """What GitHub answers: a build, its signed files and their test, all fitting until a test changes them."""

    def __init__(self):
        self.runs = {'rust-windows.yml': [made(BUILD, 'push')], 'signing-check.yml': [made(SIGNED)], 'driver-update.yml': [made(TEST)]}
        self.jobs = {BUILD: dict.fromkeys(['tag', *sf.BUILT], 'success'), TEST: dict.fromkeys(['find', *sf.PARTS], 'success')}
        self.artifacts, self.packed, self.others = {}, {}, {}
        self.package = self.add(sf.PACKAGE, BUILD)
        self.sums = self.keep(SIGNED, package())
        self.trace(TEST, self.sums)

    def add(self, name, run, content=b'', **other):
        number = len(self.packed) + 1
        self.packed[number] = content
        artifact = {'id': number, 'name': name, 'expired': False, 'digest': 'sha256:' + digest(content), **other}
        self.artifacts.setdefault(run, []).append(artifact)
        return artifact

    def keep(self, run, files, build=BUILD):
        packed = io.BytesIO()
        with zipfile.ZipFile(packed, 'w') as out:
            for name, content in files.items():
                out.writestr(name, content)
        self.add(f'signed-files-before-release-{build}', run, packed.getvalue())
        return digest(files['SHA256SUMS'])

    def trace(self, run, sums):
        self.add(f'tested-signed-files-{sums}', run)

    def build(self, run, event='push', **other):
        """One more green build, newer than those there are."""
        self.runs['rust-windows.yml'].insert(0, made(run, event, **other))
        self.jobs[run] = dict.fromkeys(sf.BUILT, 'success')
        self.add(sf.PACKAGE, run)

    def beta(self, **other):
        """The daily beta's run, which built its packages and waits for the signing."""
        self.others['run'] = [made(BETA, 'schedule', path='.github/workflows/beta.yml', conclusion=None) | other]
        self.jobs[BETA] = {'plan': 'success', 'sign': None, **dict.fromkeys(sf.BETA_BUILT, 'success')}
        self.add(sf.PACKAGE, BETA)

    def api(self, path, pick, repository=None):
        if path == f'actions/runs/{BETA}':
            return self.others['run']
        if found := re.fullmatch(r'actions/runs/(\d+)/(jobs|artifacts)', path):
            if found[2] == 'artifacts':
                return self.artifacts.get(int(found[1]), [])
            return [{'name': name, 'conclusion': ended} for name, ended in self.jobs[int(found[1])].items()]
        workflow, query = re.fullmatch(r'actions/workflows/([^/]+)/runs(.*)', path).groups()
        if not query:
            answer = self.others.get((repository, workflow), [])
            if isinstance(answer, Exception):
                raise answer
            return answer
        # Whatever else GitHub may send with main's runs has to be sorted out here.
        return self.runs[workflow]

    def run(self, command, stdout, **options):
        number = re.fullmatch(r'repos/[^/]+/[^/]+/actions/artifacts/(\d+)/zip', command[2])[1]
        stdout.write(self.packed[int(number)])

    def call(self, *arguments):
        def active(repo, workflow):
            other = None if repo == signing_logins.SIGNING_CHECK[0] else repo
            return [r for r in self.api(f'actions/workflows/{workflow}/runs', '', other) if r['status'] != 'completed']
        with (patch.object(signing_logins, 'active', active), patch.object(sf, 'api', self.api), patch.object(sf, 'subprocess', types.SimpleNamespace(run=self.run)),
              contextlib.redirect_stdout(io.StringIO()) as out, contextlib.redirect_stderr(io.StringIO()) as err):
            code = sf.main(list(arguments))
        return code, out.getvalue(), err.getvalue()


FOREIGN = ({'conclusion': 'failure'}, {'conclusion': None}, {'branch': 'wip/x'}, {'own': False}, {'event': 'pull_request'})


class Case(unittest.TestCase):
    def setUp(self):
        self.github = GitHub()

    def refused(self, why, *arguments):
        code, out, err = self.github.call(*arguments)
        self.assertEqual(code, 1, out + err)
        self.assertRegex(err, r'(?m)^::error::.*' + why)
        return out


class Prepared(Case):
    def setUp(self):
        super().setUp()
        hub = self.github
        hub.beta()
        hub.jobs[BETA] = {'plan': 'success', 'reuse': 'success'}
        hub.add(sf.LINUX, BUILD)
        hub.add(sf.NVIDIA, BUILD)
        hub.jobs[BUILD]['nvidia'] = 'success'
        with patch.object(sf, 'api', hub.api):
            pinned = sf.source(COMMIT, True)
        packed = io.BytesIO()
        with zipfile.ZipFile(packed, 'w') as archive:
            archive.writestr('source.json', json.dumps(pinned))
        hub.add(sf.SOURCE, BETA, packed.getvalue())
        self.args = ['before-signing', '--beta', str(BETA), '--keep', '--commit', COMMIT]

    def test_receipt_must_still_match_at_signing(self):
        self.assertEqual(self.github.call(*self.args)[:2], (0, f'{BETA}\n'))
        self.refused('same commit', *self.args[:-1], 'a' * 40)
        self.github.runs['rust-windows.yml'][0]['attempt'] = 2
        self.refused('changed', *self.args)

    def test_foreign_partial_or_duplicate_does_not_count(self):
        for override in (*FOREIGN, {'sha': 'e' * 40}, {'event': 'workflow_dispatch'}):
            with patch.dict(self.github.runs['rust-windows.yml'][0], override):
                self.refused('No green', *self.args)
        for job in sf.BUILT | {'nvidia'}:
            with patch.dict(self.github.jobs[BUILD], {job: 'skipped'}):
                self.refused('Incomplete', *self.args)
        with patch.dict(self.github.package, expired=True):
            self.refused('expired', *self.args)
        self.github.add(sf.PACKAGE, BUILD)
        self.refused('duplicate', *self.args)

    def test_reject_unsafe_and_colliding_artifact_names_before_extraction(self):
        for name in ('../outside', '/signed', 'subdir/package', 'D:\\path', 'SETUP.EXE'):
            packed = io.BytesIO()
            with zipfile.ZipFile(packed, 'w') as archive:
                archive.writestr('setup.exe', b'one')
                archive.writestr(name, b'two')
            data = packed.getvalue()
            with (tempfile.TemporaryDirectory() as work,
                  patch.object(sf.subprocess, 'run', lambda *args, stdout, **kwargs: stdout.write(data))):
                folder = pathlib.Path(work) / 'out'
                with self.assertRaisesRegex(sf.Refused, 'Unexpected artifact path'):
                    sf.download({'id': 42, 'digest': 'sha256:' + digest(data)}, folder)
                self.assertEqual(list(folder.iterdir()), [])

    def test_changed_bytes_fail_before_extraction(self):
        self.github.packed[self.github.package['id']] = b'changed'
        with tempfile.TemporaryDirectory() as work:
            folder = pathlib.Path(work) / 'out'
            self.refused('not what GitHub keeps', 'fetch', str(BETA), sf.PACKAGE, str(folder))
            self.assertFalse(folder.exists())


class Build(Case):
    def test_a_push_or_run_workflow_of_main_counts(self):
        for event in ('push', 'workflow_dispatch'):
            with self.subTest(event):
                self.github.runs['rust-windows.yml'] = [made(BUILD, event)]
                self.assertEqual(self.github.call('build', '--commit', COMMIT)[:2], (0, f'{BUILD}\n'))

    def test_anything_else_is_no_build_of_this_commit(self):
        why = f'main has no finished green build of {COMMIT} .*wait for it; starting another cancels it.*gh workflow run rust-windows.yml --ref main'
        for change in (*FOREIGN, {'event': 'schedule'}, {'sha': 'd' * 40}):
            with self.subTest(change):
                self.github.runs['rust-windows.yml'] = [made(BUILD, 'workflow_dispatch') | change]
                self.refused(why, 'build', '--commit', COMMIT)
        for job in sorted(sf.BUILT):
            for ended in ('skipped', 'failure', None):
                with self.subTest(job=job, ended=ended):
                    self.github = GitHub()
                    self.github.jobs[BUILD][job] = ended
                    self.refused(why, 'build', '--commit', COMMIT)
        for change in ({'expired': True}, {'name': 'butterpollo-driver-probe'}):
            with self.subTest(change):
                self.github = GitHub()
                self.github.package.update(change)
                self.refused(why, 'build', '--commit', COMMIT)

    def test_a_validation_build_is_never_accepted(self):
        # It has the names of a release build, but not its optimisation: every kind of run this accepts must build for release.
        workflow = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        condition = re.search(r'VALIDATION_ONLY: \$\{\{ (.+) \}\}\n', workflow)[1]
        for name, value in (('github.event_name', 'event'), ('github.ref_type', 'kind'), ('github.ref', 'ref'), ('inputs.publish', 'publish'),
                            ('&&', ' and '), ('||', ' or ')):
            condition = condition.replace(name, value)
        condition = re.sub('!(?!=)', ' not ', condition)
        accepted = 0
        for event in ('push', 'workflow_dispatch', 'pull_request', 'schedule'):
            for ref in ('refs/heads/main', 'refs/heads/wip/x', 'refs/heads/x', 'refs/tags/v9.9.9'):
                for publish in (False, True):
                    with self.subTest(event=event, ref=ref, publish=publish):
                        validation = eval(condition, {'startsWith': str.startswith, 'event': event, 'ref': ref, 'publish': publish,
                                                      'kind': 'tag' if ref.startswith('refs/tags/') else 'branch'})
                        self.github.runs['rust-windows.yml'] = [made(BUILD, event, branch=ref.split('/', 2)[2])]
                        if self.github.call('build', '--commit', COMMIT)[0] == 0:
                            accepted += 1
                            self.assertFalse(validation)
                        elif ref == 'refs/heads/wip/x':
                            self.assertTrue(validation)
        self.assertEqual(accepted, 4)

    def test_a_commit_whose_push_run_is_red_is_refused_as_the_tag_refuses_it(self):
        text = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        check = text.split('- name: Check main CI')[1].split('- id: built')[0]
        self.assertEqual(set(re.findall(r'\.conclusion == "(\w+)"', check)), sf.RED)
        self.github.artifacts[SIGNED].clear()
        self.github.build(101, 'workflow_dispatch')
        for ended in sorted(sf.RED):
            with self.subTest(ended):
                self.github.runs['rust-windows.yml'][1]['conclusion'] = ended
                for command in (['build'], ['before-signing', '--keep'], ['before-signing']):
                    self.refused(f"main's run {BUILD} of {COMMIT} ended with {ended}: re-run its failed jobs", *command, '--commit', COMMIT)
        # The newest push run counts, and one that was only cancelled is no fault of the commit.
        self.github.runs['rust-windows.yml'][1]['conclusion'] = 'cancelled'
        self.assertEqual(self.github.call('build', '--commit', COMMIT)[1], '101\n')
        self.github.runs['rust-windows.yml'][1]['conclusion'] = 'failure'
        self.github.build(102)
        self.assertEqual(self.github.call('build', '--commit', COMMIT)[1], '101\n')

    def test_a_cancelled_push_run_can_be_re_run(self):
        self.github.runs['rust-windows.yml'][0]['conclusion'] = 'cancelled'
        again = f"main's run {BUILD} of it was cancelled, often by a later push: it can be re-run, once no other build of main is under way"
        self.refused(f'{again}.*main has no finished green build of {COMMIT}', 'build', '--commit', COMMIT)
        self.github.runs['rust-windows.yml'][0]['conclusion'] = None
        self.assertNotIn('cancelled, often', self.github.call('build', '--commit', COMMIT)[2])

    def test_of_several_builds_the_one_with_signed_files_counts_otherwise_the_first(self):
        [files] = self.github.artifacts[SIGNED]
        self.github.build(101, 'workflow_dispatch')
        self.assertEqual(self.github.call('build', '--commit', COMMIT)[1], f'{BUILD}\n')
        files['name'] = 'signed-files-before-release-101'
        self.assertEqual(self.github.call('build', '--commit', COMMIT)[1], '101\n')
        files['expired'] = True
        self.assertEqual(self.github.call('build', '--commit', COMMIT)[1], f'{BUILD}\n')


class BeforeSigning(Case):
    def test_keeping_takes_exactly_the_named_commit(self):
        self.github.artifacts[SIGNED].clear()
        self.github.build(101, sha='d' * 40)
        for commit, build in ((COMMIT, BUILD), ('d' * 40, 101)):
            with self.subTest(commit):
                code, out, err = self.github.call('before-signing', '--keep', '--commit', commit)
                self.assertEqual((code, out), (0, f'{build}\n'))
                self.assertIn(f'signing the build of {commit}, run {build}', err)
        self.refused('keep needs the commit', 'before-signing', '--keep')
        self.refused('must be its whole SHA', 'before-signing', '--keep', '--commit', COMMIT[:10])
        self.refused('main has no finished green build of e', 'before-signing', '--keep', '--commit', 'e' * 40)

    def test_nothing_is_signed_while_the_push_run_may_still_turn_red(self):
        # Cancelled by a later push, a second build is green, and somebody re-runs the first.
        self.github.artifacts[SIGNED].clear()
        self.github.build(101, 'workflow_dispatch')
        [push] = [run for run in self.github.runs['rust-windows.yml'] if run['event'] == 'push']
        for keep in (['--keep'], []):
            push['conclusion'] = None
            self.refused(f"main's run {BUILD} of {COMMIT} is still under way.*wait for its end", 'before-signing', '--commit', COMMIT, *keep)
            push['conclusion'] = 'cancelled'
            self.assertEqual(self.github.call('before-signing', '--commit', COMMIT, *keep)[:2], (0, '101\n'))

    def test_without_keeping_it_is_mains_newest_build(self):
        self.github.build(101, sha='d' * 40)
        self.assertEqual(self.github.call('before-signing')[:2], (0, '101\n'))

    def test_a_commit_is_not_kept_twice(self):
        again = ('before-signing', '--keep', '--commit', COMMIT)
        [files] = self.github.artifacts[SIGNED]
        self.assertEqual(self.refused(f'signed files of {COMMIT} are kept already: artifact {files["id"]} \\(build {BUILD}\\)[.] ', *again), '')
        # Of any build of the commit, not only of the one that would be signed.
        self.github.build(101, 'workflow_dispatch')
        self.github.keep(SIGNED, package(), 101)
        self.refused(f'artifact {files["id"]} \\(build {BUILD}\\), \\d+ \\(build 101\\)', *again)
        self.github.artifacts[SIGNED].pop()
        # Also when that build was re-run since and isn't green any more.
        for run, ended in ((BUILD, 'cancelled'), (101, 'failure'), (101, None)):
            with self.subTest(run=run, ended=ended):
                [changed] = [made for made in self.github.runs['rust-windows.yml'] if made['id'] == run]
                files['name'] = f'signed-files-before-release-{run}'
                changed['conclusion'] = ended
                self.refused(f'are kept already: artifact {files["id"]} \\(build {run}\\)[.] ', *again)
                changed['conclusion'] = 'success'
        files['name'] = f'signed-files-before-release-{BUILD}'
        # Also of a check that was red in the end.
        self.github.runs['signing-check.yml'][0]['conclusion'] = 'failure'
        self.refused('are kept already', *again)
        self.assertEqual(self.github.call('before-signing', '--commit', COMMIT)[0], 0)
        files['expired'] = True
        self.assertEqual(self.github.call(*again)[0], 0)

    def test_other_runs_are_read_through_the_paginated_guard(self):
        with (patch.object(sf, 'api', side_effect=AssertionError('single page')),
              patch.object(signing_logins, 'active', return_value=[]) as active):
            sf.others()
        self.assertEqual([call.args for call in active.call_args_list],
                         [(repo or signing_logins.SIGNING_CHECK[0], workflow) for repo, workflow in sf.LOGINS])

    def test_no_login_beside_a_run_that_may_log_in_too(self):
        ended = {'id': 1, 'status': 'completed'}
        self.assertEqual(len(sf.LOGINS), 3)
        self.assertIn(('RamazanKara/nightjar', 'release.yml'), sf.LOGINS)
        for place in sf.LOGINS:
            for status in ('queued', 'in_progress', 'waiting', 'pending', 'requested'):
                with self.subTest(place=place, status=status):
                    self.github.others = {place: [ended, {'id': 77, 'status': status}]}
                    self.refused(f'never two logins at once: {place[1]} run 77 is {status}', 'others')
        self.github.others = dict.fromkeys(sf.LOGINS, [ended])
        self.assertEqual(self.github.call('others'), (0, '', ''))

    def test_modern_nightjar_builds_do_not_hold_the_host_before_the_queue(self):
        repo, workflow = sf.LOGINS[0]
        self.github.others[repo, workflow] = [dict(id=77, status='in_progress', head_sha='a' * 40)]
        with patch('signing_logins.coordinated', return_value=True) as ready:
            self.assertEqual(self.github.call('others'), (0, '', ''))
            ready.assert_called_once_with(repo, workflow, 'a' * 40)
            ready.return_value = False
            self.refused('never two logins at once', 'others')

    def test_only_a_nightjar_without_the_new_workflow_has_no_runs_of_it(self):
        gone, later = RuntimeError('[...] ended with 1: gh: Not Found (HTTP 404)'), RuntimeError('[...] ended with 1: gh: HTTP 502')
        build = ('RamazanKara/nightjar', 'release-build.yml')
        self.github.others = {build: gone}
        self.assertEqual(self.github.call('others'), (0, '', ''))
        self.github.others = {build: gone, sf.LOGINS[-1]: [{'id': 77, 'status': 'queued'}]}
        self.refused('never two logins at once: nightjar-mirror.yml run 77', 'others')
        # No other answer that didn't come is a no.
        for place, answer in ((build, later), *((place, answer) for place in sf.LOGINS if place != build for answer in (gone, later))):
            with self.subTest(place=place, answer=str(answer)):
                self.github.others = {place: answer}
                self.assertRaises(RuntimeError, self.github.call, 'others')


class Take(Case):
    def take(self, *more, commit=COMMIT):
        with tempfile.TemporaryDirectory() as folder:
            out = pathlib.Path(folder) / 'signed'
            code, said, err = self.github.call('take', '--commit', commit, '--version', VERSION, '--out', str(out), *more)
            taken = {path.name: path.read_bytes() for path in out.iterdir()} if out.exists() else {}
        return code, said + err, taken

    def refuses(self, why, *more, **options):
        code, said, taken = self.take(*more, **options)
        self.assertEqual((code, taken), (1, {}), said)
        self.assertRegex(said, r'(?m)^::error::.*' + why)

    def replace(self, files):
        """Other kept files, which the driver update test has passed as they are."""
        self.github.artifacts[SIGNED].clear()
        self.github.trace(TEST, self.github.keep(SIGNED, files))

    def test_files_that_fit_are_taken_as_they_are(self):
        for more in ((), ('--build', str(BUILD))):
            code, said, taken = self.take(*more)
            self.assertEqual((code, taken), (0, package()), said)
            self.assertIn(f'signed by Signing check {SIGNED}, tested by Driver update test {TEST}, SHA256SUMS {self.github.sums}', said)

    def test_the_build_must_be_the_one_of_this_commit(self):
        self.refuses('main has no finished green build of d', commit='d' * 40)
        self.refuses(f'the build of {COMMIT} is run {BUILD}, not 101', '--build', '101')

    def test_only_a_green_signing_check_of_main_counts(self):
        for change in FOREIGN:
            with self.subTest(change):
                self.github.runs['signing-check.yml'] = [made(SIGNED) | change]
                self.refuses(f'no Signing check has kept signed files of build {BUILD}')

    def test_files_of_another_build_or_none_are_not_taken(self):
        for name in ('signed-files-before-release-101', 'not-a-release-signed-test-files'):
            with self.subTest(name):
                self.github.artifacts[SIGNED][0]['name'] = name
                self.refuses(f'no Signing check has kept signed files of build {BUILD}')
        self.github.artifacts[SIGNED].clear()
        self.refuses(f'no Signing check has kept signed files of build {BUILD}')

    def test_expired_files_and_a_broken_download_are_not_taken(self):
        [files] = self.github.artifacts[SIGNED]
        files['expired'] = True
        self.refuses('its files are no longer kept')
        files['expired'] = False
        self.github.packed[files['id']] += b'x'
        self.refuses('the download is not what GitHub keeps')

    def test_the_files_must_be_what_their_checksums_say(self):
        zip_name, setup = f'rubylight-{VERSION}-windows-x64.zip', f'rubylight-setup-{VERSION}.exe'
        good = package()
        for files, why in (({**good, setup: b'other'}, f'{setup} is not what SHA256SUMS says'),
                           ({**good, zip_name: b'other'}, f'{zip_name} is not what SHA256SUMS says'),
                           ({**good, 'more.exe': b''}, 'found .*more.exe'),
                           ({name: good[name] for name in (setup, 'SHA256SUMS')}, 'expected rubylight-'),
                           ({**good, 'SHA256SUMS': good['SHA256SUMS'] + b'0  more.exe\n'}, 'lists other files too'),
                           (package('9.9.8'), f'expected one setup of {VERSION}')):
            with self.subTest(why):
                self.replace(files)
                self.refuses(why)

    def test_a_green_driver_update_test_of_exactly_these_files_is_needed(self):
        none = f'no green Driver update test of exactly these files .*Run it on main with signed_run {SIGNED}'
        for change in FOREIGN:
            with self.subTest(change):
                self.github.runs['driver-update.yml'] = [made(TEST) | change]
                self.refuses(none)
        for part in sorted(sf.PARTS):
            for ended in ('failure', 'skipped', None):
                with self.subTest(part=part, ended=ended):
                    self.github = GitHub()
                    self.github.jobs[TEST][part] = ended
                    self.refuses(none)
                    del self.github.jobs[TEST][part]
                    self.refuses(none)
        self.github = GitHub()
        self.github.artifacts[TEST].clear()
        self.refuses(none)
        self.github.trace(TEST, 'f' * 64)
        self.refuses(none)

    def test_a_second_signing_that_was_not_tested_is_passed_over(self):
        self.github.runs['signing-check.yml'].insert(0, made(201))
        self.github.keep(201, package(body=b'untested'))
        code, said, taken = self.take()
        self.assertEqual((code, taken), (0, package()), said)
        self.assertIn('Signing check 201: no green Driver update test', said)

    def test_two_tested_signings_of_one_build_are_for_a_person_to_decide(self):
        self.github.runs['signing-check.yml'].append(made(201))
        self.github.trace(TEST, self.github.keep(201, package(body=b'again')))
        self.refuses(f'Signing checks {SIGNED} and 201 both kept tested files')


class Beta(Case):
    """The daily beta: another build than main's own, and never taken for one."""

    def setUp(self):
        super().setUp()
        self.github.beta()

    def take(self, *which):
        with tempfile.TemporaryDirectory() as folder:
            out = pathlib.Path(folder) / 'signed'
            code, said, err = self.github.call('take', *which, '--out', str(out))
            return code, said + err, {path.name: path.read_bytes() for path in out.iterdir()} if out.exists() else {}

    def test_its_run_names_the_build_to_sign_and_only_once(self):
        ask = ('before-signing', '--keep', '--beta', str(BETA), '--commit', COMMIT)
        self.assertEqual(self.github.call(*ask)[:2], (0, f'{BETA}\n'))
        self.refused("needs the commit its tag points at", *ask[:-2])
        self.refused("needs the commit its tag points at", 'before-signing', *ask[2:])
        self.github.keep(SIGNED, package(BETA_VERSION), BETA)
        self.refused(f'signed files of {COMMIT} are kept already', *ask)

    def test_only_mains_own_daily_beta_with_all_its_packages_counts(self):
        ask = ('before-signing', '--keep', '--beta', str(BETA), '--commit', COMMIT)
        for change in ({'branch': 'wip/x'}, {'own': False}, {'event': 'push'}, {'event': 'pull_request'},
                       {'path': '.github/workflows/rust-windows.yml'}):
            with self.subTest(change):
                self.github.beta(**change)
                self.refused(f'run {BETA} is no daily beta of main', *ask)
        self.github.beta()
        for job in sorted(sf.BETA_BUILT):
            for ended in ('failure', 'skipped', None):
                with self.subTest(job=job, ended=ended):
                    self.github.jobs[BETA][job] = ended
                    self.refused('has no finished green build', *ask)
            self.github.jobs[BETA][job] = 'success'
        for files in self.github.artifacts[BETA]:
            files['expired'] = True
        self.refused('has no finished green build', *ask)

    def test_its_files_need_their_own_signing_and_test(self):
        which = ('--beta', str(BETA), '--version', BETA_VERSION)
        code, said, taken = self.take(*which)
        self.assertEqual((code, taken), (1, {}))
        self.assertIn(f'Run it on main with keep and beta_run {BETA}', said)
        sums = self.github.keep(SIGNED, package(BETA_VERSION), BETA)
        code, said, taken = self.take(*which)
        self.assertEqual((code, taken), (1, {}))
        self.assertIn('no green Driver update test of exactly these files', said)
        self.github.trace(TEST, sums)
        code, said, taken = self.take(*which)
        self.assertEqual((code, taken), (0, package(BETA_VERSION)), said)

    def test_a_full_release_never_takes_a_betas_files(self):
        self.github.trace(TEST, self.github.keep(SIGNED, package(BETA_VERSION), BETA))
        self.assertEqual(self.github.call('build', '--commit', COMMIT)[1], f'{BUILD}\n')
        code, said, taken = self.take('--commit', COMMIT, '--version', VERSION)
        self.assertEqual((code, taken), (0, package()), said)


class Sums(unittest.TestCase):
    def test_a_test_machine_gets_the_files_the_test_names(self):
        with tempfile.TemporaryDirectory() as folder:
            for name, content in package().items():
                (pathlib.Path(folder) / name).write_bytes(content)
            expected = digest(package()['SHA256SUMS'])
            for arguments, code, text in (([], 0, expected), (['--expect', expected], 0, expected),
                                          (['--expect', 'f' * 64], 1, 'other signed files than expected'),
                                          (['--expect', ''], 1, 'other signed files than expected')):
                with self.subTest(arguments), contextlib.redirect_stdout(io.StringIO()) as said, contextlib.redirect_stderr(said):
                    self.assertEqual(sf.main(['sums', folder, *arguments]), code)
                self.assertIn(text, said.getvalue())

    def test_the_workflows_use_the_names_this_looks_for(self):
        text = {name: (ROOT / f'.github/workflows/{name}.yml').read_text(encoding='utf-8') for name in ('signing-check', 'driver-update')}
        self.assertIn(f'          name: {sf.KEPT}${{{{ env.BUILD }}}}\n', text['signing-check'])
        self.assertIn('          "BUILD=$run" >> $env:GITHUB_ENV\n', text['signing-check'])
        self.assertIn(f'          name: {sf.TESTED}${{{{ needs.find.outputs.sums }}}}\n', text['driver-update'])
        self.assertIn(f'select(startswith("{sf.KEPT}"))', text['driver-update'])
        self.assertIn('signed_files.py sums candidate --expect $env:SUMS\n', text['driver-update'])
        for flow in text.values():
            self.assertNotIn('not-a-release', flow)


if __name__ == '__main__':
    unittest.main()
