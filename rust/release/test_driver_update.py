import contextlib, io, json, os, pathlib, re, shutil, subprocess, sys, tempfile, threading, time, types, unittest, zipfile
from unittest.mock import patch
import yaml
import driver_update as du

ROOT = pathlib.Path(__file__).resolve().parents[2]
WORKFLOW = '.github/workflows/driver-update.yml'
POPEN = subprocess.Popen


def workflow(name):
    return yaml.safe_load((ROOT / name).read_text(encoding='utf-8'))


class Names(unittest.TestCase):
    def test_no_function_hides_another_one_behind_a_name_of_its_own(self):
        # update() runs on GitHub's Windows only: there a hidden name ended all three update parts at once.
        functions = {name: f.__code__ for name, f in vars(du).items() if isinstance(f, types.FunctionType)}
        for name, code in functions.items():
            own = set(code.co_varnames[code.co_argcount:]) | set(code.co_cellvars)
            self.assertEqual(own & functions.keys(), set(), name)


class Reading(unittest.TestCase):
    def test_driver_versions_compare_as_numbers(self):
        self.assertGreater(du.version('8.0.1.8500'), du.version('8.0.1.999'))
        self.assertGreater(du.version('8.0.2.1'), du.version('8.0.1.8500'))
        inf = '[Version]\r\nDriverVer = 12/22/2026,8.0.1.8523\r\n; DriverVer = 01/01/2026,1.0.0.0\r\n'
        for encoding in ('utf-8', 'utf-8-sig', 'utf-16'):
            self.assertEqual(du.inf_version(inf.encode(encoding)), '8.0.1.8523', encoding)

    def test_the_version_is_the_hosts_and_the_publishers_are_the_drivers_own(self):
        lock = '[[package]]\nname = "butterpollo-audio"\nversion = "1.0.0"\n\n[[package]]\nname = "butterpollo"\nversion = "8.0.2"\n'
        self.assertEqual(du.locked_version(lock), '8.0.2')
        self.assertEqual(du.locked_version(lock.replace('\n', '\r\n')), '8.0.2')
        listed = ('Microsoft PnP Utility\n\nPublished Name:     oem9.inf\nOriginal Name:      other.inf\nSigner Name:        Microsoft\n\n'
                  'Published Name:     oem12.inf\nOriginal Name:      rubylight_vgamepad.inf\nSigner Name:        Somebody\n\n'
                  'Published Name:     oem14.inf\nOriginal Name:      rubylight_vdisplay.inf\nSigner Name:        \nAttributes:         Legacy\n')
        self.assertEqual(du.driver_publishers(listed), {'gamepad': {'Somebody'}, 'display': {''}})

    def test_setup_log_problems_are_its_warnings_errors_and_notes(self):
        log = ('[   0.001] Rubylight setup 8.0.1 (unix time 1)\n[   0.410] warning: a device was skipped\n'
               '[  12.000] note: The service name could not be updated\n[  13.250] exit code 3010\n'
               '[  13.251] no warning: here\n')
        self.assertEqual(du.setup_problems(log), ['warning: a device was skipped', 'note: The service name could not be updated'])
        self.assertEqual(du.setup_problems(log, (r'device was skipped', r'^note: The service')), [])
        self.assertEqual(du.restart_reasons(log), ['[  13.250] exit code 3010'])

    def test_host_log_problems_leave_out_what_the_earlier_version_logged_too(self):
        old = '2026-12-22T01:00:00.000001Z  WARN butterpollo_x: sink 4 of 12 is gone\n'
        log = (old + '2026-12-22T02:00:00.000001Z  INFO butterpollo: started\n'
               '2026-12-22T02:00:01.000001Z  WARN butterpollo_x: sink 7 of 9 is gone\n'
               '2026-12-22T02:00:02.000001Z  WARN butterpollo: no graphics adapter yet; streams wait\n'
               '2026-12-22T02:00:03.000001Z ERROR butterpollo_y: driver lost\n  a second line\n')
        known = [line.split(' ', 1)[1] for line in du.host_problems(old, expected=())]
        self.assertEqual(du.host_problems(log, '2026-12-22T01:30:00.000000', known), ['ERROR butterpollo_y: driver lost'])
        self.assertEqual(len(du.host_problems(log)), 3)
        self.assertEqual(du.host_problems(log, levels=('ERROR',)), ['ERROR butterpollo_y: driver lost'])

    def test_only_a_missing_graphics_card_excuses_a_codec(self):
        line = ('2026-12-22T02:00:00.000001Z  WARN butterpollo_stream::state::codec_probe: codec not advertised codec="HEVC" '
                'reason=HEVC encoding is not available: the encoder driver refused it.')
        missing = ' Rubylight needs an AMD Radeon, NVIDIA or Intel graphics card, and Windows lists no graphics card with a working driver on this PC.'
        self.assertEqual(du.host_problems(line + missing), [])
        self.assertEqual(len(du.host_problems(line)), 1)

    def test_a_server_without_the_xbox_driver_is_no_fault_but_an_old_gamepad_driver_is(self):
        source = (ROOT / 'rust/host/stream/src/gamepad_driver.rs').read_text(encoding='utf-8')
        said = re.findall(r'"(The virtual controller type is an Xbox One [^"]+)"', source)
        self.assertEqual(len(said), 2)
        problems = [du.host_problems(f'2026-12-31T14:17:00.000000Z  WARN butterpollo_session::session::warnings: {text} code="gamepad_xbox_unseen"\n')
                    for text in said]
        self.assertEqual([len(found) for found in problems], [0, 1])

    def test_a_driver_rises_to_the_candidates_version(self):
        kit, new = '10.0.28000.2526', '8.1.0.8540'
        self.assertTrue(du.rose('8.0.2', 'display', '8.0.2.8537', new, new))
        self.assertFalse(du.rose('8.0.2', 'display', new, new, new), 'the version stayed')
        self.assertFalse(du.rose('8.0.2', 'display', '8.0.2.8537', '8.0.2.8538', new), "not the candidate's")
        # 7.9.7's display driver bears the driver kit's version; nothing else may start higher.
        self.assertTrue(du.rose('7.9.7', 'display', kit, new, new))
        self.assertFalse(du.rose('7.9.7', 'display', kit, kit, new), 'the old driver stayed')
        self.assertFalse(du.rose('7.9.7', 'gamepad', kit, new, new))
        self.assertFalse(du.rose('8.0.2', 'display', kit, new, new))

    def test_leftovers_name_only_what_is_new(self):
        before = {'services': ['a', 'b'], 'files': ['x']}
        after = {'services': ['b', 'ApolloService'], 'files': ['x'], 'tasks': ['t']}
        self.assertEqual(du.leftovers(before, after), ['services: ApolloService', 'tasks: t'])

    def test_the_older_installer_is_a_pinned_one_and_versions_compare_by_release(self):
        self.assertEqual(du.old_version('rubylight-setup-8.0.1.exe'), '8.0.1')
        for name in ('rubylight-setup-7.9.6.exe', 'setup-8.0.1.exe', 'rubylight-setup-8.0.1-rc.39.exe'):
            with self.assertRaises(ValueError, msg=name):
                du.old_version(name)
        for digest in du.OLD.values():
            self.assertRegex(digest, r'^[0-9a-f]{64}$')
        self.assertEqual(len(set(du.OLD.values())), len(du.OLD))
        for new in ('8.1.0', '8.1.0-rc.4'):
            for old in ('7.9.7', '8.0.0', '8.0.1', '8.0.2'):
                self.assertTrue(du.newer(new, old), (new, old))
        self.assertFalse(du.newer('8.0.2', '8.1.0'))
        self.assertTrue(du.newer('8.0.10', '8.0.9'))
        self.assertFalse(du.newer('8.0.2', '8.0.2'))

    def test_half_replaced_files_and_setups_work_folder_are_no_program_files(self):
        half = r'assets\web\.butterpollo-new-77-1700000000000000000'
        aside = '.butterpollo-old-77-1700000000000000001-0'
        files = {'butterpollo.exe': '1', half: '2', aside: '3', r'.staging\transaction-1-2\previous\butterpollo.exe': '4',
                 r'.staging\.butterpollo-new-1-2': '5', '.butterpollo-new-notes.txt': '6'}
        self.assertEqual(sorted(du.program_files(files)), ['.butterpollo-new-notes.txt', 'butterpollo.exe'])
        self.assertEqual(du.half_replaced(files), sorted([aside, half]))
        # The names are the ones the program gives them.
        source = (ROOT / 'rust/core/src/update_files.rs').read_text(encoding='utf-8')
        for name in ('.butterpollo-new-', '.butterpollo-old-'):
            self.assertIn(f'parent.join(format!("{name}{{id}}"))', source)


    def test_an_access_list_says_whom_it_lets_in(self):
        for sddl, who in (('O:BAG:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)', {'SY', 'BA'}),
                          ('O:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)S:AI(AU;SA;FA;;;WD)', {'SY', 'BA', 'BU'}),
                          ('D:(D;;FA;;;WD)(A;ID;FR;;;S-1-5-21-7)', {'S-1-5-21-7'})):
            self.assertEqual(du.allowed(sddl), who, sddl)
        with self.assertRaises(ValueError):
            du.allowed('O:BAG:SY')
        private = (pathlib.Path(du.__file__).parents[2] / 'rust/core/session/src/private_files.rs').read_text(encoding='utf-8')
        lists = [re.search(rf'const {name}: [^=]+= \[([^\]]+)\]', private)[1] for name in ('FILES', 'FOLDERS')]
        self.assertIn('work-windows-changes.json', du.PRIVATE)
        self.assertIn('workstation-accounts.json', du.PRIVATE)
        self.assertEqual(tuple(re.findall(r'"([^"]+)"', ' '.join(lists))), du.PRIVATE)


