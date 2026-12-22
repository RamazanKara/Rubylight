import contextlib, hashlib, io, json, pathlib, re, tempfile, time, types, unittest
from unittest.mock import patch

import yaml
import workstation_rehearsal as rehearsal
import workstation_run as wr

ROOT = pathlib.Path(__file__).resolve().parents[2]
GAMEPAD = {'instance': 'ROOT\\SYSTEM\\0001', 'status': 'OK', 'inf': 'oem12.inf', 'version': '8.0.2.9000'}

WIDE, SMALL = '\\\\.\\DISPLAY1 5120x1440 main 240 Hz', '\\\\.\\DISPLAY2 1920x1080 60 Hz'


def state(**changes):
    return {'children': False, 'gamepad': GAMEPAD, 'packages': ['oem12.inf CatalogFile=rubylight_vgamepad.cat', 'oem3.inf CatalogFile=other.cat'],
            'certificates': ['Root CN=Somebody AA'], 'sound': ['0/0 speakers'], 'files': ['C:\\ProgramData\\Butterpollo'],
            'clipboard': {'EnableClipboardHistory': 1}, 'remote_desktop': {'service': 'Running', 'refused': 0, 'nla': 1}, 'screens': [WIDE, SMALL], **changes}


class CleaningUp(unittest.TestCase):
    def test_a_run_whose_script_is_gone_is_cleaned_up_and_one_at_work_is_left_alone(self):
        for phase in ('preparing', 'running', 'cleaning', 'closed'):
            record = {'phase': phase, 'at': 1000}
            self.assertTrue(wr.due(record, 1001, held=False), phase)
            self.assertFalse(wr.due(record, 10 ** 9, held=True), phase)
        self.assertFalse(wr.due({'phase': 'stuck', 'at': 0}, 10 ** 9, held=False), 'that one waits for a person')
        self.assertFalse(wr.due(None, 0, held=False))

    def test_a_prepared_pc_waits_for_the_new_sign_in_but_not_for_ever(self):
        record = {'phase': 'prepared', 'at': 1000}
        self.assertFalse(wr.due(record, 1000 + wr.FORGOTTEN, held=False))
        self.assertTrue(wr.due(record, 1001 + wr.FORGOTTEN, held=False))

    def test_every_kind_of_change_this_run_makes_has_to_be_gone(self):
        self.assertEqual(wr.compare(state(), state()), ({}, {}))
        changes = {'children': True, 'gamepad': None, 'packages': ['oem12.inf CatalogFile=rubylight_vgamepad.cat'],
                   'certificates': ['Root CN=Somebody AA', f'Root {wr.SUBJECT} BB'], 'sound': ['0/0 others'],
                   'clipboard': {'EnableClipboardHistory': 0}, 'remote_desktop': {'service': 'Stopped', 'refused': 0, 'nla': 1},
                   'screens': [WIDE.replace('240', '120'), SMALL]}
        for kind, value in changes.items():
            wrong, others = wr.compare(state(), state(**{kind: value}))
            self.assertEqual((list(wrong), others), ([kind], {}))
        wrong, others = wr.compare(state(), state(files=[]))
        self.assertEqual((wrong, list(others)), ({}, ['files']), 'Windows changes files by itself')

    def test_only_this_runs_own_folder_and_tasks_are_expected_while_it_cleans_up(self):
        self.assertEqual(wr.compare(state(), state(files=['C:\\ProgramData\\Butterpollo', str(wr.FOLDER)])), ({}, {}))

    def test_the_same_driver_under_a_new_number_is_no_difference_and_another_one_is(self):
        packages = ['oem40.inf CatalogFile=rubylight_vgamepad.cat', 'oem3.inf CatalogFile=other.cat']
        self.assertEqual(wr.compare(state(), state(gamepad={**GAMEPAD, 'inf': 'oem40.inf'}, packages=packages)), ({}, {}))
        for change in ({'version': '8.0.3.1'}, {'status': 'Error'}, {'instance': 'ROOT\\SYSTEM\\0002'}):
            wrong, _ = wr.compare(state(), state(gamepad={**GAMEPAD, 'inf': 'oem40.inf', **change}, packages=packages))
            self.assertIn('gamepad', wrong, change)
        both = packages + ['oem12.inf CatalogFile=rubylight_vgamepad.cat']
        wrong, _ = wr.compare(state(), state(gamepad={**GAMEPAD, 'inf': 'oem40.inf', 'version': '8.0.3.1'}, packages=both))
        self.assertIn('packages', wrong, 'the test driver stayed')

    def test_a_second_package_of_the_same_driver_is_noticed(self):
        packages = ['oem40.inf CatalogFile=rubylight_vgamepad.cat', *state()['packages']]
        for gamepad in (GAMEPAD, {**GAMEPAD, 'inf': 'oem40.inf'}):
            wrong, _ = wr.compare(state(), state(gamepad=gamepad, packages=packages))
            self.assertEqual(list(wrong), ['packages'])

    def test_only_packages_with_the_staged_inf_are_the_test_driver(self):
        with at_a_pc() as folder:
            (folder / 'test-driver').mkdir()
            (folder / 'test-driver' / 'rubylight_vgamepad.inf').write_text('DriverVer = 01/01/2026,8.0.3.9100')
            pc, record = Pc(), new_record(driver=True, pad_packages=['oem12.inf'])
            pc.infs = {'oem12.inf': 'DriverVer = 01/01/2026,8.0.2.9000', 'oem40.inf': 'DriverVer = 01/01/2026,8.0.2.9000',
                       'oem41.inf': 'DriverVer = 01/01/2026,8.0.3.9100'}
            self.assertEqual(wr.test_packages(pc, record), ['oem41.inf'], 'oem40 is the copy of the installed one, back under a new number')

            # The installed Rubylight was updated during the run: its device and its new package are nobody's to take out.
            pc.infs['oem42.inf'], pc.pad = 'DriverVer = 01/01/2026,8.1.0.1', {**GAMEPAD, 'inf': 'oem42.inf', 'version': '8.1.0.1'}
            commands = []

            def run(command, *_, **__):
                commands.append(command)
                if '/delete-driver' in command:
                    del pc.infs[command[2]]
                return types.SimpleNamespace(returncode=0, stdout='', stderr='')
            with patch.object(wr.du, 'run', run), patch.object(wr.du, 'powershell', lambda *_: '[]'):
                with self.assertRaisesRegex(RuntimeError, '8.1.0.1.* left alone'):
                    wr.driver_out(pc, record)
            self.assertEqual(commands, [['pnputil', '/delete-driver', 'oem41.inf', '/uninstall', '/force']])

    def test_windows_home_is_refused_before_anything_else_is_looked_at(self):
        class Pc:  # Anything but the edition would be an AttributeError.
            def __init__(self, edition):
                self.edition = lambda: edition
        for edition, name in (('Core', 'Windows Home'), ('CoreSingleLanguage', 'Windows Home'), ('ServerDatacenter', 'ServerDatacenter')):
            with self.assertRaisesRegex(wr.Refused, f"{name}.* can't run Workstation Mode"):
                wr.prepare(Pc(edition), None)
        for edition in ('Professional', 'ProfessionalWorkstation', 'EducationN', 'EnterpriseS'):
            self.assertIsNone(wr.no_work(edition))

    def test_with_nobody_at_the_pc_what_needs_a_person_cleans_up_and_ends(self):
        kept, calls = {name: getattr(wr, name) for name in ('prepare', 'run', 'load', 'clean_now')}, []

        def refuse(pc, args):
            raise wr.Refused('Not now.')
        try:
            wr.prepare, wr.clean_now = lambda pc, args: 0, lambda pc, if_due: calls.append('clean') or 0
            wr.run = lambda pc, args: calls.append('run') or 0
            wr.load = lambda: {'before': state(children=False)}
            self.assertEqual((wr.unattended(None, None), calls), (1, ['clean']), 'a new sign-in would be needed')
            wr.load = lambda: {'before': state(children=True)}
            calls.clear()
            self.assertEqual((wr.unattended(None, None), calls), (0, ['run']))
            wr.run = refuse
            calls.clear()
            self.assertEqual((wr.unattended(None, None), calls), (1, ['clean']), 'the run refused after the PC was prepared')
        finally:
            for name, value in kept.items():
                setattr(wr, name, value)

    def test_nothing_starts_where_windows_would_ask_a_person_for_the_rights(self):
        self.assertFalse(wr.asks_first(1, 0))
        self.assertFalse(wr.asks_first(0, 5))
        for prompt in (1, 2, 3, 4, 5):
            self.assertTrue(wr.asks_first(1, prompt))

    def test_a_failed_step_that_all_others_need_ends_the_run(self):
        turn = wr.Run.__new__(wr.Run)
        turn.hang, turn.guard, turn.owned, turn.over, turn.expired = None, None, [], None, wr.threading.Event()
        with tempfile.TemporaryDirectory() as folder:
            turn.report = wr.du.Report(pathlib.Path(folder))
            fail = lambda: turn.report.check('works', False)
            turn.step('one', 5, fail)
            self.assertRaises(wr.du.Stop, turn.step, 'two', 5, fail, needed=True)
        self.assertEqual([action for _, _, action in wr.STEPS[:wr.NEEDED]], [wr.Run.driver, wr.Run.pads, wr.Run.work_check])

    def test_the_ordinary_stream_shows_the_1080p_monitor_and_never_another(self):
        def found(*sizes):
            names = [f'DISPLAY{at}' for at in range(len(sizes))]
            return wr.test_monitor({'monitors': [{'display_name': name, 'device_id': f'id of {name}', 'primary': name == names[0]} for name in names],
                                    'displays': [dict(display_name=name, width=size[0], height=size[1]) for name, size in zip(names, sizes)]})
        self.assertEqual(found((5120, 1440), (1920, 1080)), 'id of DISPLAY1')
        self.assertEqual(found((2560, 1440)), 'id of DISPLAY0', 'the only one there is')
        for sizes in ((), ((5120, 1440), (2560, 1440)), ((1920, 1080), (1920, 1080))):
            self.assertRaises(wr.Refused, found, *sizes)

    def test_a_clock_that_is_set_a_little_is_no_restart(self):
        self.assertFalse(wr.restarted(None, 1000))
        self.assertFalse(wr.restarted(1000, 1031))
        self.assertTrue(wr.restarted(1000, 1300))

    def test_monitors_are_compared_only_where_they_can_be_seen(self):
        self.assertEqual(wr.compare(state(), state(screens=None)), ({}, {}))

    def test_no_run_starts_where_it_would_need_another_remote_desktop_setting(self):
        self.assertEqual(wr.obstacles(state()), [])
        for change in ({'refused': 1}, {'nla': 0}, {'nla': None}, {'service': 'Stopped'}):
            self.assertEqual(len(wr.obstacles(state(remote_desktop={**state()['remote_desktop'], **change}))), 1, change)

    def test_every_change_has_its_way_back(self):
        backs = [back for _, back in wr.CLEANING]
        for back in (wr.host_out, wr.child_out, wr.driver_out, wr.certificate_out, wr.children_back, wr.clipboard_back, wr.sound_back, wr.games_out):
            self.assertIn(back, backs)
        # Child sessions can't be turned off while one is open.
        self.assertLess(backs.index(wr.child_out), backs.index(wr.children_back))
        # Its end takes the proof along whose session it is.
        self.assertLess(backs.index(wr.child_known), backs.index(wr.host_out))
        # Windows deletes no package that a program still has open.
        self.assertLess(backs.index(wr.host_out), backs.index(wr.driver_out))

    def test_one_way_back_that_fails_stops_no_other_and_leaves_the_record(self):
        done, said, notes = [], {}, []

        def fail(pc, record):
            raise RuntimeError('stays')
        steps = (('first', fail), ('second', lambda pc, record: done.append('second')))
        say = lambda name, passed, detail='': said.setdefault(name, passed)
        with at_a_pc() as folder, patch.object(wr, 'note', lambda record, **changes: notes.append(changes.get('phase'))):
            pc, record = Pc(), new_record()
            with patch.object(wr, 'CLEANING', steps):
                self.assertFalse(wr.clean(pc, record, say))
            self.assertEqual((done, notes), (['second'], ['cleaning', 'stuck']))
            self.assertEqual(said, {'first': False, 'second': True, 'the PC is as recorded': True})
            with patch.object(wr, 'CLEANING', steps[1:]):
                self.assertTrue(wr.clean(pc, record, say))
            self.assertEqual(notes[-1], 'closed')
            # After a restart, with nobody signed in yet: the PC itself is put back, and the task stays for the rest.
            record.update(ours=[[7, 700]])
            pc.here, pc.open = False, {1: 100, 7: 990}
            done.clear()
            with patch.object(wr, 'boot', lambda: 900), patch.object(wr, 'CLEANING', (*steps[1:], ('clipboard', wr.clipboard_back))):
                self.assertFalse(wr.clean(pc, record, say))
            self.assertEqual((record['people'], wr.new_sessions(pc, record)), ([1, 7], ([], [])), 'the number is somebody else\'s now')
            self.assertEqual((done, notes[-1]), (['second'], 'cleaning'))
            self.assertTrue(wr.due({'phase': notes[-1], 'at': 0}, 1, held=False))

    def test_the_task_tells_what_it_could_not_put_back_and_never_ends_itself(self):
        def fail(pc, record):
            raise RuntimeError('stays')
        with at_a_pc() as folder:
            commands = []

            def run(command, *_, **__):
                if '/delete' in command:
                    self.assertIn('NOT CLEAN', wr.CLEANED.read_text(encoding='utf-8'), 'the log is copied before the task goes')
                commands.append(command)
                return types.SimpleNamespace(returncode=1, stdout='', stderr='')
            wr.note(new_record(), phase='cleaning')
            with patch.object(wr.du, 'run', run), patch.object(wr, 'CLEANING', (('the driver', fail),)):
                self.assertEqual(wr.clean_now(Pc(), if_due=True), 1)
            self.assertEqual(commands, [['schtasks', '/delete', '/f', '/tn', wr.CLEAN_TASK]])
            self.assertIn('FAIL the driver RuntimeError: stays', wr.CLEANED.read_text(encoding='utf-8'))
            self.assertEqual(wr.load()['phase'], 'stuck')

    def test_two_drivers_of_one_version_are_not_taken_for_each_other(self):
        self.assertEqual(wr.driver_version('[Version]\nDriverVer   = 12/22/2026,8.0.3.9100\n'), '8.0.3.9100')
        self.assertIsNone(wr.driver_version('; DriverVer = 1,2'))
        with at_a_pc() as folder:
            source = folder / 'drivers' / 'rubylight-gamepad'
            source.mkdir(parents=True)
            (source / 'rubylight_vgamepad.inf').write_text(f'DriverVer = 01/01/2026,{GAMEPAD["version"]}\n')
            wr.RECORD.unlink(missing_ok=True)
            with self.assertRaisesRegex(wr.Refused, 'could not be told apart'):
                wr.record_pc(Pc(), folder)

    def test_the_sheet_for_the_old_driver_names_this_pcs_own_package(self):
        text = wr.restore_text(GAMEPAD, 'D:\\copy')
        for part in (GAMEPAD['instance'], 'oem12.inf', '8.0.2.9000', "pnputil /add-driver 'D:\\copy\\*.inf' /subdirs /install", '/uninstall /force'):
            self.assertIn(part, text)
        self.assertIn('none to bring back', wr.restore_text(None, 'D:\\copy'))

    def test_only_rubylights_gamepad_packages_are_taken_for_one(self):
        listing = [('oem1.inf', '[Version]\nCatalogFile = rubylight_vgamepad.cat\n'), ('oem2.inf', 'CatalogFile.NTamd64=RUBYLIGHT_VGAMEPAD.CAT'),
                   ('oem3.inf', 'CatalogFile=rubylight_vdisplay.cat'), ('oem4.inf', '; rubylight_vgamepad.cat')]
        self.assertEqual(wr.pad_packages(reversed(listing)), ['oem1.inf', 'oem2.inf'])


