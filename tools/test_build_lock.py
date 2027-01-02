import concurrent.futures, contextlib, io, json, os, pathlib, queue, shutil, signal, subprocess, sys, tempfile, threading, time, unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import build_lock


class BuildLease(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = pathlib.Path(temp.name)
        self.lock = self.root / 'BUILD-LOCK'
        self.environment = mock.patch.dict(os.environ)
        self.environment.start()
        self.addCleanup(self.environment.stop)
        for name in (build_lock.OWNER_ENV, build_lock.PATH_ENV, build_lock.LANES_ENV,
                     build_lock.POOL_ENV, build_lock.GRADLE_ENV, 'RUBYLIGHT_LOCK_DIRECTORY'):
            os.environ.pop(name, None)

    def cli(self, *command, timeout=0):
        return [sys.executable, str(pathlib.Path(build_lock.__file__)), '--lock-directory', str(self.root),
                '--timeout', str(timeout), '--', *command]

    def run_cli(self, *command, **kwargs):
        return subprocess.run(self.cli(*command), capture_output=True, text=True, timeout=20, **kwargs)

    def test_nested_commands_reuse_the_lease_and_preserve_exit_status(self):
        with build_lock.BuildLock(self.root, 'parent') as lease:
            before = self.lock.read_text()
            # The nested wrapper inherits the custom directory too, without
            # needing another --lock-directory on every child command.
            result = subprocess.run([sys.executable, build_lock.__file__, '--timeout', '0', '--',
                                     sys.executable, '-c', 'import sys; sys.exit(7)'],
                                    capture_output=True, text=True, timeout=15)
            self.assertEqual(result.returncode, 7, result.stderr)
            self.assertEqual(self.lock.read_text(), before)
        self.assertFalse(self.lock.exists())
        self.assertNotIn(build_lock.OWNER_ENV, os.environ)

    def test_unrelated_process_waits_and_names_the_holder(self):
        with build_lock.BuildLock(self.root, 'first'):
            env = dict(os.environ)
            env.pop(build_lock.OWNER_ENV)
            result = self.run_cli(sys.executable, '-c', 'raise AssertionError("must not run")', env=env)
            self.assertEqual(result.returncode, 1)
            self.assertIn('first', result.stderr)
            self.assertIn('No lock removed', result.stderr)
        self.assertFalse(self.lock.exists())

    def test_an_old_or_dead_owners_lock_is_never_removed(self):
        self.lock.write_text('old build pid=4294967')
        os.utime(self.lock, (1, 1))
        result = self.run_cli(sys.executable, '-c', 'pass')
        self.assertEqual(result.returncode, 1)
        self.assertEqual(self.lock.read_text(), 'old build pid=4294967')

    def test_waiter_runs_only_after_the_holder_releases(self):
        with build_lock.BuildLock(self.root):
            env = dict(os.environ)
            env.pop(build_lock.OWNER_ENV)
            marker = self.root / 'ran'
            child = subprocess.Popen(self.cli(sys.executable, '-c',
                'import pathlib,sys; pathlib.Path(sys.argv[1]).touch()', str(marker), timeout=10),
                env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                # Wait until the waiter actually reports blocking on BUILD-LOCK.
                wait_line = ''
                deadline = time.monotonic() + 15
                while time.monotonic() < deadline:
                    line = child.stdout.readline()
                    if not line:
                        break
                    if 'BUILD-LOCK waiting' in line:
                        wait_line = line
                        break
                self.assertIn('BUILD-LOCK waiting', wait_line)
                time.sleep(.05)
                self.assertIsNone(child.poll())
                self.assertFalse(marker.exists())
            except BaseException:
                child.kill()
                child.communicate()
                raise
        _, error = child.communicate(timeout=15)
        self.assertEqual(child.returncode, 0, error)
        self.assertTrue(marker.exists())

    def test_interrupted_owner_keeps_lock_while_its_child_survives(self):
        pidfile = self.root / 'child'
        owner = subprocess.Popen(self.cli(sys.executable, '-c',
            'import os,pathlib,sys,time; pathlib.Path(sys.argv[1]).write_text(str(os.getpid())); time.sleep(60)', str(pidfile)),
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        child_pid = None
        try:
            # The file exists, empty, before the child has written its pid into it.
            deadline, written = time.monotonic() + 15, ''
            while not written and time.monotonic() < deadline:
                time.sleep(.05)
                written = pidfile.read_text() if pidfile.exists() else ''
            self.assertTrue(written, 'the child wrote no pid')
            child_pid = int(written)
            owner.kill()
            owner.wait(timeout=5)
            result = self.run_cli(sys.executable, '-c', 'pass')
            self.assertEqual(result.returncode, 1)
            self.assertTrue(self.lock.exists())
            self.assertTrue(build_lock.priority_alive(f'pid={child_pid}'))
        finally:
            if owner.poll() is None:
                owner.kill()
                owner.wait()
            if child_pid:
                if os.name == 'nt':
                    subprocess.run(['taskkill', '/PID', str(child_pid), '/F'], capture_output=True)
                else:
                    import signal
                    os.kill(child_pid, signal.SIGKILL)

    def test_live_release_priority_blocks_but_reused_pid_does_not(self):
        priority = self.root / 'PRIORITY'
        priority.write_text(f'release pid={os.getpid()}')
        self.assertEqual(self.run_cli(sys.executable, '-c', 'pass').returncode, 1)
        self.assertFalse(self.lock.exists())
        if os.name == 'nt':
            priority.write_text(f'release pid={os.getpid()} start=2001-01-01T00:00:00.0000000Z')
            result = self.run_cli(sys.executable, '-c', 'pass')
            self.assertEqual(result.returncode, 0, result.stderr)

    @unittest.skipUnless(os.name == 'nt', 'Windows delete sharing')
    def test_live_handle_prevents_legacy_expiry_deletion(self):
        with build_lock.BuildLock(self.root):
            with self.assertRaises(PermissionError):
                self.lock.unlink()

    def test_an_ownership_change_is_left_alone(self):
        with self.assertRaisesRegex(RuntimeError, 'ownership changed'):
            with build_lock.BuildLock(self.root):
                self.lock.write_text('other owner')
        self.assertEqual(self.lock.read_text(), 'other owner')

    def test_interrupt_does_not_release_until_the_child_exits(self):
        child = mock.Mock()
        child.wait.side_effect = [KeyboardInterrupt, 0]
        self.assertEqual(build_lock.wait_child(child), 0)
        self.assertEqual(child.wait.call_count, 2)

    @unittest.skipUnless(os.name == 'nt', 'the script asks Windows for its processes')
    def test_powershell_builds_share_python_lease_and_observe_release_priority(self):
        driver = self.root / 'lease.ps1'
        driver.write_text("""param([string]$Locks)
$ErrorActionPreference = 'Stop'
. $env:CHECK_STREAMS
Initialize-CheckLocks $Locks
$CheckBuildDeadline = 0.3
$held = Enter-CheckBuildLock -RespectPriority
try { 'acquired' } finally { Exit-CheckLocks $held -NoPause }
""")
        env = dict(os.environ, CHECK_STREAMS=str(pathlib.Path(__file__).resolve().parents[1] / 'rust/release/check_streams.ps1'))
        def run():
            return subprocess.run(['pwsh', '-NoProfile', '-File', str(driver), '-Locks', str(self.root)],
                                  capture_output=True, text=True, env=env, timeout=45)
        with build_lock.BuildLock(self.root):
            before = self.lock.read_text()
            child = run()
            self.assertEqual(child.returncode, 0, child.stderr)
            self.assertEqual(self.lock.read_text(), before)
        (self.root / 'PRIORITY').write_text(f'release pid={os.getpid()}')
        child = run()
        self.assertEqual(child.returncode, 1)
        self.assertIn('release priority', child.stdout)
        self.assertNotIn('acquired', child.stdout)
        self.assertFalse(self.lock.exists())

    @unittest.skipUnless(os.name == 'nt', 'the script asks Windows for its processes')
    def test_full_build_lease_preserves_shell_environment_and_failure(self):
        repo = self.root / 'checkout with spaces'
        (repo / 'rust').mkdir(parents=True)
        (repo / 'rust/release').mkdir()
        original = pathlib.Path(__file__).resolve().parents[1] / 'rust/build.ps1'
        # Exercise the real lease setup, substituting only the SDK/build work.
        prefix = original.read_text().split("$toolchain =", 1)[0]
        script = repo / 'rust/build.ps1'
        script.write_text(prefix + """
@{deps=$Dependencies; package=[bool]$Package; stage=$Stage; jobs=$env:CARGO_BUILD_JOBS; pyro=$env:PYROWAVE_JOBS} | ConvertTo-Json -Compress
throw 'synthetic failure'
} finally { Exit-CheckLocks $buildLease -NoPause }
""")
        shutil.copyfile(original.parent / 'release/check_streams.ps1', repo / 'rust/release/check_streams.ps1')
        env = dict(os.environ, RUBYLIGHT_LOCK_DIRECTORY=str(self.root))
        env.pop('BUTTERPOLLO_SHADER_PLACEHOLDERS', None)
        for shell in ('pwsh', 'powershell'):
            with self.subTest(shell=shell, refused='placeholder shaders'):
                result = subprocess.run([shell, '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', str(script), '-DebugBuild', '-Package',
                                         '-SkipTests'], env={**env, 'BUTTERPOLLO_SHADER_PLACEHOLDERS': '1'},
                                        capture_output=True, text=True, timeout=45)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn('BUTTERPOLLO_SHADER_PLACEHOLDERS is set', result.stderr)
                self.assertEqual(result.stdout, '')
                self.assertFalse(self.lock.exists())
            with self.subTest(shell=shell):
                result = subprocess.run([shell, '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', str(script), '-Dependencies', "space's and $literal", '-Package',
                                         '-Stage', 'Build', '-Jobs', '3'], env=env, capture_output=True, text=True, timeout=45)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn('synthetic failure', result.stderr)
                receipt = json.loads(result.stdout)
                self.assertEqual(receipt, dict(deps="space's and $literal", package=True, stage='Build', jobs='3', pyro='3'))
                self.assertFalse(self.lock.exists())


def kill_tree(child):
    """The wrapper and the command it started (which outlives a killed wrapper)."""
    if child.poll() is None and os.name == 'nt':
        subprocess.run(['taskkill', '/PID', str(child.pid), '/T', '/F'], capture_output=True)
    if child.poll() is None:
        child.kill()
    child.wait(timeout=15)


def unlink_when_released(path, timeout=10):
    """Unlink a lock file whose owner is dead or has released it.

    Windows can lag closing a terminated process's handles past its exit
    signal (and a file opened by its owner denies delete-sharing), so one
    unlink can raise PermissionError (WinError 32) that missing_ok does not
    suppress. The handle is gone for good once the owner is dead, so retry
    until the OS lets go instead of assuming the first attempt works."""
    deadline = time.monotonic() + timeout
    while True:
        try:
            path.unlink(missing_ok=True)
            return
        except PermissionError:
            if time.monotonic() >= deadline:
                raise
            time.sleep(.01)


HOLD = (
    'import pathlib,sys,time\n'
    'pathlib.Path(sys.argv[1]).touch()\n'
    'if len(sys.argv) > 3:\n'
    '    stop, deadline = pathlib.Path(sys.argv[3]), time.monotonic() + float(sys.argv[2])\n'
    '    while not stop.exists() and time.monotonic() < deadline:\n'
    '        time.sleep(0.01)\n'
    'else:\n'
    '    time.sleep(float(sys.argv[2]))\n'
)


class Lanes(unittest.TestCase):
    """Per-stage lanes: stages of different kinds run side by side, BUILD-LOCK stays exclusive."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)  # a killed holder closes its lane a moment later
        self.addCleanup(temp.cleanup)
        self.root = pathlib.Path(temp.name)
        self.environment = mock.patch.dict(os.environ, {build_lock.CARGO_SLOTS_ENV: '1'})
        self.environment.start()
        self.addCleanup(self.environment.stop)
        for name in (build_lock.OWNER_ENV, build_lock.PATH_ENV, build_lock.LANES_ENV, build_lock.POOL_ENV,
                     build_lock.GRADLE_ENV, build_lock.MIN_FREE_GB_ENV, 'RUBYLIGHT_LOCK_DIRECTORY'):
            os.environ.pop(name, None)
        self.children = []

    def tearDown(self):
        for child in self.children:
            kill_tree(child)

    def hold(self, lane, name, seconds=60, directory=None, stop=None):
        """A separate process holding a lane until signaled or killed; returns once it holds it."""
        marker = self.root / f'{name}.held'
        command = [sys.executable, build_lock.__file__, '--lock-directory', str(directory or self.root), '--timeout', '10',
                   *(['--lane', lane] if lane else []), '--', sys.executable, '-c', HOLD, str(marker), str(seconds),
                   *([str(stop)] if stop is not None else [])]
        output = self.root / f'{name}.out'
        with output.open('w') as out:
            child = subprocess.Popen(command, stdout=out, stderr=subprocess.STDOUT)
        self.children.append(child)
        deadline = time.monotonic() + 30
        while not marker.exists():
            self.assertIsNone(child.poll(), output.read_text() if child.poll() is not None else '')
            self.assertLess(time.monotonic(), deadline, 'the holder never started')
            time.sleep(.01)
        return child

    def lease(self, *lanes, timeout=0, poll=.01):
        groups = [g for lane in lanes for g in build_lock.LANE_GROUPS[lane](self.root)]
        return build_lock.StageLease(groups, self.root, 'test', timeout, poll=poll, say=lambda *a, **k: None)

    def test_slots_follow_threads_and_memory(self):
        os.environ.pop(build_lock.CARGO_SLOTS_ENV)
        # This PC: 16 threads, 64 GB. The laptop: 16 threads, 31 GB.
        self.assertEqual(build_lock.cargo_slots(16, 63.9), 4)
        self.assertEqual(build_lock.cargo_slots(16, 31.3), 2)
        self.assertEqual(build_lock.cargo_slots(4, 8), 1)
        os.environ[build_lock.CARGO_SLOTS_ENV] = '3'
        self.assertEqual(build_lock.cargo_slots(16, 8), 3)

    def test_cargo_jobs_scales_with_active_lanes_and_honors_override(self):
        os.environ.pop(build_lock.CARGO_JOBS_ENV, None)
        os.environ.pop(build_lock.RESERVED_THREADS_ENV, None)
        # 16T reserves 1 physical core (2 threads -> 14 usable): 14 / 7 / 4 / 3 so total <= 14.
        self.assertEqual(build_lock.cargo_jobs(self.root, cpus=16, active=1), 14)
        # Missing lanes/ subdirectory (WinError 3 ERROR_PATH_NOT_FOUND) must treat all lanes as free.
        self.assertEqual(build_lock.busy_cargo_lanes(self.root / 'nonexistent-lock-dir'), 0)
        self.assertEqual(build_lock.cargo_jobs(self.root, cpus=16, active=2), 7)
        self.assertEqual(build_lock.cargo_jobs(self.root, cpus=16, active=3), 4)
        self.assertEqual(build_lock.cargo_jobs(self.root, cpus=16, active=4), 3)
        self.assertEqual(build_lock.cargo_jobs(self.root, cpus=4, active=1), 4)
        self.assertEqual(build_lock.nextest_threads(16), 14)
        self.assertEqual(build_lock.nextest_threads(4), 4)
        self.assertEqual(build_lock.nextest_threads(16, active=2), 7)
        self.assertEqual(build_lock.nextest_threads(16, active=4), 3)
        self.assertEqual(build_lock.nextest_threads(2, active=3), 1)
        self.assertEqual(build_lock.nextest_threads(4, active=0), 4)
        os.environ[build_lock.RESERVED_THREADS_ENV] = '1'
        try:
            self.assertEqual(build_lock.cargo_jobs(self.root, cpus=16, active=1), 15)
            self.assertEqual(build_lock.nextest_threads(16), 15)
        finally:
            os.environ.pop(build_lock.RESERVED_THREADS_ENV, None)
        os.environ[build_lock.CARGO_JOBS_ENV] = '6'
        try:
            self.assertEqual(build_lock.cargo_jobs(self.root, cpus=16, active=1), 6)
        finally:
            os.environ.pop(build_lock.CARGO_JOBS_ENV, None)

    def test_stages_of_different_kinds_run_side_by_side(self):
        self.hold('cargo', 'host')
        with self.lease('gradle') as gradle, self.lease('web') as web:
            self.assertEqual(set(gradle.taken), {'gradle'})
            self.assertEqual(set(web.taken), {'web'})
        with self.assertRaisesRegex(TimeoutError, 'cargo slots busy: build'):
            with self.lease('cargo'):
                pass

    def test_cargo_slots_count(self):
        os.environ[build_lock.CARGO_SLOTS_ENV] = '2'
        with self.lease('cargo') as first, self.lease('cargo') as second:
            self.assertNotEqual(first.taken['cargo'].path, second.taken['cargo'].path)
            with self.assertRaises(TimeoutError):
                with self.lease('cargo'):
                    pass

    def test_a_killed_stage_gives_its_lane_back(self):
        holder = self.hold('cargo', 'host')
        kill_tree(holder)
        with self.lease('cargo', timeout=5) as lease:
            self.assertTrue(lease.taken['cargo'].path.exists())

    def test_a_stage_waits_while_build_lock_is_held_and_takes_no_lane(self):
        self.hold(None, 'exclusive')
        with self.assertRaisesRegex(TimeoutError, 'BUILD-LOCK: build'):
            with self.lease('web', timeout=.08, poll=.01):
                pass
        self.assertFalse(build_lock.HandleSlot(self.root / 'lanes/web-1.lock').busy())

    def test_a_stage_waits_for_a_live_release_priority(self):
        (self.root / 'PRIORITY').write_text(f'release pid={os.getpid()}')
        with self.assertRaisesRegex(TimeoutError, 'release priority'):
            with self.lease('web', timeout=.06, poll=.01):
                pass

    def test_build_lock_waits_until_the_stages_are_done(self):
        stop = self.root / 'stage.stop'
        stage = self.hold('cargo', 'stage', seconds=30, stop=stop)
        waiting = threading.Event()
        acquired = threading.Event()
        errors = []
        real_drain = build_lock.drain

        def watching_drain(*args, **kwargs):
            def say(*a, **k):
                if any('waiting for stages to finish' in str(part) for part in a):
                    waiting.set()
            kwargs['say'] = say
            return real_drain(*args, **kwargs)

        def acquire():
            try:
                with mock.patch.object(build_lock, 'drain', side_effect=watching_drain):
                    with build_lock.BuildLock(self.root, timeout=30, poll=.01):
                        acquired.set()
                        self.assertFalse(build_lock.HandleSlot(self.root / 'lanes/cargo-1.lock').busy())
            except BaseException as exc:
                errors.append(exc)

        waiter = threading.Thread(target=acquire)
        waiter.start()
        try:
            self.assertTrue(waiting.wait(timeout=15), 'BuildLock never waited for the stage')
            time.sleep(.05)
            self.assertFalse(acquired.is_set(), 'BuildLock acquired while stage was still running')
            self.assertIsNone(stage.poll())
            self.assertTrue(build_lock.HandleSlot(self.root / 'lanes/cargo-1.lock').busy())
        finally:
            stop.touch()
        waiter.join(timeout=30)
        self.assertFalse(waiter.is_alive())
        self.assertEqual(errors, [])
        self.assertTrue(acquired.is_set())
        self.assertEqual(stage.wait(timeout=30), 0)

    def test_a_gradle_lane_left_by_a_dead_owner_is_named_not_waited_for_or_removed(self):
        lane = self.root / 'gradle-lane'
        lane.mkdir()
        (lane / 'BUILD-LOCK').write_text('dev app C:\\src\\x 2026-11-18 pid=4294967 token=t')
        with build_lock.BuildLock(self.root, timeout=2, poll=.05):
            pass
        self.assertTrue((lane / 'BUILD-LOCK').exists())
        with self.assertRaisesRegex(TimeoutError, 'its owner is gone'):
            with self.lease('gradle'):
                pass

    def test_the_documented_gradle_call_does_not_wait_for_itself(self):
        lane = self.root / 'gradle-lane'
        os.environ[build_lock.GRADLE_ENV] = str(lane)
        result = subprocess.run([sys.executable, build_lock.__file__, '--lock-directory', str(lane), '--timeout', '2',
                                 '--', sys.executable, '-c', 'pass'], capture_output=True, text=True, timeout=20)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_build_lock_gives_up_without_removing_a_stage_lane(self):
        self.hold('gradle', 'gradle')
        result = subprocess.run([sys.executable, build_lock.__file__, '--lock-directory', str(self.root), '--timeout', '0.15',
                                 '--', sys.executable, '-c', 'raise SystemExit("must not run")'],
                                capture_output=True, text=True, timeout=20)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn('stages still running', result.stderr)
        self.assertFalse((self.root / 'BUILD-LOCK').exists())
        self.assertTrue((self.root / 'gradle-lane/BUILD-LOCK').exists())

    def test_an_exclusive_owner_inside_a_stage_does_not_wait_for_its_own_lanes(self):
        with self.lease('cargo'):
            result = subprocess.run([sys.executable, build_lock.__file__, '--lock-directory', str(self.root),
                                     '--timeout', '2', '--', sys.executable, '-c', 'pass'],
                                    capture_output=True, text=True, timeout=20)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_the_gradle_lane_is_the_one_gradle_callers_take(self):
        # `build_lock.py --lock-directory <gradle lane> -- gradlew ...` outside the dev check.
        lane = self.root / 'gradle-lane'
        manual = self.hold(None, 'manual', directory=lane)
        with self.assertRaisesRegex(TimeoutError, 'gradle slots busy: build'):
            with self.lease('gradle'):
                pass
        kill_tree(manual)
        unlink_when_released(lane / 'BUILD-LOCK')  # what a person does after checking the killed owner
        with self.lease('gradle'):
            self.assertIn('test', (lane / 'BUILD-LOCK').read_text())

    def test_private_locks_keep_the_pool_and_gradle_lane_beside_them(self):
        self.assertEqual(build_lock.pool_directory(self.root), self.root.resolve() / 'target-pool')
        self.assertEqual(build_lock.gradle_lane(self.root), self.root.resolve() / 'gradle-lane')
        self.assertEqual(build_lock.pool_directory(build_lock.DEFAULT_DIRECTORY), build_lock.DEFAULT_POOL)
        # Machine-wide RUBYLIGHT_TARGET_POOL / RUBYLIGHT_GRADLE_LANE must not leak into private
        # test lock directories (which would make --drain wait on live workstation builds).
        machine_pool = self.root / 'machine-pool'
        machine_gradle = self.root / 'machine-gradle'
        with mock.patch.dict(os.environ, {
            build_lock.POOL_ENV: str(machine_pool),
            build_lock.GRADLE_ENV: str(machine_gradle),
        }):
            self.assertEqual(build_lock.pool_directory(self.root), self.root.resolve() / 'target-pool')
            self.assertEqual(build_lock.gradle_lane(self.root), self.root.resolve() / 'gradle-lane')
            self.assertEqual(build_lock.pool_directory(build_lock.DEFAULT_DIRECTORY), machine_pool.resolve())
            self.assertEqual(build_lock.gradle_lane(build_lock.DEFAULT_DIRECTORY), machine_gradle.resolve())
            with mock.patch.dict(os.environ, {'RUBYLIGHT_LOCK_DIRECTORY': str(self.root)}):
                self.assertEqual(build_lock.pool_directory(), self.root.resolve() / 'target-pool')
                self.assertEqual(build_lock.gradle_lane(), self.root.resolve() / 'gradle-lane')

    def test_rl_quick_slots_and_python_slots_exclude_each_other(self):
        pool = self.root / 'pool'
        slot = build_lock.HandleSlot(pool / '1.lock')
        self.assertTrue(slot.try_take('python'))
        try:
            other = build_lock.HandleSlot(pool / '1.lock')
            self.assertFalse(other.try_take('other'))
            if shutil.which('pwsh'):
                # As C:\src\rl-env.ps1's Enter-RlSlot opens it.
                script = f"try {{ [IO.File]::Open('{pool / '1.lock'}', 'OpenOrCreate', 'ReadWrite', 'None').Dispose(); 'free' }} catch {{ 'held' }}"
                out = subprocess.run(['pwsh', '-NoProfile', '-Command', script], capture_output=True, text=True, timeout=45)
                self.assertEqual(out.stdout.strip(), 'held')
        finally:
            slot.release()
        self.assertFalse(build_lock.HandleSlot(pool / '1.lock').busy())

    @unittest.skipUnless(os.name == 'nt', 'the script asks Windows for its processes')
    def test_build_ps1_lease_waits_for_the_stages_and_names_them_instead_of_failing(self):
        driver = self.root / 'lease.ps1'
        driver.write_text("""param([string]$Locks)
$ErrorActionPreference = 'Stop'
. $env:CHECK_STREAMS
Initialize-CheckLocks $Locks
$CheckBuildDeadline = 1
$CheckStageWarning = 1
$held = Enter-CheckBuildLock -RespectPriority
try { 'acquired' } finally { Exit-CheckLocks $held -NoPause }
""")
        env = dict(os.environ, CHECK_STREAMS=str(pathlib.Path(__file__).resolve().parents[1] / 'rust/release/check_streams.ps1'))
        stop = self.root / 'stage.stop'
        stage = self.hold('cargo', 'stage', seconds=90, stop=stop)
        child = subprocess.Popen(['pwsh', '-NoProfile', '-File', str(driver), '-Locks', str(self.root)],
                                 stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env)
        lines_q = queue.Queue()
        def pump():
            assert child.stdout is not None
            for line in child.stdout:
                lines_q.put(line)
            lines_q.put(None)
        reader = threading.Thread(target=pump, daemon=True)
        reader.start()
        collected = []
        try:
            deadline = time.monotonic() + 60
            saw_waiting = False
            while not saw_waiting:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    self.fail(f'timed out waiting for dev check warning; output so far:\n{"".join(collected)}')
                try:
                    item = lines_q.get(timeout=remaining)
                except queue.Empty:
                    self.fail(f'timed out waiting for dev check warning; output so far:\n{"".join(collected)}')
                if item is None:
                    self.fail(f'pwsh exited before emitting waiting message; output:\n{"".join(collected)}')
                collected.append(item)
                if 'still waiting for the dev check' in item:
                    saw_waiting = True
            stop.touch()
            self.assertEqual(stage.wait(timeout=30), 0)
            finish_deadline = time.monotonic() + 45
            while True:
                remaining = finish_deadline - time.monotonic()
                if remaining <= 0:
                    self.fail(f'timed out waiting for pwsh to finish; output so far:\n{"".join(collected)}')
                try:
                    item = lines_q.get(timeout=remaining)
                except queue.Empty:
                    self.fail(f'timed out waiting for pwsh to finish; output so far:\n{"".join(collected)}')
                if item is None:
                    break
                collected.append(item)
            returncode = child.wait(timeout=15)
        finally:
            stop.touch()
            if child.poll() is None:
                kill_tree(child)
            if stage.poll() is None:
                kill_tree(stage)
            reader.join(timeout=5)
            if child.stdout is not None:
                child.stdout.close()
        output = ''.join(collected)
        self.assertEqual(returncode, 0, output)
        self.assertIn('still waiting for the dev check', output)
        self.assertIn('acquired', output)
        self.assertLess(output.index('still waiting for the dev check'), output.index('acquired'))
        self.assertFalse((self.root / 'BUILD-LOCK').exists())

    def test_a_manual_gradle_lock_of_a_reused_pid_does_not_count(self):
        # A crashed `build_lock.py --lock-directory <gradle lane>` from before start= was written:
        # its pid now belongs to a process (this one) that started after the file was written.
        lane = self.root / 'gradle-lane'
        lane.mkdir()
        lock = lane / 'BUILD-LOCK'
        lock.write_text(f'build 2026-11-18 pid={os.getpid()} token=t')
        os.utime(lock, (1, 1))
        self.assertFalse(build_lock.FileSlot(lane).busy())
        os.utime(lock, None)
        self.assertTrue(build_lock.FileSlot(lane).busy())

    def test_the_exclusive_lock_names_its_owners_start_as_powershell_does(self):
        with build_lock.BuildLock(self.root):
            text = (self.root / 'BUILD-LOCK').read_text()
        if os.name == 'nt':
            self.assertRegex(text, r' start=\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{7}Z ')
            self.assertTrue(build_lock.priority_alive(text))

    def test_an_interrupted_stage_gives_back_what_it_took(self):
        def interrupt():
            raise KeyboardInterrupt
        groups = build_lock.LANE_GROUPS['cargo'](self.root) + [('broken', interrupt)]
        with self.assertRaises(KeyboardInterrupt):
            with build_lock.StageLease(groups, self.root, 'test', 1, poll=.05, say=lambda *a, **k: None):
                pass
        self.assertFalse(build_lock.HandleSlot(self.root / 'lanes/cargo-1.lock').busy())
        with self.lease('cargo'):
            pass

    def test_a_stage_lists_the_gradle_lane_as_held_by_its_tree(self):
        with self.lease('gradle'):
            self.assertIn(str(self.root.resolve() / 'gradle-lane' / 'BUILD-LOCK'), os.environ[build_lock.LANES_ENV])
        self.assertNotIn(build_lock.LANES_ENV, os.environ)

    def test_missing_default_directory_falls_back_to_localappdata_while_preserving_explicit_default_pool(self):
        local = self.root / 'local'
        with mock.patch.object(build_lock, 'DEFAULT_DIRECTORY', self.root / 'missing-locks'), \
                mock.patch.dict(os.environ, {'LOCALAPPDATA': str(local)}):
            expected = (local / 'ButterpolloRust' / 'locks').resolve()
            if os.name == 'nt':
                self.assertEqual(build_lock.default_directory(), local / 'ButterpolloRust' / 'locks')
                self.assertEqual(build_lock.lock_directory(), expected)
                self.assertEqual(build_lock.pool_directory(), expected / 'target-pool')
                self.assertEqual(build_lock.gradle_lane(), expected / 'gradle-lane')
            self.assertEqual(build_lock.pool_directory(build_lock.DEFAULT_DIRECTORY), build_lock.DEFAULT_POOL)

    @unittest.skipUnless(sys.platform == 'linux', 'Linux build scratch directory')
    def test_linux_build_scratch_uses_the_cache_unless_overridden(self):
        xdg = self.root / 'cache with spaces'
        with mock.patch.dict(os.environ, {'XDG_CACHE_HOME': str(xdg)}):
            os.environ.pop('TMPDIR', None)
            scratch = xdg / 'rubylight-build' / 'tmp'
            for _ in range(2):
                self.assertEqual(build_lock.build_env()['TMPDIR'], str(scratch.resolve()))
            self.assertTrue(scratch.is_dir())
            self.assertEqual(scratch.stat().st_mode & 0o077, 0)
            self.assertNotIn('TMPDIR', os.environ)
            os.environ['TMPDIR'] = str(self.root)
            self.assertEqual(build_lock.build_env()['TMPDIR'], str(self.root))

    def test_non_windows_defaults_use_user_cache_dir_and_respect_xdg_and_env_overrides(self):
        if sys.platform == 'win32':
            self.skipTest('non-Windows cache defaults only')
        xdg = self.root / 'xdg-cache'
        with mock.patch.dict(os.environ, {'XDG_CACHE_HOME': str(xdg)}):
            self.assertEqual(build_lock.default_directory(), xdg / 'rubylight-build')
            self.assertEqual(build_lock.lock_directory(), (xdg / 'rubylight-build').resolve())
            self.assertEqual(build_lock.pool_directory(), xdg / 'rubylight-target-pool')
            self.assertEqual(build_lock.gradle_lane(), (xdg / 'rubylight-build').resolve() / 'gradle-lane')
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop('XDG_CACHE_HOME', None)
            home_cache = pathlib.Path.home() / '.cache'
            self.assertEqual(build_lock.default_directory(), home_cache / 'rubylight-build')
            self.assertEqual(build_lock.pool_directory(), home_cache / 'rubylight-target-pool')
            self.assertFalse(str(build_lock.default_directory()).startswith('/tmp'))
            self.assertFalse(str(build_lock.pool_directory()).startswith('/tmp'))
        custom_lock = self.root / 'custom-locks'
        custom_pool = self.root / 'custom-pool'
        with mock.patch.dict(os.environ, {build_lock.POOL_ENV: str(custom_pool)}):
            self.assertEqual(build_lock.pool_directory(), custom_pool.resolve())
        with mock.patch.dict(os.environ, {'RUBYLIGHT_LOCK_DIRECTORY': str(custom_lock)}):
            self.assertEqual(build_lock.lock_directory(), custom_lock.resolve())
            self.assertEqual(build_lock.pool_directory(), custom_lock.resolve() / 'target-pool')

    def test_concurrent_stage_leases_keep_lanes_held_thread_safe_and_preserve_external_lanes(self):
        os.environ[build_lock.CARGO_SLOTS_ENV] = '2'
        os.environ[build_lock.LANES_ENV] = 'external-parent-lane'
        errors = []

        def worker(idx):
            lane_name = ('cargo', 'gradle', 'web')[idx % 3]
            for _ in range(4):
                with self.lease(lane_name, timeout=5) as lease:
                    held = build_lock.held_lanes()
                    if 'external-parent-lane' not in held:
                        errors.append(f'lost external lane: {held}')
                    for slot in lease.taken.values():
                        if str(slot.path) not in held:
                            errors.append(f'missing own lane {slot.path} in {held}')
                    time.sleep(0.02)

        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            futures = [pool.submit(worker, i) for i in range(4)]
            for future in futures:
                future.result()
        self.assertEqual(errors, [])
        self.assertEqual(os.environ.get(build_lock.LANES_ENV), 'external-parent-lane')

        os.environ.pop(build_lock.LANES_ENV, None)
        errors.clear()
        def clean_worker(lane_name):
            with self.lease(lane_name, timeout=5) as lease:
                held = build_lock.held_lanes()
                for slot in lease.taken.values():
                    if str(slot.path) not in held:
                        errors.append(f'missing {slot.path}')
                time.sleep(0.02)
        with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
            for f in [pool.submit(clean_worker, n) for n in ('cargo', 'gradle', 'web')]:
                f.result()
        self.assertEqual(errors, [])
        self.assertNotIn(build_lock.LANES_ENV, os.environ)

    def test_environ_copy_is_thread_safe_under_concurrent_lane_transitions(self):
        errors = []
        stop = [False]
        copies = [0]

        def copy_worker():
            try:
                while not stop[0]:
                    snap = build_lock.environ_copy()
                    self.assertIsInstance(snap, dict)
                    copies[0] += 1
                    time.sleep(0.0005)
            except Exception as exc:
                errors.append(repr(exc))

        def lease_worker(lane_name):
            for _ in range(10):
                with self.lease(lane_name, timeout=5):
                    time.sleep(0.005)

        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            copier = pool.submit(copy_worker)
            leasers = [pool.submit(lease_worker, n) for n in ('cargo', 'gradle', 'web')]
            for f in leasers:
                f.result()
            stop[0] = True
            copier.result()
        self.assertEqual(errors, [])
        self.assertGreater(copies[0], 0)

    def _make_pool_slot(self, pool, name, mtime):
        slot_dir = pool / name
        slot_dir.mkdir(parents=True, exist_ok=True)
        (slot_dir / 'artifact.bin').write_bytes(b'x')
        owner = pool / f'{name}.owner'
        owner.write_text('C:\\src\\checkout', encoding='utf-8')
        os.utime(owner, (mtime, mtime))
        os.utime(slot_dir, (mtime, mtime))
        return slot_dir

    def test_prune_pool_evicts_oldest_idle_slots_until_free_floor_met(self):
        pool = self.root / 'target-pool'
        oldest = self._make_pool_slot(pool, '1', 1000)
        middle = self._make_pool_slot(pool, 'client-1', 2000)
        newest = self._make_pool_slot(pool, '2', 3000)
        gb = 2 ** 30
        usage = [
            shutil._ntuple_diskusage(500 * gb, 480 * gb, 20 * gb),  # initial check: below 40 GB
            shutil._ntuple_diskusage(500 * gb, 465 * gb, 35 * gb),  # after slot 1: still below 40 GB
            shutil._ntuple_diskusage(500 * gb, 455 * gb, 45 * gb),  # after client-1: floor met -> stop
        ]
        notes = []
        with mock.patch.object(shutil, 'disk_usage', side_effect=usage):
            pruned = build_lock.prune_pool(pool=pool, min_free_gb=40, say=notes.append)
        self.assertEqual(pruned, [oldest.resolve(), middle.resolve()])
        self.assertFalse(oldest.exists())
        self.assertFalse((pool / '1.owner').exists())
        self.assertFalse(middle.exists())
        self.assertFalse((pool / 'client-1.owner').exists())
        self.assertTrue(newest.exists())
        self.assertTrue((pool / '2.owner').exists())
        self.assertEqual(len(notes), 2)

    def test_prune_spares_before_the_only_warm_slot_for_a_workload(self):
        pool = self.root / 'target-pool'
        client = self._make_pool_slot(pool, 'client-1', 1000)
        gradle = self._make_pool_slot(pool, 'gradle-rust', 2000)
        spare = self._make_pool_slot(pool, '1', 3000)
        latest = self._make_pool_slot(pool, '2', 4000)
        gb = 2 ** 30
        usage = [shutil._ntuple_diskusage(500 * gb, (500 - n) * gb, n * gb) for n in (10, 30, 45)]
        with mock.patch.object(shutil, 'disk_usage', side_effect=usage):
            pruned = build_lock.prune_pool(pool=pool, min_free_gb=40, keep=latest)
        self.assertEqual(pruned, [spare.resolve(), client.resolve()])
        self.assertTrue(gradle.exists())
        self.assertTrue(latest.exists())

    def test_prune_pool_never_deletes_busy_or_kept_slots(self):
        pool = self.root / 'target-pool'
        busy_dir = self._make_pool_slot(pool, '1', 1000)
        kept_lock_dir = self._make_pool_slot(pool, '2', 1500)
        kept_dir = self._make_pool_slot(pool, 'client-1', 2000)
        idle_dir = self._make_pool_slot(pool, 'client-2', 2500)
        busy_slot = build_lock.HandleSlot(pool / '1.lock')
        self.assertTrue(busy_slot.try_take('live-build'))
        try:
            pruned = build_lock.prune_pool(
                pool=pool,
                all_idle=True,
                keep=[pool / '2.lock', kept_dir],
            )
            self.assertEqual(pruned, [idle_dir.resolve()])
            self.assertTrue(busy_dir.exists())
            self.assertTrue(kept_lock_dir.exists())
            self.assertTrue(kept_dir.exists())
            self.assertFalse(idle_dir.exists())
        finally:
            busy_slot.release()

    def test_prune_pool_cli_prunes_all_idle_and_preserves_busy(self):
        pool = self.root / 'target-pool'
        busy_dir = self._make_pool_slot(pool, '1', 1000)
        idle_a = self._make_pool_slot(pool, '2', 2000)
        idle_b = self._make_pool_slot(pool, 'custom-slot', 3000)
        (pool / 'custom-slot.lock').touch()
        busy_slot = build_lock.HandleSlot(pool / '1.lock')
        self.assertTrue(busy_slot.try_take('live-build'))
        try:
            rc = build_lock.main(['--prune', '--all', '--lock-directory', str(self.root)])
            self.assertEqual(rc, 0)
            self.assertTrue(busy_dir.exists())
            self.assertFalse(idle_a.exists())
            self.assertFalse(idle_b.exists())
        finally:
            busy_slot.release()

    def test_prune_cli_respects_floor_without_all_and_skips_when_build_lock_held(self):
        pool = self.root / 'target-pool'
        idle = self._make_pool_slot(pool, '1', 1000)
        gb = 2 ** 30
        enough = shutil._ntuple_diskusage(500 * gb, 400 * gb, 100 * gb)
        out = io.StringIO()
        with mock.patch.object(shutil, 'disk_usage', return_value=enough), contextlib.redirect_stdout(out):
            rc = build_lock.main(['--prune', '--lock-directory', str(self.root)])
        self.assertEqual(rc, 0)
        self.assertTrue(idle.exists())
        self.assertIn('nothing to prune', out.getvalue())

        err = io.StringIO()
        with build_lock.BuildLock(self.root, 'active-build'):
            env = dict(os.environ)
            env.pop(build_lock.OWNER_ENV, None)
            with mock.patch.dict(os.environ, env, clear=True), contextlib.redirect_stderr(err):
                rc = build_lock.main(['--prune', '--all', '--lock-directory', str(self.root)])
        self.assertEqual(rc, 1)
        self.assertTrue(idle.exists())
        self.assertIn('BUILD-LOCK held', err.getvalue())

    def test_prune_pool_reports_failed_deletions_and_preserves_owner_marker(self):
        pool = self.root / 'target-pool'
        blocked = self._make_pool_slot(pool, '1', 1000)
        notes = []
        failed = []

        def fail_rmtree(path, **kwargs):
            cb = kwargs.get('onexc') or kwargs.get('onerror')
            if cb is not None:
                err = PermissionError('locked exe')
                cb(os.unlink, str(path / 'artifact.bin'), err if 'onexc' in kwargs else (PermissionError, err, None))

        with mock.patch.object(shutil, 'rmtree', side_effect=fail_rmtree):
            pruned = build_lock.prune_pool(pool=pool, all_idle=True, say=notes.append, errors=failed)
        self.assertEqual(pruned, [])
        self.assertTrue(blocked.exists())
        self.assertTrue((pool / '1.owner').exists())
        self.assertEqual(len(notes), 1)
        self.assertEqual(len(failed), 1)
        self.assertIn('failed to prune idle target slot', notes[0])
        self.assertIn('locked exe', notes[0])

    def test_build_lock_uses_peek_on_transient_permission_error_and_file_slot_raises_on_release_error(self):
        with mock.patch.object(build_lock, 'read', side_effect=PermissionError('writing')), \
                mock.patch.object(build_lock, 'priority_alive', return_value=True):
            # Both PRIORITY and BUILD-LOCK PermissionError count as busy instead of crashing enter.
            self.assertEqual(build_lock.peek(self.root / 'PRIORITY'), '(owner is writing PRIORITY)')
        orig_read = build_lock.read
        calls = []

        def flaky_read(path):
            calls.append(path.name)
            if path.name == 'PRIORITY' and len(calls) == 1:
                raise PermissionError('powershell writing priority')
            if path.name == 'BUILD-LOCK' and len(calls) == 2:
                raise PermissionError('powershell writing lock')
            return orig_read(path)

        with mock.patch.object(build_lock, 'read', side_effect=flaky_read), \
                mock.patch.object(build_lock, 'priority_alive', side_effect=lambda txt, *_a: 'PRIORITY' in txt):
            with build_lock.BuildLock(self.root, 'waiter', timeout=0.2, poll=0.01):
                self.assertGreaterEqual(len(calls), 2)

        slot = build_lock.FileSlot(self.root / 'gradle')
        self.assertTrue(slot.try_take('gradle-test'))
        with mock.patch.object(build_lock, 'read', side_effect=PermissionError('locked')), \
                mock.patch.object(time, 'sleep'):
            with self.assertRaises(PermissionError):
                slot.release()
        unlink_when_released(self.root / 'gradle' / 'BUILD-LOCK')

    def test_stage_lease_auto_prunes_on_cargo_and_respects_zero_env_disable(self):
        pool = self.root / 'target-pool'
        idle_a = self._make_pool_slot(pool, '1', 1000)
        idle_b = self._make_pool_slot(pool, '2', 2000)
        gb = 2 ** 30
        low = shutil._ntuple_diskusage(500 * gb, 490 * gb, 10 * gb)
        os.environ[build_lock.MIN_FREE_GB_ENV] = '0'
        with mock.patch.object(shutil, 'disk_usage', return_value=low):
            with self.lease('cargo'):
                pass
        self.assertTrue(idle_a.exists())
        self.assertTrue(idle_b.exists())
        os.environ[build_lock.MIN_FREE_GB_ENV] = '40'
        groups = build_lock.LANE_GROUPS['cargo'](self.root) + [
            ('host target', lambda: [build_lock.HandleSlot(pool / '1.lock')]),
        ]
        with mock.patch.object(shutil, 'disk_usage', return_value=low):
            with build_lock.StageLease(groups, self.root, 'test', 0, poll=.05, say=lambda *a, **k: None):
                pass
        self.assertTrue(idle_a.exists())
        self.assertFalse(idle_b.exists())

    def test_prune_pool_falls_back_on_non_finite_min_free_gb(self):
        pool = self.root / 'target-pool'
        idle = self._make_pool_slot(pool, '1', 1000)
        gb = 2 ** 30
        enough = shutil._ntuple_diskusage(500 * gb, 400 * gb, 100 * gb)
        for bad in ('nan', 'inf', '-inf', 'not-a-number'):
            os.environ[build_lock.MIN_FREE_GB_ENV] = bad
            with mock.patch.object(shutil, 'disk_usage', return_value=enough):
                self.assertEqual(build_lock.prune_pool(pool=pool), [])
        self.assertTrue(idle.exists())
        with mock.patch.object(shutil, 'disk_usage', return_value=enough):
            self.assertEqual(build_lock.prune_pool(pool=pool, min_free_gb=float('nan')), [])
            self.assertEqual(build_lock.prune_pool(pool=pool, min_free_gb=float('inf')), [])

    def test_min_free_gb_clamps_stale_parent_env_to_environment_d_config(self):
        with tempfile.TemporaryDirectory() as home:
            conf = pathlib.Path(home) / '.config' / 'environment.d' / '60-dev-perf.conf'
            conf.parent.mkdir(parents=True)
            conf.write_text('# guardrail\nRUBYLIGHT_POOL_MIN_FREE_GB=120\n', encoding='utf-8')
            with mock.patch.object(build_lock.sys, 'platform', 'linux'), \
                    mock.patch.object(build_lock.pathlib.Path, 'home', return_value=pathlib.Path(home)):
                os.environ[build_lock.MIN_FREE_GB_ENV] = '250'
                self.assertEqual(build_lock._min_free_gb(), 120.0)
                os.environ[build_lock.MIN_FREE_GB_ENV] = '40'
                self.assertEqual(build_lock._min_free_gb(), 40.0)
                self.assertEqual(build_lock._min_free_gb(250), 250.0)

    def test_prune_pool_cooldown_skips_within_window_unless_below_half_floor(self):
        # prune_pool resolves the pool: a Windows temp path may be a short 8.3 name.
        pool = (self.root / 'target-pool').resolve()
        idle_a = self._make_pool_slot(pool, '1', 1000)
        idle_b = self._make_pool_slot(pool, '2', 2000)
        idle_c = self._make_pool_slot(pool, '3', 3000)
        gb = 2 ** 30
        # 80 GB free vs 120 GB floor: below floor, but >= half floor (60 GB).
        mid = shutil._ntuple_diskusage(500 * gb, 420 * gb, 80 * gb)
        # First call prunes idle_a (leaving idle_b, idle_c) and records the stamp.
        enough = shutil._ntuple_diskusage(500 * gb, 370 * gb, 130 * gb)
        with mock.patch.object(shutil, 'disk_usage', side_effect=[mid, enough]):
            pruned = build_lock.prune_pool(pool=pool, min_free_gb=120, cooldown=600)
        self.assertEqual(pruned, [idle_a])
        self.assertTrue((pool / build_lock.PRUNE_STAMP_NAME).exists())
        # Second call within 10 minutes with free >= half floor skips pruning.
        with mock.patch.object(shutil, 'disk_usage', return_value=mid):
            self.assertEqual(build_lock.prune_pool(pool=pool, min_free_gb=120, cooldown=600), [])
        self.assertTrue(idle_b.exists())
        # Drop below half the floor (50 GB < 60 GB): bypasses cooldown immediately.
        urgent = shutil._ntuple_diskusage(500 * gb, 450 * gb, 50 * gb)
        with mock.patch.object(shutil, 'disk_usage', side_effect=[urgent, enough]):
            pruned = build_lock.prune_pool(pool=pool, min_free_gb=120, cooldown=600)
        self.assertEqual(pruned, [idle_b])
        # Age the stamp past 10 minutes: pruning runs again even when free >= half floor.
        stamp = pool / build_lock.PRUNE_STAMP_NAME
        old = time.time() - 601
        os.utime(stamp, (old, old))
        idle_d = self._make_pool_slot(pool, '4', 4000)
        with mock.patch.object(shutil, 'disk_usage', side_effect=[mid, enough]):
            pruned = build_lock.prune_pool(pool=pool, min_free_gb=120, cooldown=600)
        self.assertEqual(pruned, [idle_c])
        self.assertTrue(idle_d.exists())

class CargoHint(unittest.TestCase):
    def stderr(self, lane, target, cargo_args=('test',)):
        with tempfile.TemporaryDirectory() as directory, \
                mock.patch.dict(os.environ, {'CARGO_TARGET_DIR': target}), \
                mock.patch.object(build_lock.subprocess, 'Popen'), \
                mock.patch.object(build_lock, 'wait_child', return_value=7), \
                mock.patch.object(build_lock, 'prune_pool'), \
                contextlib.redirect_stderr(io.StringIO()) as stderr:
            if not target:
                del os.environ['CARGO_TARGET_DIR']
            argv = ['--lock-directory', directory, '--lane', lane, '--', 'cargo', *cargo_args]
            self.assertEqual(build_lock.main(argv), 7)
        return stderr.getvalue()

    def test_a_cargo_lane_without_a_target_dir_names_dev_cargo(self):
        hint = self.stderr('cargo', '')
        self.assertIn('python tools/dev.py cargo -- ', hint)
        self.assertEqual(hint.count('\n'), 1)
        self.assertNotIn('dev.py cargo', self.stderr('cargo', 'x'))
        self.assertNotIn('dev.py cargo', self.stderr('web', ''))

    def test_no_hint_with_a_target_dir_argument_or_without_a_build(self):
        for argv in (['build', '--target-dir', 'x'], ['build', '--target-dir=x'], ['fmt'], ['metadata'], ['tree'],
                     ['--version'], ['locate-project'], ['pkgid'], ['+stable', '--color', 'never', 'fmt']):
            self.assertNotIn('dev.py cargo', self.stderr('cargo', '', argv), argv)
        for argv in (['build'], ['--color', 'never', 'build'], ['test', '--', '--target-dir', 'x']):
            self.assertIn('dev.py cargo', self.stderr('cargo', '', argv), argv)

    @unittest.skipUnless(os.name == 'nt', 'Windows priority classes')
    def test_wait_child_lowers_normal_priority_child_to_below_normal_on_windows(self):
        script = (
            'import ctypes, sys, time; k = ctypes.windll.kernel32; '
            'k.GetCurrentProcess.restype = ctypes.c_void_p; '
            'k.GetPriorityClass.argtypes = [ctypes.c_void_p]; k.GetPriorityClass.restype = ctypes.c_ulong; '
            'p = k.GetCurrentProcess(); '
            'deadline = time.monotonic() + 2.0\n'
            'while k.GetPriorityClass(p) == 0x20 and time.monotonic() < deadline: time.sleep(0.01)\n'
            'print(hex(k.GetPriorityClass(p)))'
        )
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop(build_lock.NORMAL_PRIORITY_ENV, None)
            child = subprocess.Popen([sys.executable, '-c', script], creationflags=build_lock.NORMAL_PRIORITY_CLASS,
                                     stdout=subprocess.PIPE, text=True)
            self.assertEqual(build_lock.wait_child(child), 0)
            out = child.stdout.read().strip()
            child.stdout.close()
            self.assertEqual(out, hex(build_lock.BELOW_NORMAL_PRIORITY_CLASS))
        with mock.patch.dict(os.environ, {build_lock.NORMAL_PRIORITY_ENV: '1'}):
            child = subprocess.Popen([sys.executable, '-c', 'import ctypes; k = ctypes.windll.kernel32; '
                                      'k.GetCurrentProcess.restype = ctypes.c_void_p; '
                                      'k.GetPriorityClass.argtypes = [ctypes.c_void_p]; '
                                      'k.GetPriorityClass.restype = ctypes.c_ulong; '
                                      'print(hex(k.GetPriorityClass(k.GetCurrentProcess())))'],
                                     creationflags=build_lock.NORMAL_PRIORITY_CLASS,
                                     stdout=subprocess.PIPE, text=True)
            self.assertEqual(build_lock.wait_child(child), 0)
            out = child.stdout.read().strip()
            child.stdout.close()
            self.assertEqual(out, hex(build_lock.NORMAL_PRIORITY_CLASS))

    @unittest.skipIf(os.name == 'nt', 'POSIX nice levels')
    def test_posix_priority_lowering_respects_normal_only_and_opt_out(self):
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop(build_lock.NORMAL_PRIORITY_ENV, None)
            with mock.patch.object(os, 'getpriority', return_value=0) as gp, \
                    mock.patch.object(os, 'setpriority') as sp:
                self.assertTrue(build_lock.lower_process_priority(1234))
                gp.assert_called_once_with(os.PRIO_PROCESS, 1234)
                sp.assert_called_once_with(os.PRIO_PROCESS, 1234, build_lock.POSIX_BUILD_NICE)
            for existing in (5, 10, -4):
                with mock.patch.object(os, 'getpriority', return_value=existing), \
                        mock.patch.object(os, 'setpriority') as sp:
                    self.assertFalse(build_lock.lower_process_priority(1234))
                    sp.assert_not_called()
            self.assertFalse(build_lock.lower_process_priority(True))
            self.assertFalse(build_lock.lower_process_priority(-1))
        with mock.patch.dict(os.environ, {build_lock.NORMAL_PRIORITY_ENV: '1'}):
            with mock.patch.object(os, 'getpriority', return_value=0), \
                    mock.patch.object(os, 'setpriority') as sp:
                self.assertFalse(build_lock.lower_process_priority(1234))
                sp.assert_not_called()
        if hasattr(os, 'getpriority') and os.getpriority(os.PRIO_PROCESS, 0) == 0:
            probe = 'import os; print(os.getpriority(os.PRIO_PROCESS, 0))'
            with tempfile.TemporaryDirectory() as directory:
                env = dict(os.environ)
                env.pop(build_lock.NORMAL_PRIORITY_ENV, None)
                res = subprocess.run([sys.executable, build_lock.__file__, '--lock-directory', directory,
                                      '--lane', 'web', '--', sys.executable, '-c', probe],
                                     env=env, capture_output=True, text=True, timeout=20)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual(res.stdout.strip(), str(build_lock.POSIX_BUILD_NICE))
                env[build_lock.NORMAL_PRIORITY_ENV] = '1'
                res = subprocess.run([sys.executable, build_lock.__file__, '--lock-directory', directory,
                                      '--lane', 'web', '--', sys.executable, '-c', probe],
                                     env=env, capture_output=True, text=True, timeout=20)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual(res.stdout.strip(), '0')

    def test_stage_lease_waits_in_fifo_order_and_reaps_dead_tickets(self):
        root = pathlib.Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        queue_dir = root / 'lanes' / '.queue'
        queue_dir.mkdir(parents=True, exist_ok=True)
        # An unlocked stale ticket from a crashed waiter must be reaped, not block live callers.
        dead = queue_dir / '00000000000000000001-1-1-deadbe-cargo.ticket'
        dead.touch()
        lane = build_lock.HandleSlot(root / 'lanes' / 'cargo-1.lock')
        self.assertTrue(lane.try_take('holder'))
        order = []
        first_queued = threading.Event()
        second_queued = threading.Event()

        def waiter(tag, ready, wait_for=None):
            if wait_for is not None:
                wait_for.wait(5)
            def on_say(msg, **_):
                if 'waiting:' in msg:
                    ready.set()
            with build_lock.StageLease(
                [('cargo', lambda: [build_lock.HandleSlot(root / 'lanes' / 'cargo-1.lock')])],
                root, tag, timeout=10, poll=0.02, say=on_say,
            ):
                order.append(tag)
                time.sleep(0.03)

        t1 = threading.Thread(target=waiter, args=('first', first_queued))
        t2 = threading.Thread(target=waiter, args=('second', second_queued, first_queued))
        t1.start()
        self.assertTrue(first_queued.wait(5))
        # Ensure first's ticket timestamp precedes second's.
        time.sleep(0.05)
        t2.start()
        self.assertTrue(second_queued.wait(5))
        time.sleep(0.05)
        lane.release()
        t1.join(timeout=10)
        t2.join(timeout=10)
        self.assertEqual(order, ['first', 'second'])
        self.assertFalse(dead.exists())
        self.assertEqual(list(queue_dir.glob('*.ticket')), [])

    def test_a_release_check_goes_to_the_front_of_the_line(self):
        root = pathlib.Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        slot = lambda: build_lock.HandleSlot(root / 'lanes' / 'cargo-1.lock')
        lane, order, queued = slot(), [], {'helper': threading.Event(), 'release': threading.Event()}
        self.assertTrue(lane.try_take('holder'))

        def waiter(tag):
            with build_lock.StageLease([('cargo', lambda: [slot()])], root, tag, timeout=10, poll=0.02,
                                       say=lambda msg, **_: queued[tag].set()):
                order.append(tag)

        helper, release = (threading.Thread(target=waiter, args=(tag,)) for tag in queued)
        helper.start()
        self.assertTrue(queued['helper'].wait(5))
        with mock.patch.dict(os.environ, {build_lock.FIRST_ENV: '1'}):
            release.start()
            self.assertTrue(queued['release'].wait(5))
        time.sleep(0.05)
        lane.release()
        helper.join(10), release.join(10)
        self.assertEqual(order, ['release', 'helper'])

    def test_a_busy_target_folder_lets_others_pass_but_keeps_the_place_in_line(self):
        root = pathlib.Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        slot = lambda name: build_lock.HandleSlot(root / 'lanes' / f'{name}.lock')
        tickets = lambda: list((root / 'lanes' / '.queue').glob('*.ticket'))
        def until(ready):
            deadline = time.monotonic() + 10
            while not ready():
                self.assertLess(time.monotonic(), deadline)
                time.sleep(0.005)
        def take(held):
            until(lambda: held.try_take('holder'))
        lane, folder, order, said = slot('cargo-1'), slot('check'), [], []
        take(lane), take(folder)

        def waiter(tag, *names):
            with build_lock.StageLease([(name, lambda name=name: [slot('cargo-1' if name == 'cargo' else name)]) for name in names],
                                       root, tag, timeout=10, poll=0.01, say=lambda msg, **_: said.append(msg)):
                order.append(tag)

        first = threading.Thread(target=waiter, args=('first', 'cargo', 'check'))
        first.start()
        until(lambda: len(tickets()) == 1)
        lane.release()
        until(lambda: any('first waiting: check slots busy' in line for line in said))
        until(lambda: not tickets())
        # The line is open for others now: one of them builds, the next one waits.
        take(lane)
        second = threading.Thread(target=waiter, args=('second', 'cargo'))
        second.start()
        until(lambda: any(line.startswith('second waiting') for line in said))
        folder.release()
        until(lambda: len(tickets()) == 2)
        lane.release()
        first.join(10), second.join(10)
        self.assertEqual(order, ['first', 'second'])
        self.assertEqual(tickets(), [])

    def test_stage_lease_cancel_aborts_wait_immediately(self):
        root = pathlib.Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        lane = build_lock.HandleSlot(root / 'lanes' / 'cargo-1.lock')
        self.assertTrue(lane.try_take('holder'))
        cancelled = threading.Event()
        try:
            timer = threading.Timer(0.08, cancelled.set)
            timer.start()
            t0 = time.monotonic()
            with self.assertRaises(build_lock.LeaseCancelled):
                with build_lock.StageLease(
                    [('cargo', lambda: [build_lock.HandleSlot(root / 'lanes' / 'cargo-1.lock')])],
                    root, 'waiter', timeout=30, poll=0.02, say=lambda *a, **k: None,
                    cancel=cancelled.is_set,
                ):
                    pass
            timer.cancel()
            self.assertLess(time.monotonic() - t0, 5.0)
        finally:
            lane.release()


class GradleWrapperLane(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(temp.cleanup)
        self.root = pathlib.Path(temp.name)
        self.lock_dir = self.root / 'locks'
        self.lock_dir.mkdir()
        self.gradlew = pathlib.Path(__file__).resolve().parents[1] / 'client' / 'gradlew'
        self.children = []

    def tearDown(self):
        for child in self.children:
            kill_tree(child)

    def _clean_env(self, **extra):
        env = dict(os.environ)
        for name in (build_lock.OWNER_ENV, build_lock.PATH_ENV, build_lock.LANES_ENV,
                     build_lock.POOL_ENV, build_lock.GRADLE_ENV, 'RUBYLIGHT_LOCK_DIRECTORY',
                     'RUBYLIGHT_GRADLEW_LOCKED', 'RUBYLIGHT_NO_GRADLE_LOCK', 'CI'):
            env.pop(name, None)
        env['RUBYLIGHT_LOCK_DIRECTORY'] = str(self.lock_dir)
        env.update(extra)
        return env

    def _make_fake_java(self, exit_code=0):
        java_home = self.root / 'fake-jdk'
        java_bin = java_home / 'bin' / 'java'
        java_bin.parent.mkdir(parents=True, exist_ok=True)
        marker = self.root / 'java.ran'
        java_bin.write_text(
            '#!/bin/sh\n'
            f'printf "%s\\n" "$*" >> "{marker}"\n'
            f'exit {exit_code}\n',
            encoding='utf-8',
        )
        java_bin.chmod(0o755)
        return java_home, marker

    def test_nested_gradle_lane_reuses_ancestor_lane_and_exclusive_lock(self):
        env = self._clean_env()
        lock_file = self.lock_dir / 'gradle-lane' / 'BUILD-LOCK'
        with mock.patch.dict(os.environ, env, clear=True):
            groups = build_lock.LANE_GROUPS['gradle'](self.lock_dir)
            with build_lock.StageLease(groups, self.lock_dir, 'outer-gradle', 5, poll=.01, say=lambda *a, **k: None):
                before = lock_file.read_text()
                res = subprocess.run([sys.executable, build_lock.__file__, '--lock-directory', str(self.lock_dir),
                                      '--lane', 'gradle', '--timeout', '0', '--',
                                      sys.executable, '-c', 'import sys; sys.exit(9)'],
                                     capture_output=True, text=True, timeout=20)
                self.assertEqual(res.returncode, 9, res.stdout + res.stderr)
                self.assertEqual(lock_file.read_text(), before)
            self.assertFalse(lock_file.exists())

            # Exclusive lock on gradle-lane directly (documented manual form) must not nest gradle-lane/gradle-lane.
            lane_dir = self.lock_dir / 'gradle-lane'
            with build_lock.BuildLock(lane_dir, 'manual-gradle', 5, poll=.01, drain=False):
                before = lock_file.read_text()
                res = subprocess.run([sys.executable, build_lock.__file__, '--lane', 'gradle', '--timeout', '0', '--',
                                      sys.executable, '-c', 'import sys; sys.exit(5)'],
                                     capture_output=True, text=True, timeout=20)
                self.assertEqual(res.returncode, 5, res.stdout + res.stderr)
                self.assertEqual(lock_file.read_text(), before)
                self.assertFalse((lane_dir / 'gradle-lane').exists())

    @unittest.skipIf(os.name == 'nt', 'POSIX gradlew wrapper')
    def test_gradlew_waits_for_gradle_lane_and_bypasses_info_flags(self):
        java_home, marker = self._make_fake_java(exit_code=11)
        env = self._clean_env(JAVA_HOME=str(java_home))

        # Hold gradle-lane in a separate process until stop file is created.
        held = self.root / 'held'
        stop = self.root / 'stop'
        holder = subprocess.Popen(
            [sys.executable, build_lock.__file__, '--lock-directory', str(self.lock_dir),
             '--lane', 'gradle', '--timeout', '10', '--',
             sys.executable, '-c', HOLD, str(held), '30', str(stop)],
            env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        self.children.append(holder)
        deadline = time.monotonic() + 15
        while not held.exists():
            self.assertIsNone(holder.poll())
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.01)

        # Info/control flags (--status) must bypass the lock immediately.
        status_res = subprocess.run([str(self.gradlew), '--status'], env=env,
                                    capture_output=True, text=True, timeout=15)
        self.assertEqual(status_res.returncode, 11, status_res.stderr)
        self.assertTrue(marker.exists())
        marker.unlink()

        # Build tasks must wait for gradle-lane, then run and return the exact exit code.
        waiter = subprocess.Popen([str(self.gradlew), ':app:testDebugUnitTest'], env=env,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.children.append(waiter)
        wait_line = ''
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            line = waiter.stdout.readline()
            if not line:
                break
            if 'gradle slots busy' in line:
                wait_line = line
                break
        self.assertIn('gradle slots busy', wait_line)
        self.assertIsNone(waiter.poll())
        self.assertFalse(marker.exists())

        stop.touch()
        holder.wait(timeout=15)
        _, err = waiter.communicate(timeout=15)
        self.assertEqual(waiter.returncode, 11, err)
        self.assertTrue(marker.exists())
        self.assertIn(':app:testDebugUnitTest', marker.read_text(encoding='utf-8'))

        # Re-entering gradlew from inside an already-held gradle lane must not deadlock,
        # even when --lock-directory is passed without RUBYLIGHT_LOCK_DIRECTORY set in env.
        marker.unlink()
        env_no_lock_dir = dict(env)
        env_no_lock_dir.pop('RUBYLIGHT_LOCK_DIRECTORY', None)
        nested = subprocess.run(
            [sys.executable, build_lock.__file__, '--lock-directory', str(self.lock_dir),
             '--lane', 'gradle', '--timeout', '2', '--', str(self.gradlew), ':app:assembleDebug'],
            env=env_no_lock_dir, capture_output=True, text=True, timeout=20,
        )
        self.assertEqual(nested.returncode, 11, nested.stdout + nested.stderr)
        self.assertIn(':app:assembleDebug', marker.read_text(encoding='utf-8'))

    @unittest.skipIf(os.name == 'nt', 'POSIX gradlew wrapper')
    def test_nested_gradlew_does_not_abba_deadlock_under_concurrent_build_lock_or_priority(self):
        java_home, marker = self._make_fake_java(exit_code=0)
        env = self._clean_env(JAVA_HOME=str(java_home))
        with mock.patch.dict(os.environ, env, clear=True):
            groups = build_lock.LANE_GROUPS['gradle'](self.lock_dir)
            with build_lock.StageLease(groups, self.lock_dir, 'outer-gradle', 5, poll=.01, say=lambda *a, **k: None):
                # Simulate another process arriving with BUILD-LOCK and live PRIORITY while
                # draining this gradle lane.
                (self.lock_dir / 'BUILD-LOCK').write_text(f'other-exclusive pid={os.getpid()} token=x', encoding='utf-8')
                (self.lock_dir / 'PRIORITY').write_text(f'release pid={os.getpid()}', encoding='utf-8')
                res = subprocess.run([str(self.gradlew), ':app:testDebugUnitTest'],
                                     capture_output=True, text=True, timeout=15)
                self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                self.assertTrue(marker.exists())
                # Also verify direct nested build_lock.py --lane gradle avoids AB-BA deadlock.
                res2 = subprocess.run([sys.executable, build_lock.__file__, '--lock-directory', str(self.lock_dir),
                                       '--lane', 'gradle', '--timeout', '1', '--',
                                       sys.executable, '-c', 'pass'],
                                      capture_output=True, text=True, timeout=15)
                self.assertEqual(res2.returncode, 0, res2.stdout + res2.stderr)
                (self.lock_dir / 'BUILD-LOCK').unlink()
                (self.lock_dir / 'PRIORITY').unlink()

    @unittest.skipIf(os.name == 'nt', 'POSIX SIGTERM handling')
    def test_sigterm_to_gradlew_cleans_up_child_and_releases_gradle_lane(self):
        java_home = self.root / 'fake-jdk-sleep'
        java_bin = java_home / 'bin' / 'java'
        java_bin.parent.mkdir(parents=True, exist_ok=True)
        started = self.root / 'java.started'
        java_bin.write_text(
            '#!/bin/sh\n'
            f'touch "{started}"\n'
            'exec sleep 30\n',
            encoding='utf-8',
        )
        java_bin.chmod(0o755)
        env = self._clean_env(JAVA_HOME=str(java_home))
        lock_file = self.lock_dir / 'gradle-lane' / 'BUILD-LOCK'

        # Case 1: SIGTERM while fake java is running under gradle-lane.
        proc = subprocess.Popen([str(self.gradlew), ':app:testDebugUnitTest'], env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.children.append(proc)
        deadline = time.monotonic() + 15
        while not started.exists():
            self.assertIsNone(proc.poll())
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.01)
        self.assertTrue(lock_file.exists())
        proc.terminate()
        out, err = proc.communicate(timeout=15)
        self.assertEqual(proc.returncode, 128 + signal.SIGTERM, out + err)
        self.assertFalse(lock_file.exists(), 'gradle-lane BUILD-LOCK leaked after SIGTERM')

        # Case 2: SIGTERM while waiting on a busy gradle-lane.
        held = self.root / 'held-sigterm'
        stop = self.root / 'stop-sigterm'
        holder = subprocess.Popen(
            [sys.executable, build_lock.__file__, '--lock-directory', str(self.lock_dir),
             '--lane', 'gradle', '--timeout', '10', '--',
             sys.executable, '-c', HOLD, str(held), '30', str(stop)],
            env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        self.children.append(holder)
        deadline = time.monotonic() + 15
        while not held.exists():
            self.assertIsNone(holder.poll())
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.01)
        waiter = subprocess.Popen([str(self.gradlew), ':app:testDebugUnitTest'], env=env,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.children.append(waiter)
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            if 'gradle slots busy' in waiter.stdout.readline():
                break
        waiter.terminate()
        waiter.communicate(timeout=15)
        self.assertEqual(waiter.returncode, 128 + signal.SIGTERM)
        self.assertTrue(lock_file.exists(), 'holder lock must stay intact')
        stop.touch()
        holder.wait(timeout=15)
        self.assertFalse(lock_file.exists())

    @unittest.skipIf(os.name == 'nt', 'POSIX gradlew wrapper')
    def test_gradlew_bypasses_ci_opt_out_standalone_and_locks_help_and_spaces(self):
        java_home, marker = self._make_fake_java(exit_code=0)
        env = self._clean_env(JAVA_HOME=str(java_home))

        # Hold gradle-lane so any non-bypassed gradlew invocation must wait.
        held = self.root / 'held-bypass'
        stop = self.root / 'stop-bypass'
        holder = subprocess.Popen(
            [sys.executable, build_lock.__file__, '--lock-directory', str(self.lock_dir),
             '--lane', 'gradle', '--timeout', '10', '--',
             sys.executable, '-c', HOLD, str(held), '30', str(stop)],
            env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        self.children.append(holder)
        deadline = time.monotonic() + 15
        while not held.exists():
            self.assertIsNone(holder.poll())
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.01)

        # CI=true and RUBYLIGHT_NO_GRADLE_LOCK=1 bypass the lock immediately.
        for extra in ({'CI': 'true'}, {'RUBYLIGHT_NO_GRADLE_LOCK': '1'}):
            marker.unlink(missing_ok=True)
            res = subprocess.run([str(self.gradlew), ':app:testDebugUnitTest'],
                                 env={**env, **extra}, capture_output=True, text=True, timeout=15)
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertTrue(marker.exists())

        # Standalone checkout without ../tools/build_lock.py bypasses silently.
        standalone = self.root / 'standalone client'
        standalone.mkdir()
        standalone_gradlew = standalone / 'gradlew'
        shutil.copy2(self.gradlew, standalone_gradlew)
        marker.unlink(missing_ok=True)
        res = subprocess.run([str(standalone_gradlew), ':app:testDebugUnitTest'],
                             env=env, capture_output=True, text=True, timeout=15)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertTrue(marker.exists())

        # `help` task must NOT bypass gradle-lane (it boots a full Gradle daemon).
        marker.unlink(missing_ok=True)
        help_waiter = subprocess.Popen([str(self.gradlew), 'help'], env=env,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.children.append(help_waiter)
        wait_line = ''
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            line = help_waiter.stdout.readline()
            if not line:
                break
            if 'gradle slots busy' in line:
                wait_line = line
                break
        self.assertIn('gradle slots busy', wait_line)
        self.assertFalse(marker.exists())
        stop.touch()
        holder.wait(timeout=15)
        help_waiter.communicate(timeout=15)
        self.assertEqual(help_waiter.returncode, 0)
        self.assertTrue(marker.exists())

        # Checkout path containing spaces works cleanly through build_lock.py.
        repo_spaces = self.root / 'repo with spaces'
        (repo_spaces / 'client').mkdir(parents=True)
        (repo_spaces / 'tools').mkdir(parents=True)
        shutil.copy2(self.gradlew, repo_spaces / 'client' / 'gradlew')
        shutil.copy2(pathlib.Path(build_lock.__file__), repo_spaces / 'tools' / 'build_lock.py')
        marker.unlink(missing_ok=True)
        res = subprocess.run([str(repo_spaces / 'client' / 'gradlew'), ':app:testDebugUnitTest'],
                             env=env, capture_output=True, text=True, timeout=15)
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
        self.assertTrue(marker.exists())


if __name__ == '__main__':
    unittest.main()