class Report(unittest.TestCase):
    def test_an_error_fails_its_step_and_only_a_needed_step_stops_the_run(self):
        with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ), patch('builtins.print'), \
                patch('traceback.print_exc'):
            os.environ.pop('GITHUB_STEP_SUMMARY', None)
            report = du.Report(pathlib.Path(folder) / 'evidence')
            self.assertEqual(report.finish(), 1, 'a run that checked nothing')
            report.check('fine', True)
            self.assertEqual(report.finish(), 0)
            with report.step('first'):
                raise ValueError('broken')
            with self.assertRaises(du.Stop), report.step('second', needed=True):
                report.check('a | b', False)
            with report.step('third', needed=True):
                pass
            self.assertEqual([row[:2] for row in report.rows], [('fine', True), ('first', False), ('a | b', False)])
            self.assertEqual(report.finish(), 1)
            self.assertIn(r'a \| b', (report.folder / 'result.md').read_text(encoding='utf-8'))

    def test_a_windows_without_xinput_fails_or_is_listed_as_not_tested(self):
        name = 'Update: XInput shows the controller to games'
        with tempfile.TemporaryDirectory() as folder, patch.dict(os.environ), patch('builtins.print') as said:
            summary = pathlib.Path(folder) / 'summary.md'
            os.environ['GITHUB_STEP_SUMMARY'] = str(summary)
            there, missing = pathlib.Path(folder) / 'xinputhid.inf', pathlib.Path(folder) / 'xinput1_4.dll'
            there.touch()
            for without, files, can, rows, code in (
                    (False, (there, there), True, [], 0),
                    # The option hides nothing once the files are there.
                    (True, (there, there), True, [], 0),
                    (False, (there, missing), False, [(name, False)], 1),
                    (True, (there, missing), False, [(name, None)], 0)):
                report = du.Report(pathlib.Path(folder) / 'evidence')
                test = types.SimpleNamespace(report=report, check=report.check, without_xinput=without)
                with patch.object(du, 'XINPUT_FILES', tuple(map(str, files))):
                    self.assertEqual(du.Test.xinput(test, 'Update'), can)
                self.assertEqual([row[:2] for row in report.rows], rows)
                self.assertTrue(all(str(missing) in row[2] and str(there) not in row[2] for row in report.rows))
                if rows == [(name, None)]:
                    self.assertEqual(report.finish(), 1, 'a run that only left something out')
                    self.assertIn(f'**{name}: NOT TESTED: this Windows lacks {missing}**', summary.read_text(encoding='utf-8'))
                    self.assertIn('| ⚠️ |', (report.folder / 'result.md').read_text(encoding='utf-8'))
                    self.assertTrue(any('::warning::NOT TESTED' in str(call) for call in said.call_args_list))
                report.check('something else', True)
                self.assertEqual(report.finish(), code)

    def test_it_refuses_every_pc_but_a_github_runner(self):
        env = {k: v for k, v in os.environ.items() if k not in ('GITHUB_ACTIONS', 'RUNNER_ENVIRONMENT')}
        for extra in ({}, {'GITHUB_ACTIONS': 'true', 'RUNNER_ENVIRONMENT': 'self-hosted'}):
            done = subprocess.run([sys.executable, str(ROOT / 'rust/release/driver_update.py'), 'fresh', '--candidate', '.'],
                                  env={**env, **extra}, capture_output=True, text=True)
            self.assertEqual(done.returncode, 2, done.stderr)
            self.assertIn('only a GitHub-hosted Windows runner', done.stderr)

    def test_a_controller_raw_input_does_not_see_stays_failed_and_names_the_filter(self):
        for detail, said in (('FAILED: Controller: nothing arrived from its virtual device in 30 s', True),
                             ('FAILED: Mouse: nothing arrived from its virtual device in 30 s', False), ('PASSED', False)):
            with tempfile.TemporaryDirectory() as folder, patch.object(du, 'both_devices_run'):
                report, output = du.Report(pathlib.Path(folder) / 'evidence'), io.StringIO()
                test = types.SimpleNamespace(report=report, step=report.step)
                test.input = lambda label, *options: report.check(label, detail == 'PASSED', detail)
                with contextlib.redirect_stdout(output):
                    du.input_only(test)
                self.assertEqual(du.RAW_INPUT_DEAD in output.getvalue(), said, detail)
                self.assertEqual(all(passed for _, passed, _ in report.rows), detail == 'PASSED')

    def test_the_part_for_a_real_pc_only_reads_input_and_cannot_leave_xinput_out(self):
        source = (ROOT / 'rust/release/driver_update.py').read_text(encoding='utf-8')
        body = source.split('def input_only(test):')[1].split('\ndef ')[0]
        for word in ('run_setup', 'pnputil', 'as_system', 'StandardUser', 'stand_in'):
            self.assertNotIn(word, body)
        done = subprocess.run([sys.executable, str(ROOT / 'rust/release/driver_update.py'), 'input', '--candidate', '.',
                               '--without-xinput'], capture_output=True, text=True)
        self.assertEqual(done.returncode, 2, done.stderr)
        self.assertIn('XInput is what it is for', done.stderr)