HOST, GAME, INSTALLED = str(wr.FOLDER / 'host' / 'butterpollo.exe'), str(wr.GAMES / 'game_probe.exe'), r'C:\Program Files\Rubylight\butterpollo.exe'


# The installed host after a Work check whose end Windows confirmed too late.
LEFT = {'RustHostVersion': '8.0.2', 'state': 'SUNSHINE_SERVER_FREE', 'currentgame': '0', 'RustHostSessionCount': '0', 'RustHostPendingSessionCount': '0',
        'RustHostApplicationActive': '1', 'last_app': 'stopped', 'note': json.dumps(wr.LEFT_NOTE), 'note_time': 1000.0}


class Pc:
    """A PC with somebody at the screen in session 1. `later` are changes that happen as time passes."""
    def __init__(self):
        self.open, self.running, self.here = {0: 0, 1: 100}, [(10, 'butterpollo.exe', INSTALLED, 1)], True
        self.later, self.off, self.switched, self.at_screen, self.killed = [], [], [], 1, []
        self.infs, self.pad, self.steam = {}, GAMEPAD, 0

    def console(self):
        return self.at_screen

    def child(self):
        return next((number for number in self.open if number > 1), None)

    def sessions(self):
        return dict(self.open)

    def programs(self):
        return list(self.running)

    def sign_off(self, number):
        self.off.append(number)
        self.open.pop(number)

    def set_children(self, on):
        self.switched.append(on)

    def kill(self, pid):
        self.killed.append(pid)

    def pad_packages(self):
        return sorted(self.infs)

    def inf(self, name):
        return self.infs[name]

    def gamepad(self):
        return self.pad

    def owner(self):
        return 'S'

    def steam_game(self, sid):
        return self.steam

    def signed_in(self, sid):
        return self.here

    def state(self, sid):
        return state()

    def pass_time(self, _):
        if self.later:
            self.later.pop(0)()

    def opens(self, number, *programs):
        self.open[number] = number * 100
        self.running += [(number * 10 + at, pathlib.PureWindowsPath(path or 'butterpollo.exe').name, path, number) for at, path in enumerate(programs)]

    def host_ends(self, *_):
        self.running = [one for one in self.running if one[2] != HOST]


