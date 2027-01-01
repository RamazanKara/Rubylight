"""Verify Windows client test staging without starting a network listener."""
import json, pathlib, sys, tempfile, unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import dev, windows_test_paths as paths

EXPECTED = {'nightjar-core': 'nightjar_core', 'nightjar-core::session_loopback': 'session_loopback',
            'nightjar-engine': 'nightjar_engine', 'nightjar-gamestream': 'nightjar_gamestream',
            'rubylight-traverse': 'rubylight_traverse'}


class TestPaths(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = pathlib.Path(tmp.name).resolve() / 'warm slot'
        self.target = pathlib.Path(f'{self.base}-client')
        self.deps = self.target / 'debug' / 'deps'
        self.deps.mkdir(parents=True)

    def metadata(self, suffix='0123456789abcdef'):
        bins = {}
        for key, name in {**EXPECTED, 'nightjar-core::http_api': 'http_api'}.items():
            src = self.deps / f'{name}-{suffix}.exe'
            src.write_bytes((name + suffix).encode())
            bins[key] = {'binary-name': name, 'binary-path': str(src)}
        return {'rust-build-meta': {'target-directory': str(self.target)}, 'rust-binaries': bins}

    def test_hash_changes_keep_the_same_paths_and_exact_selected_programs(self):
        for suffix in ('1' * 16, '2' * 16):
            data = self.metadata(suffix)
            with paths.staged(data, self.target):
                for key, info in data['rust-binaries'].items():
                    name = info['binary-name']
                    expected = name + ('-local-test.exe' if key in EXPECTED else f'-{suffix}.exe')
                    self.assertEqual(self.deps / expected, pathlib.Path(info['binary-path']))
                    self.assertEqual((self.deps / expected).read_bytes(), (name + suffix).encode())
            self.assertFalse(list(self.deps.glob('*-local-test.exe')))
            self.assertEqual(len(list(self.deps.glob(f'*-{suffix}.exe'))), len(EXPECTED) + 1)

    def test_existing_program_is_preserved_and_partial_staging_is_removed(self):
        other = self.deps / 'session_loopback-local-test.exe'
        other.write_bytes(b'other run')
        with self.assertRaisesRegex(OSError, 'occupied'), paths.staged(self.metadata(), self.target):
            self.fail('collision did not stop the run')
        self.assertEqual(other.read_bytes(), b'other run')
        self.assertFalse((self.deps / 'nightjar_core-local-test.exe').exists())

    def test_does_not_remove_a_replacement_or_copy_from_elsewhere(self):
        data = self.metadata()
        with paths.staged(data, self.target):
            dst = self.deps / 'nightjar_core-local-test.exe'
            dst.rename(self.deps / 'old.exe')
            dst.write_bytes(b'different')
        self.assertEqual(dst.read_bytes(), b'different')
        data['rust-binaries']['nightjar-core']['binary-path'] = str(self.target / 'nightjar_core-0123456789abcdef.exe')
        with self.assertRaises(ValueError), paths.staged(data, self.target):
            self.fail('outside the build folder')

    def link_directory(self, path):
        outside = self.target.parent / 'outside'
        path.rename(outside)
        try:
            path.symlink_to(outside, target_is_directory=True)
        except OSError:
            # Windows developer mode is optional. A junction has the same reparse flag.
            outside.rename(path)
            lstat = pathlib.Path.lstat

            def junction(item):
                return mock.Mock(st_mode=0, st_file_attributes=1024) if item == path else lstat(item)

            self.enterContext(mock.patch.object(pathlib.Path, 'lstat', junction))
            return path
        return outside

    def test_build_outside_the_lease_and_linked_directories_are_rejected(self):
        data = self.metadata()
        with self.assertRaisesRegex(ValueError, 'leased slot'), paths.staged(data, self.target.parent):
            self.fail('wrong lease')
        unlinked = self.link_directory(self.deps)
        with self.assertRaisesRegex(OSError, 'Linked path'), paths.staged(data, self.target):
            self.fail('escaped through a symlink')
        with mock.patch.object(paths.subprocess, 'Popen') as start:
            with self.assertRaisesRegex(OSError, 'Linked path'):
                paths.run_tests(paths.commands(['cargo', 'nextest', 'run']), dev.ROOT, {}, self.target)
            start.assert_not_called()
        self.assertFalse(list(unlinked.glob('*-local-test.exe')))

    def test_linked_debug_never_reaches_fingerprint_invalidation(self):
        marker = pathlib.Path('.fingerprint/nightjar-core-0123456789abcdef')
        (self.deps.parent / marker).mkdir(parents=True)
        outside = self.link_directory(self.deps.parent)
        slot = dev.build_lock.HandleSlot(self.target.with_suffix('.lock'))
        with mock.patch.object(dev, 'sys', platform='win32'), mock.patch.object(dev.build_lock, 'prune_pool'), \
                mock.patch.object(dev, 'local_packages', return_value={'nightjar-core'}), \
                mock.patch.object(dev, 'fingerprint_dirs', wraps=dev.fingerprint_dirs) as scan:
            for taken, target in [({'client target': slot}, None), ({}, self.base)]:
                with self.assertRaisesRegex(OSError, 'Linked path'):
                    dev.stage_target(dev.Check('client', 'client'), taken, dev.ROOT, target)
            scan.assert_not_called()
        self.assertTrue((outside / marker).is_dir())
        self.assertFalse((self.target / dev.STAMP).exists())
        self.assertFalse(slot.path.with_suffix('.owner').exists())

    def assert_cleanup_rejects_link(self, folder, marker):
        link = self.target / folder
        (link / marker).mkdir(parents=True)
        outside = self.link_directory(link)
        with mock.patch.object(dev, 'sys', platform='win32'), mock.patch.object(dev.shutil, 'rmtree') as remove, \
                mock.patch.object(dev.os, 'scandir', wraps=dev.os.scandir) as scan:
            with self.assertRaisesRegex(OSError, 'Linked path'):
                dev.invalidate(self.target, {'nightjar-core'})
            remove.assert_not_called()
            self.assertFalse(any(pathlib.Path(call.args[0]).is_relative_to(link) for call in scan.call_args_list))
        self.assertTrue((outside / marker).is_dir())

    def test_cleanup_rejects_a_linked_release_profile(self):
        self.assert_cleanup_rejects_link('release', '.fingerprint/nightjar-core-0123456789abcdef')

    def test_cleanup_rejects_a_linked_cargo_build_package(self):
        self.assert_cleanup_rejects_link('debug/build/nightjar-core', '0123456789abcdef/fingerprint')

    def test_cleanup_rejects_a_linked_build_unit_under_a_nested_triple(self):
        self.assert_cleanup_rejects_link('nested/x86_64-pc-windows-msvc/release/build/nightjar-core/0123456789abcdef',
                                         'fingerprint')

    def execute_local(self, fast=False):
        with mock.patch.object(dev, 'sys', platform='win32'), mock.patch.object(dev, 'client_env', return_value={}), \
                mock.patch.object(dev.shutil, 'which', return_value='cargo'), mock.patch.object(dev.build_lock, 'cargo_jobs', return_value=1):
            return dev.execute(dev.Check('client', 'client', ['nightjar-core']), dev.ROOT,
                               self.target.parent / 'check.log', self.target, local=True, fast=fast)

    def test_linked_deps_stops_local_checks_including_clippy(self):
        self.link_directory(self.deps)
        with mock.patch.object(dev.subprocess, 'Popen') as start:
            for fast in (False, True):
                with self.assertRaisesRegex(OSError, 'Linked path'):
                    self.execute_local(fast)
            start.assert_not_called()

    def test_only_a_real_test_failure_continues_to_local_clippy(self):
        with mock.patch.object(paths, 'run_tests', return_value=8) as runner, \
                mock.patch.object(dev.subprocess, 'Popen') as start:
            start.return_value.__enter__.return_value.wait.return_value = 0
            self.assertFalse(self.execute_local())
            start.assert_called_once()
            self.assertEqual(start.call_args.args[0][:2], ['cargo', 'clippy'])
            start.reset_mock()
            runner.side_effect = OSError('Cannot stage the Windows network tests')
            with self.assertRaisesRegex(OSError, 'Cannot stage'):
                self.execute_local()
            start.assert_not_called()

    def test_clippy_rechecks_a_triple_output_created_by_the_build(self):
        def build(*_):
            output = self.target / 'x86_64-pc-windows-msvc' / 'debug' / 'build'
            output.mkdir(parents=True)
            self.link_directory(output)
            return 0

        with mock.patch.object(paths, 'run_tests', side_effect=build), mock.patch.object(dev.subprocess, 'Popen') as start:
            with self.assertRaisesRegex(OSError, 'Linked path'):
                self.execute_local()
            start.assert_not_called()

    def test_conflicting_target_is_rejected_before_starting_the_compiler(self):
        with mock.patch.object(paths.subprocess, 'Popen') as start:
            for args in (['--target-dir', 'other'], ['--target-dir=other']):
                pair = paths.commands(['cargo', 'nextest', 'run', *args])
                with self.assertRaisesRegex(OSError, 'before the cargo separator'):
                    paths.run_tests(pair, dev.ROOT, {}, self.target)
            start.assert_not_called()
        paths.check_path(self.target / 'cold' / 'client', before_build=True)

    def test_cargo_target_triple_and_common_manual_arguments(self):
        self.deps = self.target / 'x86_64-pc-windows-msvc' / 'debug' / 'deps'
        self.deps.mkdir(parents=True)
        with paths.staged(self.metadata(), self.target):
            self.assertEqual(len(list(self.deps.glob('*-local-test.exe'))), len(EXPECTED))
        manifest = ['--manifest-path', 'client/Cargo.toml']
        build, run = paths.commands(['cargo', 'nextest', 'run', *manifest, '--package=nightjar-core',
                                     '--features=features', '--filterset=test(net)', '--', 'needle'])
        self.assertEqual(build[7:], [*manifest, '--package', 'nightjar-core', '--features', 'features'])
        self.assertEqual(run, [*manifest, '--filterset', 'test(net)', '--', 'needle'])

    def test_standard_check_preserves_the_profile_and_every_package(self):
        cmd = dev.client_commands(dev.ROOT, ['nightjar-core', 'nightjar-policy'], use_nextest=True,
                                  jobs=3, target=self.target, local=True)[0]
        build, run = paths.commands(cmd)
        self.assertEqual(build, ['cargo', 'nextest', 'list', '--list-type', 'binaries-only',
                                 '--message-format', 'json', *cmd[3:]])
        self.assertEqual(run, dev.nextest_args(dev.ROOT, profile='local'))
        self.assertIsNone(paths.commands(['cargo', 'nextest', 'run', '-p', 'nightjar-policy']))
        self.assertIsNone(paths.commands([*cmd, '--no-run']))
        self.assertIsNone(paths.commands([*cmd, '--target', 'custom']))

    def test_only_the_windows_client_runner_uses_its_leased_target(self):
        log = self.target / 'check.log'
        cmd = ['cargo', 'nextest', 'run', '-p', 'nightjar-core']
        with mock.patch.object(dev, 'sys', platform='win32'), mock.patch.object(dev.shutil, 'which', return_value='cargo'), \
                mock.patch.object(paths, 'run_tests', return_value=8) as runner, \
                mock.patch.object(dev.subprocess, 'Popen', return_value=mock.Mock(wait=lambda: 0)) as plain:
            self.assertEqual(dev.run(cmd, log, dev.ROOT, {}, client_target=self.target), 8)
            self.assertEqual(runner.call_args.args[:4], (paths.commands(cmd), dev.ROOT, {}, self.target))
            self.assertEqual(dev.run(cmd, log, dev.ROOT), 0)
            self.assertEqual(dev.run(['cargo', 'test'], log, dev.ROOT, client_target=self.target), 0)
            self.assertEqual(plain.call_count, 2)
            self.assertEqual(runner.call_count, 1)

    def test_build_and_test_failures_propagate_and_filters_survive(self):
        data = self.metadata()
        run = ['-E', 'test(ports)', '--', 'binding']
        pair = paths.commands(['cargo', 'nextest', 'run', '--locked', '-p', 'nightjar-core', *run])
        for build_status, test_status in [(8, 0), (0, 9), (0, 0)]:
            def invoke(command, **kwargs):
                if command[2] == 'list':
                    self.assertIn('--locked', command)
                    kwargs['stdout'].write(json.dumps(data).encode())
                    return mock.Mock(wait=lambda: build_status)
                self.assertEqual(command[:4], ['cargo', 'nextest', 'run', '--binaries-metadata'])
                self.assertEqual(command[5:], run)
                changed = json.loads(pathlib.Path(command[4]).read_bytes())
                self.assertEqual(changed['rust-binaries'].keys(), data['rust-binaries'].keys())
                self.assertTrue((self.deps / 'session_loopback-local-test.exe').is_file())
                return mock.Mock(wait=lambda: test_status)

            with mock.patch.object(paths.subprocess, 'Popen', side_effect=invoke) as start:
                self.assertEqual(paths.run_tests(pair, dev.ROOT, {}, self.target), build_status or test_status)
            self.assertEqual(start.call_count, 1 if build_status else 2)
            self.assertFalse(list(self.deps.glob('*-local-test.exe')))