class Pc:
    """A PC whose setup, service and drivers only move files and notes about. The whole of update() and fresh() runs
    against it, so that a wrong name, path or return value shows here and not after the build on GitHub."""
    NEW = '99.0.0'  # newer than every version in OLD, for good
    INFS = {'gamepad': 'drivers/gamepad.inf', 'display': 'drivers/display.inf'}
    INSTANCES = {'gamepad': r'ROOT\SYSTEM\0001', 'display': r'ROOT\DISPLAY\0000'}

    def __init__(self, root, old='8.0.1', **faults):
        self.root, self.OLD, self.faults, self.cards = root, old, faults, {}
        self.system32 = root / 'System32'
        self.system32.mkdir()
        (self.system32 / 'version.dll').write_text('a library')
        self.install, self.profile, self.portable = root / 'Rubylight', root / 'config', root / 'portable'
        self.version, self.running, self.host, self.drivers = None, False, None, {}
        self.updates, self.logs, self.killed, self.before = 0, 0, threading.Event(), {}
        self.clients, self.apps = {}, [{'name': 'Desktop', 'cmd': ''}]
        self.old_setup = root / f'rubylight-setup-{self.OLD}.exe'
        self.old_setup.write_text('the published one')
        self.candidate = root / 'candidate'
        self.candidate.mkdir()
        (self.candidate / f'rubylight-setup-{self.NEW}.exe').write_text('the candidate')
        with zipfile.ZipFile(self.candidate / 'butterpollo-rust-release.zip', 'w') as package:
            for name, text in self.package(self.NEW).items():
                package.writestr(f'Rubylight/{name}', text)
            package.writestr('Rubylight/licenses/Cargo.lock', f'name = "butterpollo"\nversion = "{self.NEW}"\n')
        # What the real one prints, without a driver.
        (self.candidate / 'installed_driver_probe.exe').write_text(
            'import sys\nif "--restart" in sys.argv:\n    print("READY", flush=True)\n    assert input() == "GONE"\n'
            'print("PASSED")\n')

    def package(self, version):
        # The first ones are the same in every version, as in the real packages.
        files = {f'assets/{number}.png': 'a picture' for number in range(4)}
        files |= {f'butterpollo{part}.exe': f'{part} {version}' for part in ('', '-service', '-setup')}
        number = f'{self.OLD if "same_hour" in self.faults else version}.7'
        infs = {inf: f'DriverVer = 12/22/2026,{number}\n' for inf in self.INFS.values()}
        return {**files, **infs, 'uninstall.exe': f'setup {version}', **{f'{n}.dll': f'{n} {version}' for n in range(5)}}

    def log(self, text):
        self.logs += 1
        (self.root / 'temp' / f'butterpollo-setup-{self.logs}.log').write_text(f'[  0.1] {text}\n')

    def record(self, phase, **more):
        (self.profile / 'update-result.json').write_text(json.dumps({'phase': phase, 'version': self.NEW, **more}))

    def write(self, files, wait=lambda: False):
        for name, text in files.items():
            if wait():
                (self.install / f'{name}.butterpollo-new-7-1').write_text('hal')
                return False
            (self.install / name).parent.mkdir(parents=True, exist_ok=True)
            (self.install / 'next').write_bytes(text.encode())  # As the package has it, on Windows too.
            for attempt in range(50):
                try:
                    os.replace(self.install / 'next', self.install / name)
                    break
                except PermissionError:  # On Windows, while somebody else has the file open, as a virus scanner may.
                    if attempt == 49:
                        raise
                    time.sleep(.01)
        return True

    def start(self, version):
        if version == self.NEW:
            for folder in ('credentials', 'networks', 'backups', 'crashes'):
                (self.profile / folder).mkdir(exist_ok=True)
            (self.profile / 'port.conf').write_text('port = 47989')
        self.version, self.running, self.host = version, True, version
        (self.profile / 'credentials').mkdir(parents=True, exist_ok=True)
        (self.profile / 'logs').mkdir(exist_ok=True)
        for name in ('credentials/cacert.pem', 'credentials/cakey.pem', 'logs/butterpollo.log'):
            (self.profile / name).write_text(name)

    def installs(self, version):
        self.write(self.package(version))
        self.start(version)
        self.drivers = dict.fromkeys(self.INSTANCES, f'{version}.7')
        return 0

    def update(self):
        """The candidate's setup. The first two times it takes long enough to be ended."""
        self.updates += 1
        slow = lambda seconds: self.updates < 3 and self.killed.wait(seconds)
        self.killed.clear()
        self.before = {name: (self.install / name).read_text() for name in self.package(self.OLD)}
        self.running, self.host = False, None
        self.record('installing', backup='there')
        if not self.write(self.package(self.NEW), lambda: slow(.05)):
            return 1
        self.record('installing', backup='there', drivers_started=True)
        for name in ('display', 'gamepad'):
            self.drivers[name] = f'{self.NEW}.7'
            if slow(3):
                return 1
        for half in self.install.glob('*.butterpollo-new-*'):
            half.unlink()
        self.start(self.NEW)
        self.record('installed', error=None, **({'drivers_failed': {'gamepad': 'older'}} if 'behind' in self.faults else {}))
        self.log('updated')
        return 0

    def as_system(self, command, timeout=600):
        words = list(map(str, command))
        if words[1:3] == ['--quiet', '--update']:
            assert words[0].endswith(f'rubylight-setup-{self.NEW}.exe') and words[3:] == ['--install-dir', str(self.install)]
            return self.update()
        if words[0] == 'reg.exe':
            key = words[2].rsplit('\\', 1)[1]
            if words[1] == 'delete':
                del self.cards[key]
            else:
                self.cards.setdefault(key, {})[words[4]] = words[8]
            return 0
        assert words == [str(self.install / 'uninstall.exe'), '--repair-drivers'], words
        self.log('repaired')
        return self.installs(self.version)

    def run(self, command, timeout=300, ok=(0,), **options):
        words = [command] if isinstance(command, str) else list(map(str, command))
        program, rest, code, said = pathlib.PurePath(words[0]).name, words[1:], 0, ''
        if program == 'taskkill':
            (self.killed.set if rest[-1] == f'rubylight-setup-{self.NEW}.exe' else self.stop)()
        elif program == 'pnputil':
            self.drivers = {name: version for name, version in self.drivers.items() if self.INSTANCES[name] != rest[1]}
        elif program == self.old_setup.name:
            vendors = ''.join(card['MatchingDeviceId'] for card in self.cards.values())
            encodes = 'VEN_1002' in vendors and (self.system32 / 'amfrt64.dll').is_file()
            if not (encodes if self.OLD == '7.9.7' else vendors):
                self.log('error: This PC cannot run Rubylight')
                code = 1
            elif self.version and self.version != self.OLD:
                self.log(f'Rubylight {self.version} is newer than this installer ({self.OLD}).')
                code = 1
            else:
                back = self.updates > 0
                self.log('warning: a driver was left as it is' if back and 'warns' in self.faults else 'installed')
                self.installs(self.OLD)
        elif words == ['the entry in Apps'] or '--uninstall' in rest:
            self.log('removed')
            shutil.rmtree(self.install)
            self.version, self.running, self.host = None, False, None
            if '--remove-drivers' in rest:
                self.drivers = {}
        elif rest in (['--quiet'], ['--repair', '--quiet']):
            self.log('installed')
            self.installs(self.NEW)
        elif rest == ['--diagnostics']:
            said = json.dumps({'virtual_display_driver': True, 'virtual_display_status': {}})
        elif rest[:1] == ['--creds']:
            said = f'saved in {self.profile}'
        else:
            raise AssertionError(words)
        assert ok is None or code in ok, words
        return types.SimpleNamespace(returncode=code, stdout=said, stderr='')

    def stop(self):
        self.host = None

    def powershell(self, script, **options):
        if 'QuietUninstallString' in script:
            return 'the entry in Apps\n'
        if 'Get-Acl' in script:
            users = '(A;;0x1200a9;;;BU)' if 'port.conf' in script or 'open' in self.faults and 'sunshine.conf' in script else ''
            return f'O:SYD:P(A;;FA;;;SY)(A;;FA;;;BA){users}\n'
        assert script == 'Start-Service ApolloService', script
        self.write(self.before)
        said = json.loads((self.profile / 'update-result.json').read_text())
        if 'forgets' in self.faults:
            said.pop('drivers_started', None)
        self.record(**{**said, 'phase': 'rolled_back', 'error': 'it did not finish'})
        self.start(self.OLD)
        return ''

    def devices(self):
        return {name: {'instance': self.INSTANCES[name], 'status': 'OK', 'version': version}
                for name, version in self.drivers.items()}

    def driver_in_use(self, instance):
        return next(self.drivers[name] for name in self.INSTANCES if self.INSTANCES[name] == instance), True

    def popen(self, command, **options):
        if command[0].endswith('installed_driver_probe.exe'):
            # The older driver, after the way back.
            broken = ['-c', 'print("FAILED: no controller")'] if self.version == self.OLD and 'deaf' in self.faults else command
            return POPEN([sys.executable, *(broken[-2:] if broken is not command else command)], **options)
        self.start_portable(command[0])

    def start_portable(self, program, *rest):
        profile = self.portable / 'config' if (self.portable / 'config').exists() else self.root / 'user'
        (profile / 'logs').mkdir(parents=True)
        (profile / 'logs' / 'butterpollo.log').write_text('')
        self.host = self.NEW

    def console(self, user, password, create=False):
        """The console, signed in to: as much of it as Saved uses."""
        conf = self.profile / 'sunshine.conf'

        def get(path):
            if path == '/api/apps':
                return {'apps': self.apps}
            assert path == '/api/config', path
            text = conf.read_text() if conf.exists() else 'updates = tell_me'
            return dict(re.findall(r'(?m)^(\w+) = (.*)$', text))

        def post(path, data):
            if path == '/api/config':
                conf.write_text(''.join(f'{key} = {value}\n' for key, value in data.items()))
            elif path == '/api/apps':
                self.apps = [*self.apps, {'name': data['name'], 'cmd': data['cmd']}]
            else:
                assert path == '/api/clients/update', path
                self.clients[data['uuid']] = {**self.clients[data['uuid']], 'perm': data['perm']}

        assert self.running and user == 'test' and not create
        return types.SimpleNamespace(get=get, post=post, devices=lambda: dict(self.clients))

    def device(self, folder):
        assert folder.is_dir()
        return types.SimpleNamespace(
            pair=lambda console, name: self.clients.update({'u1': {'uuid': 'u1', 'name': name, 'perm': 0}}),
            reads_apps=lambda: self.running and bool(self.clients))

    def play(self, part):
        """Runs one part of the test and returns its rows as {check: passed}."""
        for folder in ('temp', 'config', 'Rubylight'):
            (self.root / folder).mkdir()
        report = du.Report(self.root / 'driver-update' / 'evidence')
        user = types.SimpleNamespace(NAME='somebody', profile=self.root / 'user', start=self.start_portable)
        with patch('builtins.print'), patch('traceback.print_exc'), patch.object(tempfile, 'tempdir', str(self.root / 'temp')), \
                patch.object(du.subprocess, 'Popen', self.popen), patch.multiple(
                    du, INSTALL=self.install, SYSTEM32=self.system32, PROFILE=self.profile, PORTABLE=self.portable, INFS=self.INFS,
                    OLD={self.OLD: du.sha256(self.old_setup)}, as_system=self.as_system, run=self.run, powershell=self.powershell,
                    service=lambda: 'Running' if self.running else 'Stopped' if self.version else '',
                    host_version=lambda: self.host, devices=self.devices, driver_in_use=self.driver_in_use,
                    publishers=lambda: {'gamepad': {'us'}, 'display': {'us'}}, driver_signers=lambda folder, label: None,
                    snapshot=lambda: {'services': [], 'certificates': [], 'packages': []},
                    end_driver_process=lambda: '7', StandardUser=lambda: user,
                    Console=self.console, Device=self.device):
            test = du.Test(report, self.candidate, signed=True, without_xinput=True)
            try:
                du.update(test, self.old_setup) if part == 'update' else du.fresh(test)
            except du.Stop as stopped:
                report.check(f'stopped after {stopped}', False)
        assert list(self.cards) == ['0099'] and not (self.system32 / 'amfrt64.dll').exists(), 'a stand-in stayed'
        return {name: (passed, detail) for name, passed, detail in report.rows}