def new_record(**changes):
    return {'phase': 'running', 'at': 0, 'before': state(), 'sid': 'S', 'boot': 1, 'people': [0, 1], 'ours': [], 'pad_packages': [], **changes}


@contextlib.contextmanager
def at_a_pc():
    """A folder of the run's own, a clock that runs only when somebody waits, and nothing of Windows."""
    clock = [0]
    with tempfile.TemporaryDirectory() as name:
        folder = pathlib.Path(name)
        nothing = lambda command, *_, **__: types.SimpleNamespace(returncode=1, stdout='', stderr='')
        with patch.multiple(wr, RECORD=folder / 'record.json', CLEANED=folder / 'cleaned.log', FOLDER=folder, boot=lambda: 1), \
                patch.object(wr.du, 'run', nothing), patch.object(wr.du.time, 'monotonic', lambda: clock[0]), \
                patch.object(wr.du.time, 'sleep', lambda seconds: clock.__setitem__(0, clock[0] + seconds)):
            yield folder


class WhoseSession(unittest.TestCase):
    """What is signed off may hold somebody's unsaved work, and what stays unseen blocks Work on the installed Rubylight."""

    def clean(self, pc, record):
        said = {}
        steps = [(name, back) for name, back in wr.CLEANING if back in (wr.child_known, wr.child_out, wr.children_back)]
        steps.insert(1, ('the host', pc.host_ends))
        real = wr.du.time.sleep

        def sleep(seconds):
            real(seconds)
            pc.pass_time(seconds)
        with patch.object(wr, 'CLEANING', steps), patch.object(wr.du.time, 'sleep', sleep), contextlib.redirect_stdout(io.StringIO()):
            whole = wr.clean(pc, record, lambda name, passed, detail='': said.update({name: (passed, detail)}) or passed)
        return whole, said

    def setUp(self):
        # Before the folder is a temporary one: the paths of the programs above are the real ones.
        kept = patch.object(wr, 'is_ours', lambda path: path in (HOST, GAME))
        kept.start()
        self.addCleanup(kept.stop)

    def test_only_the_runs_own_programs_are_its_own(self):
        patch.stopall()
        for path in (HOST, HOST.upper(), GAME):
            self.assertTrue(wr.is_ours(path), path)
        for path in (INSTALLED, None, '', str(wr.FOLDER) + 'host\\butterpollo.exe', str(wr.FOLDER / 'hosts' / 'butterpollo.exe')):
            self.assertFalse(wr.is_ours(path), path)

    def test_a_session_that_shows_itself_after_the_script_died_is_signed_off(self):
        with at_a_pc():
            pc, record = Pc(), new_record()
            pc.running.append((11, 'butterpollo.exe', HOST, 1))  # The host still runs, and nothing noted a session.
            pc.later = [lambda: None, lambda: pc.opens(7), lambda: pc.opens(7, HOST)]
            whole, said = self.clean(pc, record)
            self.assertEqual((whole, pc.off), (True, [7]), said)
            self.assertEqual(record['ours'], [[7, 700]])

    def test_a_session_of_somebody_else_is_left_alone_and_named(self):
        # The installed Rubylight's Work, a program nobody can look at, somebody's own programs, nothing yet.
        for programs in ((INSTALLED,), (None,), (r'C:\Windows\explorer.exe', r'C:\Windows\System32\notepad.exe'), ()):
            with at_a_pc():
                pc, record = Pc(), new_record()
                pc.opens(7, *programs)
                whole, said = self.clean(pc, record)
                self.assertEqual((whole, pc.off, pc.switched), (False, [], []), programs)
                self.assertRegex(said['its child session is gone'][1], 'session 7 .*a person has to look')
                self.assertIn('new: Windows session 7', said['the PC is as recorded'][1])
                self.assertEqual(record['phase'], 'stuck')

    def test_one_of_ours_stays_ours_after_its_programs_ended_but_not_for_the_next_one_with_its_number(self):
        for signed_in, off in ((700, [7]), (701, []), (0, [])):
            with at_a_pc():
                pc, record = Pc(), new_record(ours=[[7, 700], [7, 0]])
                pc.open[7] = signed_in
                self.clean(pc, record)
                self.assertEqual(pc.off, off, signed_in)

    def test_another_rubylight_in_a_session_of_ours_is_a_reason_to_leave_it(self):
        with at_a_pc():
            pc, record = Pc(), new_record(ours=[[7, 700]])
            pc.opens(7, GAME, INSTALLED)
            self.assertEqual((self.clean(pc, record)[0], pc.off), (False, []))

    def test_the_session_at_the_screen_is_never_ours_although_the_host_runs_in_it(self):
        with at_a_pc():
            pc, record = Pc(), new_record()
            pc.opens(3, HOST)
            pc.at_screen = 3  # Somebody else signed in there, and the host started in it.
            wr.note_ours(pc, record)
            pc.at_screen = 1  # The first one is back at the screen; the other one stays signed in.
            self.clean(pc, record)
            self.assertEqual((pc.off, record['ours'], record['people']), ([], [], [0, 1, 3]))

    def test_a_clock_that_was_set_hides_no_session_of_ours(self):
        with at_a_pc():
            pc, record = Pc(), new_record(ours=[[7, 700]])
            pc.opens(7, GAME)
            with patch.object(wr, 'boot', lambda: 900):
                whole, said = self.clean(pc, record)
            self.assertEqual((whole, pc.off), (True, [7]), said)

    def test_a_worker_that_goes_with_its_host_leaves_the_proof_behind(self):
        with at_a_pc():
            turn, pc = wr.Run.__new__(wr.Run), Pc()
            turn.pc, turn.record = pc, new_record()
            pc.opens(7, HOST)
            seen = pc.programs()
            # Looked at once, and gone.
            looks = iter([seen])
            pc.programs = lambda: next(looks, [])
            self.assertEqual(turn.worker_comes(), 70)
            self.assertEqual(turn.record['ours'], [[7, 700]])

    def test_only_the_runs_own_games_are_ended(self):
        with at_a_pc() as folder:
            turn, pc = wr.Run.__new__(wr.Run), Pc()
            turn.pc, turn.record, turn.over, turn.owned, turn.console = pc, new_record(), wr.threading.Event(), [], None
            turn.profile, turn.games, turn.folder = folder / 'profile', folder / 'games', folder / 'report'
            pc.opens(7, GAME, r'C:\another test\game_probe.exe')
            turn.end()
            self.assertEqual(pc.killed, [70])

    def test_a_worker_of_the_installed_host_is_never_taken_for_the_one_to_hang_or_kill(self):
        with at_a_pc():
            turn, pc = wr.Run.__new__(wr.Run), Pc()
            turn.pc, turn.record = pc, new_record()
            pc.opens(7, INSTALLED)
            self.assertRaises(TimeoutError, turn.worker_comes)
            pc.running = [(71, 'butterpollo.exe', HOST, 7)]
            self.assertEqual(turn.worker_comes(), 71)


