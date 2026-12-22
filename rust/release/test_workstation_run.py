import pathlib, re, tempfile, unittest
import yaml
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
        for phase in ('preparing', 'running', 'cleaning'):
            record = {'phase': phase, 'at': 1000}
            self.assertTrue(wr.due(record, 1001, held=False), phase)
            self.assertFalse(wr.due(record, 10 ** 9, held=True), phase)
        for phase in ('stuck', 'closed'):
            self.assertFalse(wr.due({'phase': phase, 'at': 0}, 10 ** 9, held=False), phase)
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

    def test_the_copy_of_the_installed_driver_is_not_taken_for_the_test_driver(self):
        class Pc:
            using = 'oem40.inf'
            version = GAMEPAD['version']

            def gamepad(self):
                return {**GAMEPAD, 'inf': self.using, 'version': self.version}

            def pad_packages(self):
                return ['oem12.inf', 'oem40.inf', 'oem41.inf']
        pc, record = Pc(), {'before': state(), 'pad_packages': ['oem12.inf']}
        self.assertEqual(wr.test_packages(pc, record), ['oem41.inf'])
        pc.version = '8.0.3.1'  # The installed device still has the test driver.
        self.assertEqual(wr.test_packages(pc, record), ['oem40.inf', 'oem41.inf'])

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
            wr.prepare, wr.clean_now = lambda pc, args: 0, lambda pc, if_due: calls.append('clean')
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
        turn.note_child = lambda: None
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
        for back in (wr.host_out, wr.child_out, wr.driver_out, wr.certificate_out, wr.children_back, wr.clipboard_back, wr.sound_back):
            self.assertIn(back, backs)
        # Child sessions can't be turned off while one is open.
        self.assertLess(backs.index(wr.child_out), backs.index(wr.children_back))
        # Windows deletes no package that a program still has open.
        self.assertLess(backs.index(wr.host_out), backs.index(wr.driver_out))

    def test_one_way_back_that_fails_stops_no_other_and_leaves_the_record(self):
        done, said, notes = [], {}, []

        def fail(pc, record):
            raise RuntimeError('stays')

        class Pc:
            here = True

            def signed_in(self, sid):
                return self.here

            def state(self, sid):
                return state()
        steps = (('first', fail), ('second', lambda pc, record: done.append('second')))
        kept = {name: getattr(wr, name) for name in ('CLEANING', 'note', 'boot', 'write', 'remove_task')}
        try:
            wr.CLEANING, wr.boot = steps, lambda: 1
            wr.note = lambda record, **changes: notes.append(changes['phase'])
            wr.write, wr.remove_task = lambda *_: None, lambda name: done.append(name)
            record = {'before': state(), 'sid': 'S', 'child': 4, 'boot': 1}
            say = lambda name, passed, detail='': said.setdefault(name, passed)
            self.assertFalse(wr.clean(Pc(), record, say))
            self.assertEqual((done, notes), (['second', wr.CLEAN_TASK], ['cleaning', 'stuck']))
            self.assertEqual(said, {'first': False, 'second': True, 'the PC is as recorded': True})
            wr.CLEANING = steps[1:]
            self.assertTrue(wr.clean(Pc(), record, say))
            self.assertEqual((notes[-1], record['child']), ('closed', 4))
            wr.boot = lambda: 900
            pc = Pc()
            pc.here = False
            wr.CLEANING = (*steps[1:], ('clipboard', wr.clipboard_back))
            done.clear()
            self.assertFalse(wr.clean(pc, record, say))
            self.assertIsNone(record['child'], 'after a restart the number is somebody else\'s')
            # Nobody is signed in: the PC itself is put back, and the task stays for the rest.
            self.assertEqual((done, notes[-1]), (['second'], 'cleaning'))
            self.assertTrue(wr.due({'phase': notes[-1], 'at': 0}, 1, held=False))
        finally:
            for name, value in kept.items():
                setattr(wr, name, value)

    def test_the_sheet_for_the_old_driver_names_this_pcs_own_package(self):
        text = wr.restore_text(GAMEPAD, 'D:\\copy')
        for part in (GAMEPAD['instance'], 'oem12.inf', '8.0.2.9000', "pnputil /add-driver 'D:\\copy\\*.inf' /subdirs /install", '/uninstall /force'):
            self.assertIn(part, text)
        self.assertIn('none to bring back', wr.restore_text(None, 'D:\\copy'))

    def test_only_rubylights_gamepad_packages_are_taken_for_one(self):
        listing = [('oem1.inf', '[Version]\nCatalogFile = rubylight_vgamepad.cat\n'), ('oem2.inf', 'CatalogFile.NTamd64=RUBYLIGHT_VGAMEPAD.CAT'),
                   ('oem3.inf', 'CatalogFile=rubylight_vdisplay.cat'), ('oem4.inf', '; rubylight_vgamepad.cat')]
        self.assertEqual(wr.pad_packages(reversed(listing)), ['oem1.inf', 'oem2.inf'])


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


class Lists(unittest.TestCase):
    def test_every_step_has_a_time_limit_and_all_fit_into_one_evening(self):
        self.assertTrue(all(0 < limit <= 900 for _, limit, _ in wr.STEPS))
        self.assertLess(sum(limit for _, limit, _ in wr.STEPS), 80 * 60)

    def test_the_ports_are_free_ones_of_the_isolated_block(self):
        for port in (wr.HTTP, wr.HTTP - 5, wr.HTTP + 1, wr.WORK_PORT):
            self.assertIn(port, range(48518, 48600))

    def test_github_runs_it_only_by_hand_and_only_on_a_throw_away_windows(self):
        found = yaml.safe_load((ROOT / '.github/workflows/workstation-run.yml').read_text(encoding='utf-8'))
        self.assertEqual(list(found[True]), ['workflow_dispatch'])
        self.assertEqual(set(found['permissions'].values()), {'read'})
        self.assertEqual({job['runs-on'] for job in found['jobs'].values()} - {'windows-2022', 'windows-2025', 'ubuntu-24.04'}, set())
        script = (ROOT / 'rust/release/workstation_run.py').read_text(encoding='utf-8')
        self.assertRegex(script, r"RUNNER_ENVIRONMENT'\) == 'github-hosted'")
        for step in (step for job in found['jobs'].values() for step in job['steps'] if 'uses' in step and not step['uses'].startswith('./')):
            self.assertRegex(step['uses'], r'@[0-9a-f]{40}$')


if __name__ == '__main__':
    unittest.main()