class DryRun(unittest.TestCase):
    def failed(self, part, **faults):
        with tempfile.TemporaryDirectory() as folder:
            self.rows = Pc(pathlib.Path(folder), **faults).play(part)
        return {name: detail for name, (passed, detail) in self.rows.items() if passed is False}

    def test_it_updates_from_every_published_version_of_this_series(self):
        # The current version joins once it is out, and must be there before the next one.
        last_before = {'8': '7.9.7'}  # the last version of the series before, for each series
        current = re.search(r'(?m)^version = "([\d.]+)', (ROOT / 'Cargo.toml').read_text('utf-8'))[1]
        series = current.split('.')[0]
        dates = json.loads((ROOT / 'www' / 'src' / 'docs' / 'release-dates.json').read_text('utf-8'))
        published = {name for name in dates['rubylight'] if re.fullmatch(series + r'\.\d+\.\d+', name)}
        self.assertIn(series, last_before, f'name the last version before {series}.0.0 here')
        self.assertEqual(set(du.OLD) | {current}, published | {last_before[series], current})

    def test_the_whole_update_and_the_way_back_go_through(self):
        # 7.9.7's setup refuses a PC without an AMD or NVIDIA card, whenever it runs.
        for old in du.OLD:
            with self.subTest(old=old):
                self.assertEqual(self.failed('update', old=old), {})
                self.assertGreater(len(self.rows), 100)
                for name in ('Cut off: it was in the middle', f"Cut off: every program file is {old}'s again",
                             f"Cut off at the drivers: every program file is {old}'s again",
                             'Cut off at the drivers: the settings are kept', 'the older installer refuses',
                             'Back: controller, keyboard, mouse and touchpad arrive', 'Back: the settings are kept'):
                    self.assertIn(name, self.rows)

    def test_a_fresh_installation_and_the_portable_package_go_through(self):
        self.assertEqual(self.failed('fresh'), {})
        self.assertIn("--creds saves in the installed host's profile", self.rows)

    def test_a_rollback_that_forgets_the_drivers_and_a_way_back_with_a_warning_or_without_input_fail(self):
        failed = self.failed('update', forgets=True, warns=True, deaf=True)
        self.assertEqual(sorted(failed), ["Back: 8.0.1's setup warns of nothing it did not warn of at first",
                                          'Back: controller, keyboard, mouse and touchpad arrive',
                                          'Cut off at the drivers: controller, keyboard, mouse and touchpad arrive',
                                          'Cut off at the drivers: the record tells that the drivers may be newer'])

    def test_an_update_that_left_a_driver_behind_fails(self):
        failed = self.failed('update', behind=True)
        self.assertEqual(list(failed), ['the update is recorded as installed', 'stopped after Update'], failed)

    def test_a_candidate_with_the_published_drivers_number_stops_at_once_and_says_why(self):
        failed = self.failed('update', same_hour=True)
        self.assertEqual(list(failed), ["the candidate's drivers have another number than 8.0.1's", 'stopped after Install 8.0.1'])
        self.assertIn('build the candidate again', failed["the candidate's drivers have another number than 8.0.1's"])

    def test_a_wrong_access_list_fails_its_step(self):
        self.assertEqual(list(self.failed('update', open=True)), [
            f'{when}: sunshine.conf is for SYSTEM and administrators' for when in ('Update', 'Repair drivers', 'Repair')])

    def test_the_host_log_is_the_one_of_the_profile_in_use(self):
        with tempfile.TemporaryDirectory() as folder:
            logs = pathlib.Path(folder) / 'logs'
            logs.mkdir()
            (logs / 'butterpollo.log').write_bytes(b'its own log')
            with patch.object(du, 'PROFILE', pathlib.Path(folder)):
                self.assertEqual(du.host_log(), 'its own log')