class TheHostsEnd(unittest.TestCase):
    def test_a_host_that_hangs_is_waited_for_and_one_that_stays_is_said(self):
        for ends, path_seen in ((34, True), (34, False), (90, True), (90, False)):
            with at_a_pc() as folder, patch.object(wr, 'is_ours', lambda path: path == HOST):
                pc, clock = Pc(), wr.du.time
                pc.running.append((11, 'butterpollo.exe', HOST, 1))
                (folder / 'host.pid').write_text('11')

                def end(*_):
                    # Asked to end. It is still there, and Windows may not tell its path any more.
                    pc.running[-1] = (11, 'butterpollo.exe', HOST if path_seen else None, 1)
                    real = pc.programs
                    pc.programs = lambda: real() if clock.monotonic() < ends else real()[:1]
                    return ''
                with patch.object(wr.du, 'powershell', end):
                    if ends == 34:
                        wr.host_out(pc, new_record())
                        self.assertGreaterEqual(clock.monotonic(), ends)
                    else:
                        self.assertRaises(TimeoutError, wr.host_out, pc, new_record())


class Hang(unittest.TestCase):
    """Exit code 3 means: stop, find out why, never again before that. No other trouble may cover it."""

    def run_it(self, folder, **broken):
        real = wr.Run

        def turn(pc, record, args, report, monitor, password):
            made = real.__new__(real)
            made.pc, made.record, made.report, made.hang = pc, record, report, None
            made.guard = types.SimpleNamespace(check=broken.get('hang', lambda: None), scanner=types.SimpleNamespace(stalls={}))
            made.all, made.end = broken.get('all', lambda: report.check('a step', True)), broken.get('end', lambda: None)
            return made
        wr.note(new_record(people=[1, 5], ours=[[7, 700]]), phase='prepared')
        Quiet = type('Quiet', (Pc,), {'session': lambda self: 1})
        pc = Quiet()
        args = types.SimpleNamespace(package=folder, tools=folder, hands=False)
        with patch.multiple(wr, Run=turn, evidence=lambda: folder / 'report', test_monitor=lambda _: 'x', ports=lambda: None,
                            clean=broken.get('clean', lambda *_: True), forget=broken.get('forget', lambda: None)), \
                patch.object(wr.du, 'run', lambda *_, **__: types.SimpleNamespace(stdout='{}', returncode=0)), \
                patch.object(wr, 'installed_host', broken.get('host', lambda: dict(LEFT))), \
                patch.dict('sys.modules', e2e_host=types.SimpleNamespace(installed_idle=lambda: None)), contextlib.redirect_stdout(io.StringIO()):
            return wr.run(pc, args)

    def test_a_note_of_the_installed_host_that_changed_meanwhile_fails_the_run(self):
        def host(*answers):
            asked = iter(answers)
            return lambda: dict(next(asked))
        with patch.object(Pc, 'state', lambda self, sid: state(children=True)):
            for after, code in ((LEFT, 0), ({**LEFT, 'last_app': 'started'}, 0), ({**LEFT, 'note': None}, 1), ({}, 1), ({**LEFT, 'note_time': 1}, 1)):
                with at_a_pc() as folder:
                    self.assertEqual(self.run_it(folder, host=host(LEFT, after)), code, after)
                    kept = json.loads((folder / 'report/installed-host.json').read_text())
                    self.assertEqual((kept['before'], kept['after']), (LEFT, after))
            with at_a_pc() as folder:
                without = {**LEFT, 'note': None, 'note_time': None}
                self.assertEqual(self.run_it(folder, host=host(without, {'error': 'no answer'})), 1, 'not read is not kept')

    def test_it_stays_the_result_whatever_else_fails(self):
        def fails(*_):
            raise PermissionError('in use')
        with patch.object(Pc, 'state', lambda self, sid: state(children=True)):
            for ways, code in (({}, 0), ({'forget': fails}, 1), ({'clean': fails}, 1), ({'end': fails}, 1), ({'all': fails}, 1)):
                with at_a_pc() as folder:
                    self.assertEqual(self.run_it(folder, **ways), code, ways)
                with at_a_pc() as folder:
                    self.assertEqual(self.run_it(folder, hang=lambda: 'slow encoder call', **ways), wr.EXIT_GPU_HANG, ways)

            # Windows' own report comes while the clean-up runs, and that breaks off.
            late = []

            def cleans_late(*_):
                late.append('a new display driver watchdog report')
                raise PermissionError('in use')
            with at_a_pc() as folder:
                self.assertEqual(self.run_it(folder, clean=cleans_late, hang=lambda: late and late[0]), wr.EXIT_GPU_HANG)

            # What the run started could not be ended: the PC is put back all the same, for whoever is signed in now.
            cleaned = []
            with at_a_pc() as folder:
                self.run_it(folder, end=fails, clean=lambda pc, record, check: cleaned.append((record['people'], record['ours'])))
            self.assertEqual(cleaned, [([0, 1], [])])

    def test_the_clean_up_alone_says_it_too(self):
        slow = 'WARN slow encoder call call="SubmitInput" elapsed_ms=2950\n'
        stalled = 'WARN stream thread stopped making progress thread="video" stream_id=1 phase="encoding"\n'
        for noted, log, code in ((None, 'INFO all is well\n', 0), (None, slow, 3), (None, stalled, 3), ('seen before', '', 3)):
            for whole in (True, False, None):
                def cleans(pc, record):
                    if whole is None:
                        raise PermissionError('in use')
                    return whole
                with at_a_pc() as folder, contextlib.redirect_stdout(io.StringIO()):
                    (folder / 'profile' / 'logs').mkdir(parents=True)
                    (folder / 'profile' / 'logs' / 'butterpollo.log').write_text(log)
                    wr.note(new_record(hang=noted), phase='running')
                    with patch.object(wr, 'clean', cleans), patch.object(wr, 'forget', lambda: None):
                        self.assertEqual(wr.clean_now(Pc(), if_due=True), code or (0 if whole else 1), (noted, log, whole))
                    self.assertEqual('HANG' in wr.CLEANED.read_text(), code == 3)

    def test_what_is_still_in_use_after_a_clean_comparison_goes_later(self):
        with at_a_pc() as folder, contextlib.redirect_stdout(io.StringIO()):
            (folder / 'host').mkdir()
            (folder / 'workstation_run.py').write_text('')
            wr.note(new_record(), phase='closed')
            real = wr.shutil.rmtree

            def in_use(path, *_, **__):
                raise PermissionError(path)
            with patch.object(wr, 'clean', None):  # Not compared again: the owner may have changed things since.
                with patch.object(wr.shutil, 'rmtree', in_use):
                    self.assertEqual(wr.clean_now(Pc(), if_due=True), 1)
                self.assertEqual(wr.load()['phase'], 'closed')
                self.assertTrue((folder / 'workstation_run.py').exists(), 'the task still needs it')
                with patch.object(wr.shutil, 'rmtree', real):
                    self.assertEqual(wr.clean_now(Pc(), if_due=True), 0)
            self.assertFalse(folder.exists())
            folder.mkdir()


class Undisturbed(unittest.TestCase):
    def turn(self, folder, pc):
        turn = wr.Run.__new__(wr.Run)
        turn.pc, turn.record, turn.report, turn.hang = pc, new_record(), wr.du.Report(folder / 'report'), None
        return turn

    def test_every_step_first_asks_whether_somebody_uses_the_installed_host(self):
        for busy in (None, AssertionError('the installed host is streaming'), TimeoutError('no answer')):
            with at_a_pc() as folder, contextlib.redirect_stdout(io.StringIO()):
                turn, done = self.turn(folder, Pc()), []
                turn.args = types.SimpleNamespace(only=None, hands=False, minutes=None)
                turn.watch_child = turn.lay_out = turn.clipboard_off = lambda: None
                turn.step = lambda name, limit, action, needed: done.append(name)
                asked = iter([None, busy, None])
                idle = types.SimpleNamespace(installed_idle=lambda: (_ for _ in ()).throw(why) if (why := next(asked)) else None)
                with patch.object(wr, 'STEPS', [('one', 1, None), ('two', 1, None), ('three', 1, None)]), patch.dict('sys.modules', e2e_host=idle):
                    if busy:
                        self.assertRaises(wr.du.Stop, turn.all)
                        self.assertIn(str(busy), turn.report.rows[-1][2])
                    else:
                        turn.all()
                self.assertEqual(len(done), 1 if busy else 3, busy)

    def test_only_the_old_note_of_an_ended_work_check_does_not_count_as_somebody(self):
        entry = wr.LEFT_NOTE['pending'][0]
        LATE = LEFT['note_time'] + wr.LEFT_FOR
        note = lambda **other: {**LEFT, 'note': json.dumps({**wr.LEFT_NOTE, **other})}
        self.assertIsNone(wr.only_left_note(LEFT, None, [], LATE))
        self.assertIsNone(wr.only_left_note(LEFT, 7, [7], LATE), 'the run\'s own child session')
        for why, host, child, ours, now in (
                ('a stream', {**LEFT, 'RustHostSessionCount': '1'}, None, [], LATE),
                ('a stream that begins', {**LEFT, 'RustHostPendingSessionCount': '1'}, None, [], LATE),
                ('an app it names', {**LEFT, 'currentgame': '4'}, None, [], LATE),
                ('busy', {**LEFT, 'state': 'SUNSHINE_SERVER_BUSY'}, None, [], LATE),
                ('a blank answer', {**LEFT, 'RustHostSessionCount': ''}, None, [], LATE),
                ('no note', {**LEFT, 'note': None}, None, [], LATE),
                ('a broken note', {**LEFT, 'note': '{'}, None, [], LATE),
                ('an empty note', note(pending=[]), None, [], LATE),
                ('two entries', note(pending=[entry, entry]), None, [], LATE),
                ('another entry', note(pending=[{**entry, 'step': 'display'}]), None, [], LATE),
                ('a real Work session', note(pending=[{**entry, 'generation': 2}]), None, [], LATE),
                ('a fresh note', LEFT, None, [], LATE - 1),
                ('a child session', LEFT, 7, [], LATE),
                ('another child session than ours', LEFT, 8, [7], LATE),
                ('an app since', {**LEFT, 'last_app': 'started'}, None, [], LATE),
                ('a log without any app', {**LEFT, 'last_app': None}, None, [], LATE)):
            self.assertTrue(wr.only_left_note(host, child, ours, now), why)

    def test_no_other_word_of_the_installed_host_is_looked_into(self):
        def says(what):
            return patch.dict('sys.modules', e2e_host=types.SimpleNamespace(installed_idle=lambda: (_ for _ in ()).throw(what)))
        app = AssertionError('the installed host runs an app')
        with at_a_pc(), patch.object(wr, 'installed_host', lambda: LEFT):
            pc, record = Pc(), new_record()
            with says(app):
                wr.installed_free(pc, record)
            for idle in (says(app), patch.dict('sys.modules', e2e_host=types.SimpleNamespace(installed_idle=lambda: None))):
                with idle:
                    pc.steam = 0
                    wr.installed_free(pc, record)
                    pc.steam = 440
                    self.assertRaisesRegex(AssertionError, 'Steam runs the game 440', wr.installed_free, pc, record)
            pc.steam = 0
            for other in (AssertionError('the installed host is streaming'), TimeoutError('no answer')):
                with says(other):
                    self.assertRaises(type(other), wr.installed_free, pc, record)

    def test_the_last_line_on_an_app_counts_and_nothing_is_written(self):
        stop, starts = 'INFO stopping the application reason="close game"', (
            'INFO Moonlight session launched client=a', 'INFO WebRTC session launched client=a',
            'INFO user signed in; starting the deferred application', 'INFO Co-op helper: session session=1',
            'INFO a game an earlier host run left running with its settings files swapped in is the running app: a')
        reply = ('<root><state>SUNSHINE_SERVER_FREE</state><currentgame>0</currentgame><RustHostVersion>8.0.2</RustHostVersion><RustHostSessionCount>0</RustHostSessionCount>'
                 '<RustHostPendingSessionCount>0</RustHostPendingSessionCount><RustHostApplicationActive>1</RustHostApplicationActive></root>')
        Asked = type('Asked', (), {'__enter__': lambda self: self, '__exit__': lambda *_: None, 'get': lambda *_, **__: types.SimpleNamespace(text=reply)})
        with tempfile.TemporaryDirectory() as folder:
            log, note = pathlib.Path(folder) / 'logs/butterpollo.log', pathlib.Path(folder) / 'workstation-recovery-v2.json'
            log.parent.mkdir()
            with patch.dict('sys.modules', e2e_host=types.SimpleNamespace(INSTALLED_LOG=log), requests=types.SimpleNamespace(Session=Asked, ConnectionError=ConnectionError)):
                for lines, last in (([], None), ([starts[0], stop], 'stopped'), *(([stop, start, 'INFO something else'], 'started') for start in starts)):
                    log.write_text('\n'.join(lines))
                    self.assertEqual(wr.installed_host()['last_app'], last, lines)
                self.assertIsNone(wr.installed_host()['note'])
                note.write_text(LEFT['note'])
                wr.os.utime(note, (1000, 1000))
                log.write_text(f'{starts[0]}\n{stop}')
                self.assertEqual(wr.installed_host(), LEFT)
                self.assertEqual((note.read_text(), note.stat().st_mtime), (LEFT['note'], 1000))
                with patch.object(Asked, 'get', lambda *_, **__: (_ for _ in ()).throw(ConnectionError('stopped'))):
                    self.assertEqual((wr.installed_host()['state'], wr.installed_host()['note']), (None, LEFT['note']))

    def test_the_runs_own_closing_session_is_waited_for_before_the_host_is_asked(self):
        with at_a_pc() as folder, contextlib.redirect_stdout(io.StringIO()):
            pc, order = Pc(), []
            turn = self.turn(folder, pc)
            with patch.object(wr.du, 'wait_until', lambda *_: order.append('waited')), patch.object(wr, 'installed_free', lambda *_: order.append('asked')):
                turn.undisturbed()
            self.assertEqual(order, ['waited', 'asked'])

    def test_no_step_starts_beside_a_session_of_somebody_else(self):
        idle = types.SimpleNamespace(installed_idle=lambda: None)
        with at_a_pc() as folder, patch.dict('sys.modules', e2e_host=idle), contextlib.redirect_stdout(io.StringIO()):
            pc = Pc()
            turn = self.turn(folder, pc)
            pc.opens(7, INSTALLED)
            self.assertRaises(wr.du.Stop, turn.undisturbed)
            self.assertIn('session 7', turn.report.rows[-1][2])