class CutOff(unittest.TestCase):
    def rows(self, code, what):
        with tempfile.TemporaryDirectory() as folder, patch('builtins.print'):
            report = du.Report(pathlib.Path(folder))
            test = types.SimpleNamespace(check=report.check, logs=set, new_logs=lambda label, before: '',
                                         setup=pathlib.Path('setup.exe'))
            killed = threading.Event()
            with patch.multiple(du, as_system=lambda command: what == 'late' and code or killed.wait(5) and code,
                                run=lambda command, ok: killed.set()):
                du.end_update(test, 'Cut', 'a file', lambda: what != 'late')
            return {name: passed for name, passed, _ in report.rows}

    def test_a_setup_that_was_done_before_it_could_be_ended_was_not_cut_off(self):
        name = 'Cut: setup was ended before it was done'
        self.assertEqual(self.rows(1, 'in time'), {name: True})
        self.assertEqual(self.rows(0, 'in time'), {name: False})
        with self.assertRaisesRegex(RuntimeError, 'setup ended by itself: 3010'):
            self.rows(3010, 'late')

    def test_a_driver_counts_as_replaced_once_the_new_one_runs_for_a_moment(self):
        # Its number changes before Windows restarts the device: that is too early.
        asked, clock = [], [0.0]
        states = [('8.0.1.7', True), ('8.1.0.7', True), ('8.1.0.7', False), OSError(), *[('8.1.0.7', True)] * 9]

        def driver_in_use(instance):
            clock[0] += .2
            asked.append(states[len(asked)])
            if isinstance(asked[-1], OSError):
                raise asked[-1]
            return asked[-1]

        def end_update(test, label, what, happened):
            while not happened():
                pass
            raise InterruptedError('replaced')

        with tempfile.TemporaryDirectory() as folder, patch.object(du.time, 'monotonic', lambda: clock[0]), patch.multiple(
                du, INSTALL=pathlib.Path(folder), driver_in_use=driver_in_use, end_update=end_update):
            test = types.SimpleNamespace(check=lambda *row: None)
            with self.assertRaisesRegex(InterruptedError, 'replaced'):
                du.cut_off_at_the_drivers(test, '8.0.1', {'display': {'instance': 'x', 'version': '8.0.1.7'}})
        self.assertEqual(len(asked), 8)