class Console:
    """The console of a host whose games can start once Workstation is chosen and set up."""
    def __init__(self, locked=None, forgets=False):
        self.locked, self.forgets, self.mode, self.games, self.client, self.sent = locked, forgets, 'coop_helper', False, {'name': 'Isolated run', 'uuid': 'a'}, []

    def devices(self):
        return {'a': dict(self.client)}

    def get(self, path):
        assert path == '/api/config', path
        closed = 'no_helper' if self.mode == 'coop_helper' else self.locked or (None if self.games else 'games_off')
        return {'background_mode': self.mode, 'background_start': {'open': not closed, 'closed': closed, 'reason': closed and f'because of {closed}'}}

    def post(self, path, sent):
        self.sent.append(path)
        if path == '/api/config':
            self.mode = sent['background_mode']
        elif not self.forgets:
            self.client.update(sent)


class TurningGamesOn(unittest.TestCase):
    def turn(self, console):
        with at_a_pc() as folder, contextlib.redirect_stdout(io.StringIO()):
            turn = wr.Run(Pc(), {**new_record(), 'switched': True}, types.SimpleNamespace(tools=folder), wr.du.Report(folder / 'report'))
            turn.console, turn.device, turn.host_pid = console, object(), lambda: 5
            turn.ready = lambda: setattr(console, 'games', turn.settings.get('background_games'))
            turn.turn_on_games()
            turn.turn_on_games()
            return [name for name, passed, _ in turn.report.rows if not passed]

    def test_it_goes_the_way_a_person_goes_and_only_once(self):
        console = Console()
        self.assertEqual(self.turn(console), [])
        self.assertEqual(console.sent, ['/api/config', '/api/clients/update'])
        self.assertIs(console.client['background_stream'], True)

    def test_a_switch_that_stays_locked_or_is_not_saved_fails(self):
        console = Console(locked='no_driver')
        with self.assertRaisesRegex(RuntimeError, 'because of no_driver'):
            self.turn(console)
        self.assertNotIn('/api/clients/update', console.sent)
        self.assertEqual(set(self.turn(Console(forgets=True))), {'the console\'s own settings turn background games on'})