class Needed(unittest.TestCase):
    def jobs(self, conclusion='success', **parts):
        ended = {part: parts.get('fresh', conclusion) if part == 'fresh' else conclusion for part in du.PARTS}
        return [{'name': 'windows', 'conclusion': 'success'}, {'name': 'driver-update / find', 'conclusion': 'success'},
                *({'name': f'driver-update / {part}', 'conclusion': end} for part, end in sorted(ended.items()))]

    def test_only_every_part_passing_counts_as_tested(self):
        self.assertTrue(du.tested(self.jobs()))
        self.assertFalse(du.tested(self.jobs(fresh='failure')))
        self.assertFalse(du.tested(self.jobs('skipped')))
        self.assertFalse(du.tested(self.jobs()[:-1]), 'one part did not run at all')
        self.assertFalse(du.tested(self.jobs()[:2]))
        # A matrix GitHub skips is one job, under the name it has in the workflow.
        self.assertFalse(du.tested([*self.jobs()[:2], {'name': 'driver-update / ${{ matrix.part }}', 'conclusion': 'skipped'}]))
        self.assertFalse(du.tested([{'name': 'driver-update', 'conclusion': 'skipped'}]))
        # As runs were before it updated from more than one version.
        self.assertFalse(du.tested([{'name': f'driver-update / {part}', 'conclusion': 'success'} for part in ('update', 'fresh')]))

    def answer(self, runs, jobs, changed, code=0):
        def run(command, **options):
            text = ' '.join(command)
            if command[0] == 'git':
                self.assertIn('bbb', command)
                return types.SimpleNamespace(returncode=code, stdout='\n'.join(changed))
            if '/workflows/' in text:
                self.assertIn('select(.event == "push" or .event == "workflow_dispatch")', text)
            rows = runs if '/workflows/' in text else jobs[int(re.search(r'runs/(\d+)/jobs', text)[1])]
            return types.SimpleNamespace(returncode=0, stdout='\n'.join(map(json.dumps, rows)))

        with tempfile.TemporaryDirectory() as folder:
            output = pathlib.Path(folder) / 'output'
            environment = {'GITHUB_REPOSITORY': 'o/r', 'GITHUB_REF_NAME': 'wip/x', 'GITHUB_OUTPUT': str(output)}
            with patch.dict(os.environ, environment), patch.object(du, 'run', run), patch('builtins.print'):
                du.needed()
            return output.read_text(encoding='utf-8').strip()

    def test_a_push_compares_with_the_last_commit_that_passed(self):
        # The newest run skipped the test: changes since the older one that ran it still count.
        runs = [{'id': 2, 'sha': 'ccc'}, {'id': 1, 'sha': 'bbb'}]
        jobs = {2: self.jobs('skipped'), 1: self.jobs()}
        self.assertEqual(self.answer(runs, jobs, ['docs/x.md', 'rust/web/src/a.ts']), 'needed=false')
        self.assertEqual(self.answer(runs, jobs, ['docs/x.md', 'rust/setup/src/main.rs']), 'needed=true')
        self.assertEqual(self.answer(runs, jobs, [], code=128), 'needed=true', 'a base git does not have')
        self.assertEqual(self.answer([], {}, []), 'needed=true')

    def gate(self, runs, jobs, changed):
        def run(command, **options):
            text = ' '.join(command)
            if command[:2] == ['git', 'rev-parse']:
                return types.SimpleNamespace(returncode=0, stdout='aaa\n')
            if command[0] == 'git':
                files = changed[command[-2]]
                return types.SimpleNamespace(returncode=128 if files is None else 0, stdout='\n'.join(files or []))
            if '/workflows/' in text:
                rows = [found for found in runs if 'head_sha=aaa' not in text or found['sha'] == 'aaa']
            else:
                rows = jobs[int(re.search(r'runs/(\d+)/jobs', text)[1])]
            return types.SimpleNamespace(returncode=0, stdout='\n'.join(map(json.dumps, rows)))

        with patch.object(du, 'run', run), patch('builtins.print'):
            return du.passed('aaa')

    def test_a_release_needs_every_part_for_the_same_setup_service_and_drivers(self):
        this, before = {'id': 2, 'sha': 'aaa'}, {'id': 1, 'sha': 'bbb'}
        none = {'aaa': [], 'bbb': ['docs/x.md']}
        self.assertEqual(self.gate([this], {2: self.jobs()}, none), 0)
        self.assertEqual(self.gate([this], {2: self.jobs('skipped')}, none), 1)
        self.assertEqual(self.gate([], {}, none), 1)
        # An earlier commit counts while nothing it covers changed since.
        both = {2: self.jobs('skipped'), 1: self.jobs()}
        self.assertEqual(self.gate([this, before], both, none), 0)
        self.assertEqual(self.gate([this, before], both, {'bbb': ['rust/service/src/main.rs']}), 1)
        self.assertEqual(self.gate([this, before], both, {'bbb': None}), 1, 'a commit git does not have')

    def test_the_watched_files_exist_and_hold_everything_setup_compiles_in(self):
        for path in du.WATCHED:
            self.assertTrue((ROOT / path).exists(), path)
        shared = []
        for folder in ('rust/setup/src', 'rust/service/src'):
            for source in (ROOT / folder).rglob('*.rs'):
                shared += [(source.parent / path).resolve().relative_to(ROOT.resolve()).as_posix() for path in
                           re.findall(r'#\[path = "([^"]+)"\]', source.read_text(encoding='utf-8'))]
        self.assertGreater(len(shared), 10)
        for path in shared:
            self.assertEqual(du.watched([path]), [path])

    def test_a_change_to_a_watched_file_builds_the_package_it_is_tested_with(self):
        # Without the package Rubylight Windows skips the build, and this test with it.
        detect = next(step['run'] for step in workflow('.github/workflows/rust-windows.yml')['jobs']['changes']['steps']
                      if step.get('id') == 'detect')
        globs = re.findall(r"^    '([^']+)',$", detect.split('PACKAGE_GLOBS = (')[1].split('\n)')[0], re.M)
        self.assertGreater(len(globs), 10)
        for path in du.WATCHED:
            covered = any(path.startswith(glob[:-2]) if glob.endswith('/**') else path == glob for glob in globs)
            self.assertTrue(covered, path)