class Minutes(unittest.TestCase):
    """The installed gamepad device has the test driver no longer than was agreed."""
    def turn(self, folder, steps, minutes, console=None):
        said, turn = [], None
        def step(name, seconds):
            def act(turn):
                said.append(name)
                if not turn.expired.wait(seconds):
                    said.append(f'{name} done')
            return name, 400, act
        turn = wr.Run(Pc(), new_record(), types.SimpleNamespace(tools=folder, only=None, hands=False, minutes=minutes), wr.du.Report(folder / 'report'))
        turn.lay_out = turn.clipboard_off = turn.undisturbed = turn.watch_child = lambda: None
        turn.stop_host, turn.host_pid = lambda within: said.append('the host ends by itself'), lambda: None
        with patch.object(wr.time, 'monotonic', time.perf_counter), patch.object(wr, 'STEPS', [step(*one) for one in steps]), patch.object(wr, 'NEEDED', 0), patch.object(wr, 'TOO_SHORT', .3), \
                patch.object(wr, 'note', lambda record, **changes: record.update(changes)), contextlib.redirect_stdout(io.StringIO()):
            turn.all()
        return said, {name: passed for name, passed, _ in turn.report.rows}, turn

    def test_when_they_are_over_the_step_ends_and_none_begins(self):
        with at_a_pc() as folder:
            began = time.perf_counter()
            said, rows, turn = self.turn(folder, [('one', .01), ('two', 30), ('three', .01)], 1 / 60)
        self.assertLess(time.perf_counter() - began, 10)
        self.assertEqual(said, ['one', 'one done', 'two', 'the host ends by itself'])
        self.assertIsNone(rows['3. three'])
        self.assertIn(False, rows.values())
        # One check of Work's is enough for the games too.
        self.assertEqual(turn.settings, wr.GAMES_ON)

    def test_without_them_every_step_has_its_own_time(self):
        with at_a_pc() as folder:
            said, _, turn = self.turn(folder, [('one', .01), ('two', .01)], None)
        self.assertEqual(said, ['one', 'one done', 'two', 'two done'])
        self.assertEqual((turn.until, turn.settings), (None, {}))

    def test_the_choice_reaches_the_program_with_the_rights(self):
        source = (ROOT / 'rust/release/workstation_run.py').read_text(encoding='utf-8')
        self.assertIn("command += ['--minutes', str(args.minutes)]", source)
        self.assertIn("command += ['--only', *map(str, args.only)]", source)


class Password(unittest.TestCase):
    def test_each_run_has_its_own_and_writes_it_nowhere(self):
        with at_a_pc() as folder:
            package, tools, games, said, commands = folder / 'package', folder / 'tools', folder / 'games', io.StringIO(), []
            package.mkdir()
            tools.mkdir()
            (tools / 'game_probe.exe').write_text('')
            used = []
            with patch.object(wr, 'GAMES', games), patch.object(wr, 'note', lambda record, **changes: record.update(changes)), \
                    patch.object(wr.du, 'run', lambda command, *_, **__: commands.append(command)), contextlib.redirect_stdout(said), \
                    patch.object(wr.du, 'host_version', lambda port: '8'), patch.object(wr.du, 'Console', lambda *account: used.append(account)):
                args = types.SimpleNamespace(package=package, tools=tools)
                turn, other = (wr.Run(Pc(), new_record(), args, wr.du.Report(folder / 'report')) for _ in range(2))
                turn.lay_out()
                turn.host_pid = lambda: 5
                turn.start_host()
                print(turn.record, commands)
            self.assertNotEqual(turn.password, other.password)
            self.assertGreaterEqual(len(turn.password), 32)
            self.assertEqual(used, [('test', turn.password)])
            self.assertNotIn(turn.password, said.getvalue())
            files = [path for path in folder.rglob('*') if path.is_file()]
            self.assertIn(folder / 'profile' / 'sunshine_state.json', files)
            for path in files:
                self.assertNotIn(turn.password, path.read_text(encoding='utf-8'), path)
            # What the host reads: the account is there before the host starts, so nobody can claim it first.
            kept = json.loads((folder / 'profile' / 'sunshine_state.json').read_text())
            digest = hashlib.sha256((turn.password + kept['salt']).encode()).digest()[::-1].hex().upper()
            self.assertEqual((kept['username'], kept['password']), ('test', digest))

    def test_no_password_stands_in_the_script(self):
        script = (ROOT / 'rust/release/workstation_run.py').read_text(encoding='utf-8')
        self.assertNotIn('rust-smoke-only', script)


class Judging(unittest.TestCase):
    PADS = [{'player': 0, 'buttons': 0x1000, 'triggers': [200, 0], 'left': [16000, -9000]}]

    def game(self, *more, session=4, pads=PADS):
        return [{'event': 'start', 'session': session}, {'event': 'pads', 'players': pads}, *more]

    def test_a_game_with_its_own_controller_alone_passes(self):
        self.assertEqual(wr.judge_game(self.game(), 1), [])

    def test_everything_that_should_not_reach_the_game_fails(self):
        cases = {'session': (self.game(session=1), 1), 'more than one': (self.game(pads=self.PADS * 2), 1),
                 'key or a click': (self.game({'event': 'input'}), 1), 'no speakers': (self.game({'event': 'no_tone'}), 1),
                 'did not reach': (self.game(pads=[]), 1), 'no report': ([], 1)}
        for words, (report, console) in cases.items():
            wrong = wr.judge_game(report, console)
            self.assertEqual(len(wrong), 1, words)
            self.assertIn(words, wrong[0])

    def test_nothing_of_the_game_may_show_at_the_pc(self):
        quiet = [{'event': 'pads', 'players': []}, {'event': 'sound', 'loudest': 0.0}, {'event': 'end'}]
        self.assertEqual(wr.judge_console(quiet), [])
        self.assertIn('did not finish', wr.judge_console(quiet[:-1])[0])
        self.assertIn('saw a controller', wr.judge_console([{'event': 'pads', 'players': self.PADS}, *quiet])[0])
        self.assertIn('played something', wr.judge_console([{'event': 'sound', 'loudest': .2}, *quiet])[0])
        # A level nobody could read is no silence.
        self.assertIn('could not be read', wr.judge_console([{'event': 'sound', 'loudest': None}, *quiet])[0])
        self.assertIn('could not be read', wr.judge_console([quiet[0], quiet[2]])[0])

    def test_the_device_needs_picture_sound_and_rumble(self):
        whole = ('RESULT frames=900 decoded_frames=890\nframes_with_luma_contrast=880\nAUDIO_SIGNAL samples=1000 peak=0.2\n'
                 'RUMBLE controller=0 low=120 high=0\n')
        self.assertEqual(wr.judge_client(whole), [])
        self.assertEqual(len(wr.judge_client('')), 4)
        for old, new in (('decoded_frames=890', 'decoded_frames=3'), ('contrast=880', 'contrast=0'), ('peak=0.2', 'peak=0.0001'), ('low=120', 'low=0')):
            self.assertEqual(len(wr.judge_client(whole.replace(old, new))), 1, old)

    def test_a_report_cut_off_by_the_end_of_the_program_is_read_up_to_there(self):
        self.assertEqual(wr.lines_of('{"event": "start"}\n{"event": "pa'), [{'event': 'start'}])


class Rehearsal(unittest.TestCase):
    def test_a_wrong_view_of_windows_is_noticed(self):
        def view(**changes):
            seen = dict(console=2, games=str(wr.GAMES), hosts=[11, 12], programs=[[11, 'butterpollo.exe', HOST, 2], [12, 'butterpollo.exe', HOST, 2]],
                        sessions={'2': int((1000 + 11_644_473_600) * 1e7)})
            return rehearsal.wrong_look({**seen, **changes}, {'pid': 11, 'child': 12}, HOST, 2000)
        self.assertEqual(view(), [])
        for changes in (dict(hosts=[11]), dict(programs=[[11, 'butterpollo.exe', HOST, 2], [12, 'butterpollo.exe', None, 2]]),
                        dict(programs=[[11, 'butterpollo.exe', HOST, 1], [12, 'butterpollo.exe', HOST, 2]]), dict(sessions={'2': 0}), dict(sessions={}), dict(sessions={'2': int((3000 + 11_644_473_600) * 1e7)}),
                        dict(games='elsewhere')):
            self.assertEqual(len(view(**changes)), 1, changes)

    def test_waiting_times_go_back(self):
        before = wr.HOST_ENDS
        with self.assertRaises(KeyError), rehearsal.wr_values(HOST_ENDS=5):
            self.assertEqual(wr.HOST_ENDS, 5)
            raise KeyError
        self.assertEqual(wr.HOST_ENDS, before)


class Lists(unittest.TestCase):
    def test_every_step_has_a_time_limit_and_all_fit_into_one_evening(self):
        self.assertTrue(all(0 < limit <= 900 for _, limit, _ in wr.STEPS))
        self.assertLess(sum(limit for _, limit, _ in wr.STEPS), 80 * 60)

    def test_the_ports_are_free_ones_of_the_isolated_block(self):
        for port in (wr.HTTP, wr.HTTP - 5, wr.HTTP + 1, wr.WORK_PORT):
            self.assertIn(port, range(48518, 48600))

    def test_github_runs_it_only_by_hand_and_only_on_a_throw_away_windows(self):
        found = yaml.safe_load((ROOT / '.github/workflows/workstation-run.yml').read_text(encoding='utf-8'))
        self.assertEqual(set(found[True]), {'workflow_dispatch', 'push'})
        self.assertEqual(found[True]['push'], {'branches': ['wip/workstation-run-[0-9]*']}, 'a branch made for it, never main')
        self.assertEqual(set(found['permissions'].values()), {'read'})
        self.assertEqual({job['runs-on'] for job in found['jobs'].values()} - {'windows-2022', 'windows-2025', 'ubuntu-24.04'}, set())
        script = (ROOT / 'rust/release/workstation_rehearsal.py').read_text(encoding='utf-8')
        self.assertRegex(script, r"RUNNER_ENVIRONMENT'\) == 'github-hosted'")
        for step in (step for job in found['jobs'].values() for step in job['steps'] if 'uses' in step and not step['uses'].startswith('./')):
            self.assertRegex(step['uses'], r'@[0-9a-f]{40}$')


if __name__ == '__main__':
    unittest.main()