class Workflows(unittest.TestCase):
    def test_it_can_only_read_and_holds_no_secret(self):
        flow = workflow(WORKFLOW)
        read = {'contents': 'read', 'actions': 'read'}
        self.assertEqual(flow['permissions'], read)
        self.assertNotIn('secrets', (ROOT / WORKFLOW).read_text(encoding='utf-8').replace('holds no secrets', ''))
        for job in flow['jobs'].values():
            self.assertNotIn('permissions', job)
        for step in flow['jobs']['test']['steps']:
            if 'GH_TOKEN' in step.get('env', {}):
                self.assertNotIn('driver_update.py', step['run'])
        call = workflow('.github/workflows/rust-windows.yml')['jobs']['driver-update']
        self.assertEqual(call['permissions'], read)
        self.assertEqual(call['uses'], f'./{WORKFLOW}')
        self.assertNotIn('secrets', call)

    def test_it_updates_every_pinned_release_on_a_windows_the_display_driver_supports(self):
        job = workflow(WORKFLOW)['jobs']['test']
        self.assertEqual(job['runs-on'], 'windows-2025')
        self.assertFalse(job['strategy']['fail-fast'])
        parts = {part['part']: part.get('old') for part in job['strategy']['matrix']['include']}
        self.assertEqual(parts, {'fresh': None, **{f'update from {old}': old for old in du.OLD}})
        self.assertEqual(parts.keys(), du.PARTS)
        self.assertEqual(job['name'], '${{ matrix.part }}', 'tested() reads these names')
        runs = '\n'.join(step.get('run', '') for step in job['steps'])
        self.assertIn('gh release download v${{ matrix.old }} ', runs)
        self.assertIn('--old old/rubylight-setup-${{ matrix.old }}.exe', runs)

    def test_parallel_download_and_checked_wheels_before_running_any_installer(self):
        steps = workflow(WORKFLOW)['jobs']['test']['steps']
        self.assertEqual(steps[0]['with']['sparse-checkout'], 'rust/release')
        [download] = [step['run'] for step in steps if 'GH_TOKEN' in step.get('env', {})]
        self.assertLess(download.index('Start-ThreadJob'), download.index('gh run download'))
        self.assertGreater(download.index('Receive-Job'), download.rindex('gh run download'))
        self.assertIn('-Wait -AutoRemoveJob -ErrorAction Stop', download)
        [save] = [s for s in steps if s.get('uses', '').startswith('actions/cache/save@')]
        install = steps[steps.index(save) - 1]['run']
        self.assertIn("github.ref == 'refs/heads/main'", save['if'])
        self.assertIn('--no-index --find-links $wheels --require-hashes', install)
        self.assertIn('import requests, cryptography.x509', install)
        for line in (ROOT / 'rust/release/driver-update-wheels.txt').read_text().splitlines():
            if not line.startswith('#'):
                self.assertRegex(line, r'^[a-z0-9_]+==[0-9.]+(?: --hash=sha256:[a-f0-9]{64})+$')

    def test_the_workflow_lists_xinput_as_not_tested_and_the_release_proves_it(self):
        steps = [step['run'] for step in workflow(WORKFLOW)['jobs']['test']['steps'] if 'driver_update.py' in step.get('run', '')]
        self.assertEqual([step.split()[2] for step in steps], ['update', 'fresh'])
        for step in steps:
            self.assertTrue(step.endswith(' --without-xinput'), step)
        skill = (ROOT / '.agents/skills/release-prep/SKILL.md').read_text(encoding='utf-8')
        self.assertIn('python rust/release/driver_update.py input --candidate candidate', skill)

    def test_a_run_whose_parts_were_skipped_does_not_end_green(self):
        job = workflow(WORKFLOW)['jobs']['result']
        self.assertEqual((job['needs'], job['if']), (['find', 'test'], 'always()'))
        step, *trace = job['steps']
        # What says that signed files passed comes last, and only without always(): after a red step it never runs.
        self.assertEqual([s['if'] for s in trace], ['needs.find.outputs.signed_run'] * 2)
        for find, needed, test, code in (
                ('success', 'true', 'success', 0),
                ('success', 'false', 'skipped', 0),
                ('success', 'true', 'skipped', 1),
                ('success', 'true', 'cancelled', 1),
                ('success', 'true', 'failure', 1),
                ('success', '', 'skipped', 1),
                ('failure', '', 'skipped', 1),
                ('cancelled', '', 'skipped', 1)):
            with self.subTest(find=find, needed=needed, test=test):
                if os.name == 'nt':
                    self.skipTest('a shell step for Ubuntu')
                done = subprocess.run(['bash', '-e', '-c', step['run']], capture_output=True, text=True,
                                      env={**os.environ, 'FIND': find, 'NEEDED': needed, 'TEST': test})
                self.assertEqual(done.returncode, code, done.stdout)

    def test_the_probe_is_built_for_it_and_never_shipped(self):
        steps = workflow('.github/workflows/rust-windows.yml')['jobs']['windows']['steps']
        [upload] = [s for s in steps if s.get('with', {}).get('name') == 'butterpollo-driver-probe']
        self.assertEqual(upload['if'], "env.SIGNPATH_ENABLED != 'true'")
        [build] = [s for s in steps if s.get('name') == 'Build and package Rust']
        self.assertIn("-DriverProbe:($env:SIGNPATH_ENABLED -ne 'true')", build['run'])
        script = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        self.assertEqual(re.findall(r'.*installed_driver_probe\'.*', script),
                         ["    if ($DriverProbe -and $DebugBuild) { $buildArgs += '--bin', 'installed_driver_probe' }"])
        self.assertIn('if ($DriverProbe -and !$DebugBuild) {', script)
        self.assertIn('--profile fixture -p butterpollo-probes --bin installed_driver_probe', script)
        self.assertIn(r'Copy-Item -LiteralPath "$TargetDirectory\fixture\installed_driver_probe.exe" -Destination $output', script)
        self.assertNotIn('installed_driver_probe', script[script.index('$distribution = Join-Path'):])


if __name__ == '__main__':
    unittest.main()
