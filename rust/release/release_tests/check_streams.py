import pathlib, sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import base64, contextlib, ctypes, hashlib, importlib.util, io, json, os, pathlib, re, shutil, subprocess, sys, tarfile, tempfile, textwrap, tomllib, unittest
import urllib.error, urllib.request, zipfile
import xml.etree.ElementTree as ET
from unittest import mock
import signed_files
import yaml


ROOT = pathlib.Path(__file__).resolve().parents[3]
BASH = pathlib.Path(os.environ.get('ProgramFiles', ''), 'Git/bin/bash.exe') if os.name == 'nt' else shutil.which('bash')


NS = '{http://signpath.io/artifact-configuration/v1}'

FAKE_QUIET = """import json, os, sys
args = sys.argv[1:]
timeout = float(args[args.index('--timeout') + 1])
with open(os.environ['FAKE_LOG'], 'a') as log:
    log.write(f'{timeout:g}\\n')
if os.environ.get('FAKE_QUIET_FAIL'):
    sys.exit(2)
waited = min(timeout, float(os.environ.get('FAKE_WAITED', '1')))
with open(args[args.index('--out') + 1], 'w') as out:
    json.dump(dict(quiet=waited < timeout, waited_seconds=waited, cpu_percent=5.0, busy_tools=[]), out)
"""
# Records the locks it streamed under, and steals BUILD-LOCK when asked, as
# a session breaking it as stale would.
FAKE_E2E = """import json, os, pathlib, sys
args = sys.argv[1:]
work = pathlib.Path(args[args.index('--work') + 1])
quiet = json.loads(pathlib.Path(args[args.index('--quiet-wait') + 1]).read_text())
locks = pathlib.Path(os.environ['FAKE_LOCKS'])
runs = work / 'runs.jsonl'
done = len(runs.read_text().splitlines()) if runs.exists() else 0
codes = os.environ['FAKE_CODES'].split(',')
code = int(codes[min(done, len(codes) - 1)])
held = {name: (locks / name).read_text() if (locks / name).exists() else None for name in ('GPU-LOCK', 'BUILD-LOCK')}
with open(runs, 'a') as out:
    out.write(json.dumps(held) + '\\n')
if os.environ.get('FAKE_STEAL'):
    (locks / 'BUILD-LOCK').write_text('thief 2026-10-29 pid=1')
case = work / 'e2e-hevc'
case.mkdir(exist_ok=True)
result = dict(passed=code == 0, failures=[] if code == 0 else ['frame delivery has excessive gaps'], quiet_wait=quiet)
if code == 3 and os.environ.get('FAKE_REPORT_FAILURE'):
    (case / 'result.json').write_text('{')
    sys.exit(code)
if code == 3:
    result['gpu_hang'] = 'slow encoder call call="AMF QueryOutput" elapsed_ms=3000'
(case / 'result.json').write_text(json.dumps(result))
sys.exit(code)
"""
DRIVER = """param([string]$Locks, [string]$Run, [switch]$GpuLockHeld)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$python = $env:FAKE_PYTHON
$tools = $env:FAKE_TOOLS
. $env:CHECK_STREAMS
Initialize-CheckLocks $Locks -GpuLockHeld:$GpuLockHeld
$CheckLockPause = 0; $CheckLockBackoff = if ($env:FAKE_LOCK_BACKOFF) { [double] $env:FAKE_LOCK_BACKOFF } else { 0.2 }; $CheckLockPoll = 0.1
if ($env:FAKE_GPU_DEADLINE) { $CheckGpuDeadline = [double] $env:FAKE_GPU_DEADLINE; $CheckGpuWarning = 0.3 }
if ($env:FAKE_BUILD_DEADLINE) { $CheckBuildDeadline = [double] $env:FAKE_BUILD_DEADLINE }
Invoke-StreamCase 'hevc' @('--work', $Run) $Run
'DONE'
"""
# Releases both locks while the test holds GPU-LOCK open, as a session reading it would.
RELEASE_DRIVER = """param([string]$Locks)
$ErrorActionPreference = 'Stop'
. $env:CHECK_STREAMS
Initialize-CheckLocks $Locks
$CheckLockPause = 0
Set-Content -LiteralPath (Join-Path $Locks 'ready') 'go'
Exit-CheckLocks @{ gpu = 'G'; build = 'B' }
'DONE'
"""
# A lock deleted while a reader has it open: Windows denies the name until the reader closes it.
PENDING_DRIVER = """param([string]$Locks)
$ErrorActionPreference = 'Stop'
. $env:CHECK_STREAMS
Initialize-CheckLocks $Locks
Add-Type -Namespace Win32 -Name File -MemberDefinition @'
[DllImport("kernel32.dll", CharSet = CharSet.Unicode)] public static extern Microsoft.Win32.SafeHandles.SafeFileHandle CreateFileW(
    string name, uint access, uint share, System.IntPtr security, uint disposition, uint flags, System.IntPtr template);
[DllImport("kernel32.dll")] public static extern bool SetFileInformationByHandle(
    Microsoft.Win32.SafeHandles.SafeFileHandle file, int kind, ref int value, int size);
'@
foreach ($case in @('GPU-LOCK', { Lock-Try $path 'release check.ps1' }), @('GPU-LOCK', { "read: $(Read-Lock $path)" }),
    @('PRIORITY', { Enter-CheckPriority }), @('GPU-LOCK', { Remove-LockWritten $path 'G'; 'asked' }, 'theirs')) {
    $name, $use, $next = $case
    $path = Join-Path $Locks $name
    [IO.File]::WriteAllText($path, 'G')
    $reader = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite, Delete')
    # DELETE access, every sharing mode, OPEN_EXISTING, then FileDispositionInfo.
    $deleter = [Win32.File]::CreateFileW($path, 0x10000, 7, [IntPtr]::Zero, 3, 0, [IntPtr]::Zero)
    $delete = 1
    if (-not [Win32.File]::SetFileInformationByHandle($deleter, 4, [ref] $delete, 1)) { throw 'not deleted' }
    $deleter.Dispose()
    try { [IO.File]::Open($path, 'CreateNew', 'Write', 'None').Dispose(); 'free' } catch { $_.Exception.InnerException.GetType().Name }
    $closing = Start-ThreadJob {
        Start-Sleep -Milliseconds 300
        ($using:reader).Dispose()
        if ($using:next) { [IO.File]::WriteAllText($using:path, $using:next) }
    }
    & $use
    Receive-Job $closing -Wait -AutoRemoveJob
    "after: $(Read-Lock $path)"
    [IO.File]::Delete($path)
}
'DONE'
"""
# Prints the ticket it wrote, the file while held, and the file after Exit.
PRIORITY_DRIVER = """param([string]$Locks)
$ErrorActionPreference = 'Stop'
. $env:CHECK_STREAMS
Initialize-CheckLocks $Locks 3>$null
$written = Enter-CheckPriority
"$written"
"$(Read-Lock (Join-Path $Locks 'PRIORITY'))"
Exit-CheckPriority $written
if (Test-Path -LiteralPath (Join-Path $Locks 'PRIORITY')) { 'left' } else { 'gone' }
"""


@unittest.skipUnless(os.name == 'nt' and shutil.which('pwsh'), 'PowerShell 7 on Windows, whose processes the locks ask for')
class CheckStreams(unittest.TestCase):
    """check.ps1's per-stream locks, quiet-CPU budget, retry and hang exit (check_streams.ps1)."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = pathlib.Path(temp.name)
        self.locks, self.tools, self.run = (self.root / name for name in ('locks', 'tools', 'run'))
        for folder in (self.locks, self.tools, self.run):
            folder.mkdir()
        (self.locks / 'build-lock.ps1').write_text('# marker: this machine shares locks\n')
        (self.tools / 'machine_load.py').write_text(FAKE_QUIET)
        (self.tools / 'e2e.py').write_text(FAKE_E2E)
        (self.root / 'driver.ps1').write_text(DRIVER)

    def stream(self, codes, *switches, **env):
        environment = dict(os.environ, FAKE_PYTHON=sys.executable, FAKE_TOOLS=str(self.tools),
                           FAKE_LOCKS=str(self.locks), FAKE_LOG=str(self.root / 'quiet.log'), FAKE_CODES=codes,
                           CHECK_STREAMS=str(ROOT / 'rust/release/check_streams.ps1'), **env)
        for key in ('RUBYLIGHT_TARGET_POOL', 'RUBYLIGHT_GRADLE_LANE', 'RUBYLIGHT_LOCK_DIRECTORY'):
            environment.pop(key, None)
        run = subprocess.run(['pwsh', '-NoProfile', '-File', str(self.root / 'driver.ps1'), '-Locks', str(self.locks),
                              '-Run', str(self.run), *switches], capture_output=True, text=True, env=environment, timeout=120)
        runs = self.run / 'runs.jsonl'
        held = [json.loads(line) for line in runs.read_text().splitlines()] if runs.exists() else []
        timeouts = (self.root / 'quiet.log').read_text().split() if (self.root / 'quiet.log').exists() else []
        return run, held, timeouts

    def assertReleased(self):
        self.assertEqual(sorted(p.name for p in self.locks.iterdir()), ['build-lock.ps1'])

    def test_a_stream_holds_both_locks_after_a_quiet_wait_and_releases_them(self):
        run, held, timeouts = self.stream('0')
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertIn('DONE', run.stdout)
        self.assertEqual(len(held), 1)
        self.assertTrue(held[0]['GPU-LOCK'].startswith('release check.ps1 '), held)
        self.assertTrue(held[0]['BUILD-LOCK'].startswith('check '), held)
        self.assertEqual(timeouts, ['900'])
        self.assertEqual(json.loads((self.run / 'e2e-hevc/result.json').read_text())['quiet_wait']['waited_seconds'], 1)
        self.assertReleased()

    def test_one_quiet_budget_spans_the_retry(self):
        run, held, timeouts = self.stream('1,0', FAKE_WAITED='600')
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertEqual(len(held), 2)
        self.assertEqual(timeouts, ['900', '300'])
        self.assertTrue((self.run / 'e2e-hevc-failed/result.json').exists())
        self.assertReleased()

    @unittest.skipUnless(os.name == 'nt', "Windows' permissions")
    def test_an_earlier_failure_that_stays_locked_is_moved_aside(self):
        locked = self.run / 'e2e-hevc-failed/config/credentials'
        locked.mkdir(parents=True)
        # Only SYSTEM may read it, as after a host that ran as administrator.
        subprocess.run(['icacls', str(locked), '/inheritance:r', '/grant', '*S-1-5-18:(OI)(CI)F'], check=True, capture_output=True)
        run, held, _ = self.stream('1,0')
        aside = list(self.run.glob('old-*-e2e-hevc-failed'))
        for folder in [*aside, locked.parents[1]]:
            if (folder / 'config/credentials').exists():
                subprocess.run(['icacls', str(folder / 'config/credentials'), '/reset'], check=True, capture_output=True)
        self.assertEqual((run.returncode, len(held)), (0, 2), run.stdout + run.stderr)
        # An administrator, as on GitHub's runners, may delete the folder: then none is left to move.
        self.assertIn(len(aside), (0, 1) if ctypes.windll.shell32.IsUserAnAdmin() else (1,), run.stdout + run.stderr)
        self.assertTrue((self.run / 'e2e-hevc-failed/result.json').exists())

    def test_a_transient_denial_moving_old_logs_does_not_cost_another_stream(self):
        failed = self.run / 'e2e-hevc-failed'
        failed.mkdir()
        (failed / 'old.log').write_text('prior run')
        # Make the old folder undeletable and deny just its first rename.
        hook = r"""
function Remove-Item($LiteralPath, [switch]$Recurse, [switch]$Force, $ErrorAction) {
    if ($LiteralPath -like '*-failed') { throw [UnauthorizedAccessException]::new() }
    Microsoft.PowerShell.Management\Remove-Item @PSBoundParameters
}
function Rename-Item($LiteralPath, $NewName, $ErrorAction) {
    if (!$script:denied) { $script:denied = $true; throw [UnauthorizedAccessException]::new() }
    Microsoft.PowerShell.Management\Rename-Item @PSBoundParameters
}
"""
        driver = DRIVER.replace('Invoke-StreamCase ', hook + 'Invoke-StreamCase ')
        (self.root / 'driver.ps1').write_text(driver)
        run, held, _ = self.stream('1,0')
        self.assertEqual((run.returncode, len(held)), (0, 2), run.stdout + run.stderr)
        self.assertEqual([p.read_text() for p in self.run.glob('old-*-e2e-hevc-failed/old.log')], ['prior run'])
        self.assertTrue((failed / 'result.json').exists())
        self.assertReleased()

    def test_a_second_failure_stops_the_check(self):
        run, held, _ = self.stream('1,1')
        self.assertEqual((run.returncode, len(held)), (1, 2), run.stdout + run.stderr)
        self.assertReleased()

    def test_an_encoder_hang_exits_3_without_a_retry(self):
        # tools/hw/run.py stops its batch only on exit code 3.
        for codes, streams in (('3', 1), ('1,3', 2)):
            with self.subTest(codes=codes):
                for leftover in self.run.iterdir():
                    shutil.rmtree(leftover) if leftover.is_dir() else leftover.unlink()
                run, held, _ = self.stream(codes)
                self.assertEqual((run.returncode, len(held)), (3, streams), run.stdout + run.stderr)
                self.assertIn('AMD video engine hang: slow encoder call', run.stdout)
                self.assertReleased()

    def test_unreadable_hang_report_with_lock_loss_still_exits_three_without_retry(self):
        run, held, _ = self.stream('3,0', FAKE_REPORT_FAILURE='1', FAKE_STEAL='1')
        self.assertEqual((run.returncode, len(held)), (3, 1), run.stdout + run.stderr)
        self.assertIn('result.json unavailable', run.stdout)

    def test_a_lock_held_by_a_parent_or_the_caller_is_used_not_waited_for(self):
        batch = f'tools/hw/run.py --batch desktop pid {os.getpid()} since 2026-10-29 02:00'
        (self.locks / 'GPU-LOCK').write_text(batch)
        run, held, _ = self.stream('0')
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertEqual(held[0]['GPU-LOCK'], batch)
        self.assertEqual((self.locks / 'GPU-LOCK').read_text(), batch)
        (self.locks / 'GPU-LOCK').write_text('rc4 pass pc d8 4242 2026-10-29T02:00:00+01:00')
        run, held, _ = self.stream('0', '-GpuLockHeld')
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertTrue(held[1]['GPU-LOCK'].startswith('rc4 pass pc'))
        self.assertTrue(held[1]['BUILD-LOCK'].startswith('check '))

    def test_a_busy_build_lock_gives_the_gpu_back_and_tries_again(self):
        import threading, time
        (self.locks / 'BUILD-LOCK').write_text('pacing2 narrow 2026-10-29T02:00:00 pid=4242')
        gpu = self.locks / 'GPU-LOCK'
        give_backs = []
        def builder():
            # Release BUILD-LOCK only after the check has given GPU-LOCK back three
            # times (held->free transitions), not after a fixed wall-clock window.
            # The old form sampled every 0.1 s for 2 s and required a majority free:
            # under heavy CPU load PowerShell's per-try work (process and file
            # queries between GPU-LOCK create and delete) stretches while the
            # backoff sleep does not, so the held duty cycle flips with load --
            # gate round 14 saw 15 of 20 samples held (5 free, threshold 10).
            # Transitions cannot be invented by load, a missed poll only waits for
            # a later retry, and every counted give-back happens while this thread
            # still holds BUILD-LOCK, so it cannot be the check's final release.
            # The 0.5 s test backoff (production: 20 s, check_streams.ps1) keeps
            # each free window far above the 10 ms poll interval.
            seen_held = False
            deadline = time.monotonic() + 60
            while len(give_backs) < 3 and time.monotonic() < deadline:
                if gpu.exists():
                    seen_held = True
                elif seen_held:
                    give_backs.append(True)
                    seen_held = False
                time.sleep(.01)
            (self.locks / 'BUILD-LOCK').unlink(missing_ok=True)
        thread = threading.Thread(target=builder)
        thread.start()
        run, held, _ = self.stream('0', FAKE_LOCK_BACKOFF='0.5')
        thread.join()
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertIn('waiting for the build lock', run.stdout)
        self.assertTrue(held[0]['GPU-LOCK'] and held[0]['BUILD-LOCK'].startswith('check '), held)
        self.assertGreaterEqual(len(give_backs), 3, f'GPU give-backs while BUILD-LOCK was busy: {len(give_backs)}')
        self.assertReleased()

    def test_a_lock_taken_over_by_another_session_is_left_alone_and_reported(self):
        run, _, _ = self.stream('0', FAKE_STEAL='1')
        self.assertNotEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertEqual((self.locks / 'BUILD-LOCK').read_text(), 'thief 2026-10-29 pid=1')
        self.assertFalse((self.locks / 'GPU-LOCK').exists())
        self.assertIn('LOCK LOST: BUILD-LOCK', run.stdout)
        result = json.loads((self.run / 'e2e-hevc/result.json').read_text())
        self.assertEqual(len(result['lock_warnings']), 1, result)
        self.assertIn('taken over: thief 2026-10-29 pid=1', result['lock_warnings'][0])
        self.assertEqual(result['warnings'], result['lock_warnings'])
        self.assertFalse(result['passed'])
        self.assertEqual(result['failures'], result['lock_warnings'])

    def test_a_gpu_lock_held_too_long_fails_the_check_loudly(self):
        holder = 'rc4 pass tv t6 4242 2026-10-29T02:00:00+01:00'
        (self.locks / 'GPU-LOCK').write_text(holder)
        run, held, _ = self.stream('0', FAKE_GPU_DEADLINE='1')
        self.assertNotEqual(run.returncode, 0)
        self.assertNotIn('DONE', run.stdout)
        self.assertIn('GPU-LOCK still held after', run.stdout + run.stderr)
        self.assertIn('still waiting for the GPU lock', run.stdout + run.stderr)
        self.assertEqual(held, [])
        self.assertEqual((self.locks / 'GPU-LOCK').read_text(), holder)
        self.assertFalse((self.locks / 'BUILD-LOCK').exists())

    def test_waiting_for_the_build_lock_does_not_count_against_the_gpu_deadline(self):
        import threading, time
        (self.locks / 'BUILD-LOCK').write_text('pacing2 narrow 2026-10-29T02:00:00 pid=4242')
        gpu = self.locks / 'GPU-LOCK'
        def others():
            deadline = time.monotonic() + 60
            while not gpu.exists() and time.monotonic() < deadline:
                time.sleep(.01)
            # Past the 4 s GPU deadline in give-backs, a takelocks.sh waiter holds the GPU for 0.5 s.
            time.sleep(4.5)
            while time.monotonic() < deadline:
                try:
                    with open(gpu, 'x') as f:
                        f.write('rc4 pass tv t6 4242 2026-10-29T02:00:00+01:00')
                    break
                except (FileExistsError, PermissionError):
                    time.sleep(.01)
            else:
                raise TimeoutError('the simulated GPU holder never acquired its lock')
            time.sleep(.5)
            # PowerShell can still be reading the fixture's owner text on Windows.
            # Retry a sharing violation without changing the check's GPU deadline.
            for path in (gpu, self.locks / 'BUILD-LOCK'):
                while True:
                    try:
                        path.unlink()
                        break
                    except PermissionError as error:
                        if getattr(error, 'winerror', None) != 32 or time.monotonic() >= deadline:
                            raise
                        time.sleep(.01)
        thread = threading.Thread(target=others)
        thread.start()
        run, held, _ = self.stream('0', FAKE_GPU_DEADLINE='4')
        thread.join()
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertIn('waiting for the GPU lock: rc4 pass tv', run.stdout)
        self.assertTrue(held[0]['GPU-LOCK'].startswith('release check.ps1 '), held)
        self.assertReleased()

    @unittest.skipUnless(os.name == 'nt', 'Windows file sharing')
    def test_a_lock_open_in_a_reader_is_still_released(self):
        import threading, time
        (self.root / 'release.ps1').write_text(RELEASE_DRIVER)
        env = dict(os.environ, CHECK_STREAMS=str(ROOT / 'rust/release/check_streams.ps1'))
        for hold, gpu_left in ((.3, False), (5, True)):
            with self.subTest(hold=hold):
                (self.locks / 'ready').unlink(missing_ok=True)
                (self.locks / 'GPU-LOCK').write_text('G')
                (self.locks / 'BUILD-LOCK').write_text('B')
                # Python opens files without delete sharing, as a reader's read_text does.
                reader = open(self.locks / 'GPU-LOCK', 'rb')
                def close():
                    deadline = time.monotonic() + 60
                    while not (self.locks / 'ready').exists() and time.monotonic() < deadline:
                        time.sleep(.01)
                    time.sleep(hold)
                    reader.close()
                thread = threading.Thread(target=close)
                thread.start()
                run = subprocess.run(['pwsh', '-NoProfile', '-File', str(self.root / 'release.ps1'), '-Locks', str(self.locks)],
                                     capture_output=True, text=True, env=env, timeout=120)
                thread.join()
                self.assertIn('DONE', run.stdout, run.stdout + run.stderr)
                self.assertEqual((self.locks / 'GPU-LOCK').exists(), gpu_left, run.stdout)
                # The build lock goes either way.
                self.assertFalse((self.locks / 'BUILD-LOCK').exists(), run.stdout)
                if gpu_left:
                    self.assertIn('LOCK LEFT BEHIND: GPU-LOCK', run.stdout)
                    (self.locks / 'GPU-LOCK').unlink()

    @unittest.skipUnless(os.name == 'nt', 'Windows file sharing')
    def test_a_lock_being_deleted_is_waited_for(self):
        (self.root / 'pending.ps1').write_text(PENDING_DRIVER)
        env = dict(os.environ, CHECK_STREAMS=str(ROOT / 'rust/release/check_streams.ps1'))
        run = subprocess.run(['pwsh', '-NoProfile', '-File', str(self.root / 'pending.ps1'), '-Locks', str(self.locks)],
                             capture_output=True, text=True, env=env, timeout=120)
        lines = run.stdout.splitlines()
        self.assertEqual(lines[-1:], ['DONE'], run.stdout + run.stderr)
        denied, answers, after = ([line.strip() for line in lines[i:-1:3]] for i in range(3))
        self.assertEqual(denied, ['UnauthorizedAccessException'] * 4, run.stdout)
        lock, read, ticket, _ = answers
        self.assertTrue(lock.startswith('release check.ps1 ') and ticket.startswith('release check.ps1 '), run.stdout)
        self.assertEqual(read, 'read:', run.stdout)
        # The last one is the next session's, which a delete asked for before must not take.
        self.assertEqual(after, [f'after: {lock}', 'after:', f'after: {ticket}', 'after: theirs'], run.stdout)

    def test_shared_locks_work_without_the_old_machine_helper(self):
        (self.locks / 'build-lock.ps1').unlink()
        run, held, timeouts = self.stream('0')
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertTrue(held[0]['GPU-LOCK'] and held[0]['BUILD-LOCK'])
        self.assertEqual(timeouts, ['900'])

    def test_an_old_build_lock_times_out_without_being_removed(self):
        lock = self.locks / 'BUILD-LOCK'
        lock.write_text('old build pid=4242')
        os.utime(lock, (1, 1))
        run, held, _ = self.stream('0', FAKE_BUILD_DEADLINE='0.3')
        self.assertNotEqual(run.returncode, 0)
        self.assertIn('BUILD-LOCK still held', run.stdout + run.stderr)
        self.assertEqual(held, [])
        self.assertEqual(lock.read_text(), 'old build pid=4242')
        self.assertFalse((self.locks / 'GPU-LOCK').exists())

    def test_release_staging_is_exclusive_and_cleans_up_on_failure(self):
        driver = self.root / 'release-lock.ps1'
        driver.write_text('''param([string]$Locks)
$ErrorActionPreference = 'Stop'
. $env:CHECK_STREAMS
Initialize-CheckLocks $Locks
$CheckBuildDeadline = 0.3
$written = Enter-CheckRunLock
try { throw 'synthetic check failure' } finally { Lock-Release $CheckRunLock $written }
''')
        env = dict(os.environ, CHECK_STREAMS=str(ROOT / 'rust/release/check_streams.ps1'))
        def run():
            return subprocess.run(['pwsh', '-NoProfile', '-File', str(driver), '-Locks', str(self.locks)],
                                  env=env, capture_output=True, text=True, timeout=15)
        first = run()
        self.assertIn('synthetic check failure', first.stderr)
        self.assertFalse((self.locks / 'RELEASE-LOCK').exists())
        (self.locks / 'RELEASE-LOCK').write_text('another release check')
        second = run()
        self.assertIn('RELEASE-LOCK still held', second.stderr)
        self.assertNotIn('synthetic check failure', second.stderr)
        self.assertEqual((self.locks / 'RELEASE-LOCK').read_text(), 'another release check')

    def test_a_failed_quiet_wait_stops_the_stream(self):
        run, held, _ = self.stream('0', FAKE_QUIET_FAIL='1')
        self.assertNotEqual(run.returncode, 0)
        self.assertEqual(held, [])
        self.assertReleased()

    def test_check_ps1_runs_every_stream_through_it(self):
        check = (ROOT / 'rust/release/check.ps1').read_text()
        self.assertIn('Invoke-StreamCase $case $stream $run', check)
        self.assertNotIn('$tools\\e2e.py', check)
        builds = check[check.index('$held = Enter-CheckBuildLock'):check.index('Exit-CheckLocks $held')]
        self.assertIn('cargo build', builds)
        # Other sessions' builds wait from the first fixture build to the last stream.
        streams = check[check.index('$priority = Enter-CheckPriority'):check.index('Exit-CheckPriority $priority')]
        self.assertIn('$held = Enter-CheckBuildLock', streams)
        self.assertIn('Invoke-StreamCase $case $stream $run', streams)
        self.assertIn('--exclude-pre-releases', check)
        streams_ps1 = (ROOT / 'rust/release/check_streams.ps1').read_text(encoding='utf-8')
        enter_stream = streams_ps1[streams_ps1.index('function Enter-StreamLocks'):streams_ps1.index('function Exit-CheckLocks')]
        self.assertIn('Wait-CheckStages', enter_stream)

    def test_validation_wants_the_beta_to_report_its_own_version(self):
        work = self.root / 'beta-val'
        pkg = work / 'pkg'
        pkg.mkdir(parents=True)
        (pkg / 'butterpollo.exe').write_bytes(b'host')
        host_sha = hashlib.sha256(b'host').hexdigest()
        (work / 'e2e-1').mkdir()
        (work / 'e2e-2').mkdir()
        cases = [('h264', False, False, '1920x1080x60', 'h264'), ('hevc', False, False, '1920x1080x60', 'hevc'),
                 ('av1', False, False, '1920x1080x60', 'av1'), ('hevc', True, False, '1920x1080x60', 'hevc-vrr'),
                 ('hevc', False, True, '1920x1080x60', 'hevc-recovery'),
                 ('hevc', False, False, '2560x1440x120', 'hevc-120'),
                 ('hevc', False, False, '2560x1440x144', 'hevc-144'),
                 ('hevc', False, False, '2560x1440x120', 'hevc-warp'),
                 ('hevc', False, False, '1920x1080x60', 'hevc-behind'),
                 ('pyrowave', False, False, '1920x1080x60', 'pyrowave'),
                 ('pyrowave-hdr-444', False, False, '1920x1080x60', 'pyrowave-hdr-444')]
        for codec, vrr, rec, mode, case in cases:
            d = work / f'e2e-{case}'
            d.mkdir(exist_ok=True)
            (d / 'result.json').write_text(json.dumps({
                'passed': True, 'codec': codec, 'vrr': vrr, 'recovery_requests': rec,
                'mode': mode, 'case': case, 'audio_continuous': 1, 'motion_coverage': 1.0,
                'virtual_display': codec == 'pyrowave-hdr-444',
            }), encoding='utf-8')
        (work / 'protocol').mkdir()
        (work / 'protocol' / 'result.json').write_text(json.dumps({'passed': True, 'checks': {
            'pairing after an abandoned attempt': True, 're-pairing keeps one renamed entry': True,
            'odd size launch accepted': True, '/launch on the Resume tile replies gamesession': True,
        }}), encoding='utf-8')
        (work / 'elevated').mkdir()
        (work / 'elevated' / 'installed.json').write_text(json.dumps({
            'setup': 'rubylight-setup-6.4.1-beta.5.exe --quiet over the running host',
            'setup_exit': 0, 'reported_version': '6.4.1-beta.5', 'host_sha256': host_sha,
        }), encoding='utf-8')
        out = work / 'out.json'
        ok = subprocess.run([sys.executable, str(ROOT / 'rust/release/validation.py'),
                             '--version', '6.4.1-beta.5', '--package', str(pkg), '--work', str(work),
                             '--out', str(out), '--installed'], capture_output=True, text=True)
        self.assertEqual(ok.returncode, 0, ok.stderr)
        scope = json.loads(out.read_text(encoding='utf-8'))['end_to_end']['scope']
        self.assertIn('virtual display for pyrowave-hdr-444', scope)
        self.assertIn('physical desktop', scope)
        (work / 'elevated' / 'installed.json').write_text(json.dumps({
            'setup': 'rubylight-setup-6.4.1-beta.5.exe --quiet over the running host',
            'setup_exit': 0, 'reported_version': '6.4.1', 'host_sha256': host_sha,
        }), encoding='utf-8')
        bad = subprocess.run([sys.executable, str(ROOT / 'rust/release/validation.py'),
                              '--version', '6.4.1-beta.5', '--package', str(pkg), '--work', str(work),
                              '--out', str(out), '--installed'], capture_output=True, text=True)
        self.assertNotEqual(bad.returncode, 0)

    def test_e2e_unjoinable_timing_record_adds_failure_reason(self):
        source = (ROOT / 'rust/release/e2e.py').read_text(encoding='utf-8')
        self.assertIn("result['failures'].append(f'timing: {error}')", source)

    def test_the_priority_ticket_names_this_run_and_replaces_only_a_dead_one(self):
        (self.root / 'priority.ps1').write_text(PRIORITY_DRIVER)
        ticket = self.locks / 'PRIORITY'
        def run(**env):
            return subprocess.run(['pwsh', '-NoProfile', '-File', str(self.root / 'priority.ps1'), '-Locks', str(self.locks)],
                                  capture_output=True, text=True, timeout=60,
                                  env=dict(os.environ, CHECK_STREAMS=str(ROOT / 'rust/release/check_streams.ps1'), **env))
        first = run()
        written, during, after = first.stdout.splitlines()[-3:]
        self.assertRegex(written, r'^release check\.ps1 \S+ pid=\d+ start=\S+$', first.stdout + first.stderr)
        self.assertEqual(during, written)
        self.assertEqual(after, 'gone')
        gone = subprocess.Popen([sys.executable, '-c', ''])
        gone.wait()
        # This test's process is alive but started at another time: its id was reused.
        for left, kept in ((f'release check.ps1 x pid={os.getpid()} start=2001-01-01T00:00:00.0000000Z', False),
                           (f'release check.ps1 x pid={os.getpid()}', True), (f'release check.ps1 x pid={gone.pid}', False)):
            with self.subTest(left=left):
                ticket.write_text(left)
                second = run()
                written = second.stdout.splitlines()[-3]
                self.assertEqual(written == '', kept, second.stdout + second.stderr)
                self.assertEqual(ticket.exists(), kept)
                ticket.unlink(missing_ok=True)
        (self.locks / 'build-lock.ps1').unlink()
        without_helper = run().stdout.splitlines()[-3:]
        self.assertTrue(without_helper[0].startswith('release check.ps1 '))
        self.assertEqual(without_helper[0], without_helper[1])
        self.assertEqual(without_helper[2], 'gone')

    @unittest.skipUnless(os.name == 'nt', 'a .cmd stand-in for Python')
    def test_soak_stops_when_the_quiet_wait_fails(self):
        log = self.root / 'python.log'
        fake = self.root / 'python.cmd'
        fake.write_text(f'@echo %* >> "{log}"\r\n@exit /b 2\r\n')
        run = subprocess.run(['pwsh', '-NoProfile', '-File', str(ROOT / 'rust/release/soak.ps1'), '-Package', 'p',
                              '-Client', 'c', '-GpuLoad', 'g'], capture_output=True, text=True, timeout=60,
                             env=dict(os.environ, BUTTERPOLLO_TEST_PYTHON=str(fake)))
        self.assertEqual(run.returncode, 2, run.stdout + run.stderr)
        calls = log.read_text().splitlines()
        self.assertEqual(len(calls), 1)
        self.assertIn('machine_load.py', calls[0])


class ValidationEvidence(unittest.TestCase):
    def test_a_record_that_cannot_be_written_says_why(self):
        with tempfile.TemporaryDirectory() as td:
            work = pathlib.Path(td)
            for case, passed in (('h264', True), ('pyrowave-hdr-444', False)):
                (work / f'e2e-{case}').mkdir()
                (work / f'e2e-{case}' / 'result.json').write_text(json.dumps({'case': case, 'passed': passed}))

            def refusal(*extra):
                run = subprocess.run([sys.executable, str(ROOT / 'rust/release/validation.py'), '--version', '8.1.0',
                                      '--package', td, '--work', td, '--out', str(work / 'out.json'), *extra],
                                     capture_output=True, text=True)
                self.assertNotEqual(run.returncode, 0)
                self.assertFalse((work / 'out.json').exists())
                return run.stderr

            # Every stream left out on purpose, as for a run of the protocol checks alone.
            none = refusal('--skipped', 'h264', '--skipped', 'pyrowave-hdr-444')
            self.assertIn('no end-to-end stream left a result', none)
            self.assertNotIn('failed', none)
            self.assertIn('stream failed: pyrowave-hdr-444', refusal())

    def test_only_selected_cases_and_current_retries_count_and_144_needs_evidence(self):
        from e2e_result import LAUNCH_CHECKS, PAIRING_CHECKS
        with tempfile.TemporaryDirectory() as td:
            work = pathlib.Path(td)
            output = work / 'VALIDATION.json'
            (work / 'butterpollo.exe').write_bytes(b'host')

            def save(folder, **result):
                path = work / folder
                path.mkdir(exist_ok=True)
                (path / 'result.json').write_text(json.dumps(result))

            save('protocol', passed=True, checks=dict.fromkeys(PAIRING_CHECKS | LAUNCH_CHECKS, True))
            save('e2e-hevc', passed=True, case='hevc', codec='hevc', mode='1920x1080x60',
                 audio_continuous=1, motion_coverage=1)
            save('e2e-hevc-failed', passed=False, case='hevc', failures=['prior attempt'])
            save('e2e-av1', passed=False, case='av1')
            save('e2e-unrelated', passed=False)
            cmd = [sys.executable, str(ROOT / 'rust/release/validation.py'), '--package', td, '--work', td,
                   '--version', '7.9.5', '--out', str(output), '--stream', 'hevc']
            for name in ('h264', 'av1', 'hevc-vrr', 'hevc-recovery', 'hevc-120', 'hevc-warp',
                         'hevc-behind', 'pyrowave', 'pyrowave-hdr-444'):
                cmd += ['--skipped', name]

            def validate(*args, missing=False):
                run = subprocess.run(cmd + list(args), capture_output=True, text=True)
                if missing:
                    self.assertNotEqual(run.returncode, 0)
                    self.assertIn('144 FPS', run.stderr)
                else:
                    self.assertEqual(run.returncode, 0, run.stderr)
                    return json.loads(output.read_text())['end_to_end']

            validate('--stream', 'hevc-144', missing=True)
            save('e2e-hevc-144', case='hevc-144', codec='hevc', mode='2560x1440x144',
                 passed=True, skipped='60 Hz display')
            validate(missing=True)  # stale evidence from a case outside the invocation
            evidence = validate('--skipped', 'hevc-144')
            self.assertEqual([s['case'] for s in evidence['streams']], ['hevc'])
            self.assertNotIn('first_attempt_failed', evidence['streams'][0])
            self.assertEqual(evidence['skipped_for_display'], [])
            self.assertIn('hevc-144', evidence['skipped_streams'])
            evidence = validate('--stream', 'hevc-144', '--retried', 'hevc')
            self.assertEqual(evidence['skipped_for_display'][0]['case'], 'hevc-144')
            self.assertEqual(evidence['streams'][0]['first_attempt_failed']['failures'], ['prior attempt'])

    def test_validation_fast_profile_records_profile_and_combines_skips(self):
        from e2e_result import LAUNCH_CHECKS, PAIRING_CHECKS
        with tempfile.TemporaryDirectory() as td:
            work = pathlib.Path(td)
            output = work / 'VALIDATION.json'
            (work / 'butterpollo.exe').write_bytes(b'host')

            def save(folder, **result):
                path = work / folder
                path.mkdir(exist_ok=True)
                (path / 'result.json').write_text(json.dumps(result), encoding='utf-8')

            save('protocol', passed=True, checks=dict.fromkeys(PAIRING_CHECKS | LAUNCH_CHECKS, True))
            core = (
                ('h264', 'h264', False),
                ('hevc', 'hevc', False),
                ('av1', 'av1', False),
                ('hevc-recovery', 'hevc', True),
                ('pyrowave', 'pyrowave', False),
            )
            for case, codec, rec in core:
                save(f'e2e-{case}', passed=True, case=case, codec=codec, vrr=False,
                     recovery_requests=rec, mode='1920x1080x60', audio_continuous=1, motion_coverage=1.0)
            # Stale failing extended case from an earlier run must be ignored under --profile fast.
            save('e2e-hevc-vrr', passed=False, case='hevc-vrr', codec='hevc', vrr=True)

            base = [sys.executable, str(ROOT / 'rust/release/validation.py'), '--package', td,
                    '--work', td, '--version', '7.9.5', '--out', str(output)]
            ok = subprocess.run(base + ['--profile', 'fast'], capture_output=True, text=True)
            self.assertEqual(ok.returncode, 0, ok.stderr)
            doc = json.loads(output.read_text(encoding='utf-8'))
            self.assertEqual(doc['profile'], 'fast')
            self.assertEqual([s['case'] for s in doc['end_to_end']['streams']], [c[0] for c in core])
            expected_omitted = ['hevc-120', 'hevc-144', 'hevc-behind', 'hevc-vrr', 'hevc-warp', 'pyrowave-hdr-444']
            self.assertEqual(doc['end_to_end']['skipped_streams'], expected_omitted)

            # User --skipped combines cleanly with --profile fast.
            combo = subprocess.run(base + ['--profile', 'fast', '--skipped', 'PyroWave'], capture_output=True, text=True)
            self.assertEqual(combo.returncode, 0, combo.stderr)
            doc_combo = json.loads(output.read_text(encoding='utf-8'))
            self.assertEqual(doc_combo['profile'], 'fast')
            self.assertEqual(doc_combo['end_to_end']['skipped_streams'], sorted(expected_omitted + ['pyrowave']))
            self.assertEqual(len(doc_combo['end_to_end']['streams']), 4)

            # Missing core stream still fails under --profile fast.
            (work / 'e2e-hevc-recovery' / 'result.json').unlink()
            bad = subprocess.run(base + ['--profile', 'fast'], capture_output=True, text=True)
            self.assertNotEqual(bad.returncode, 0)

            # Default profile remains 'full' and still requires extended cases.
            full_bad = subprocess.run(base, capture_output=True, text=True)
            self.assertNotEqual(full_bad.returncode, 0)

    def test_check_ps1_fast_switch_selects_core_five_and_combines_skip_streams(self):
        script = (ROOT / 'rust/release/check.ps1').read_text(encoding='utf-8')
        params = re.search(r'(?ms)^param\((.*?)^\)', script)[1]
        self.assertIn('[switch] $Fast', params)
        self.assertIn("--profile', $(if ($Fast) { 'fast' } else { 'full' })", script)
        self.assertIn('foreach ($skip in $effectiveSkipStreams)', script)
        self.assertIn("$reportName = if ($unpublished) { 'VALIDATION-LOCAL.json' } "
                      "elseif ($Fast) { 'VALIDATION-FAST.json' } else { 'VALIDATION.json' }", script)
        # -Fast must write VALIDATION-FAST.json and return before gh release upload so it can
        # never clobber canonical VALIDATION.json on a published release.
        fast_return = script.index('if ($Fast) {\n    Step "done (fast profile')
        upload_idx = script.index('gh release upload $tag -R $repo --clobber $reportPath')
        self.assertLess(fast_return, upload_idx)
        block = script[script.index('$fullMatrix = @('):script.index('$reportName = if (')]
        self.assertIn("'h264', 'hevc', 'av1', 'hevc-recovery', 'pyrowave'", block)
        if not shutil.which('pwsh'):
            return
        driver = (
            "function Run([bool] $Fast, [string[]] $SkipStreams, [bool] $VirtualHdr = $false) {\n"
            "  $script:warnings = @()\n"
            "  function Write-Warning([string] $m) { $script:warnings += $m }\n"
            + block +
            "  @{ skipped = @($effectiveSkipStreams | Sort-Object); warnings = @($script:warnings) }\n"
            "}\n"
            "$full = Run $false @()\n"
            "$fast = Run $true @() $true\n"
            "$combo = Run $true @('PyroWave', 'hevc-vrr')\n"
            "@{ full = $full; fast = $fast; combo = $combo } | ConvertTo-Json -Depth 4\n"
        )
        res = subprocess.run(['pwsh', '-NoProfile', '-NonInteractive', '-Command',
                              "$ErrorActionPreference = 'Stop'\n" + driver],
                             capture_output=True, text=True, timeout=30, check=True)
        parsed = json.loads(res.stdout)
        self.assertEqual(parsed['full']['skipped'], [])
        self.assertEqual(parsed['fast']['skipped'],
                         ['hevc-120', 'hevc-144', 'hevc-behind', 'hevc-vrr', 'hevc-warp', 'pyrowave-hdr-444'])
        self.assertTrue(any('-VirtualHdr has no effect with -Fast' in w for w in parsed['fast']['warnings']))
        self.assertEqual(parsed['combo']['skipped'],
                         ['hevc-120', 'hevc-144', 'hevc-behind', 'hevc-vrr', 'hevc-warp', 'pyrowave', 'pyrowave-hdr-444'])


@unittest.skipUnless(shutil.which('pwsh'), 'PowerShell 7')
class ReleasePowerShell(unittest.TestCase):
    def execute(self, script):
        run = subprocess.run(['pwsh', '-NoProfile', '-NonInteractive', '-Command',
                              "$ErrorActionPreference = 'Stop'\n" + script], capture_output=True, text=True, timeout=30)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)

    def test_both_release_artifacts_require_one_valid_hash_each(self):
        script = (ROOT / 'rust/release/check.ps1').read_text(encoding='utf-8')
        check = script[script.index('function Assert-ReleaseHashes'):script.index('\nAssert-ReleaseHashes')]
        self.assertLess(script.index('\nAssert-ReleaseHashes'), script.index('Expand-Archive'))
        self.execute(check + r"""
function Get-Content { $script:lines }
function Get-FileHash { @{ Hash = 'a' * 64 } }
$exe = ('a' * 64) + '  setup.exe'
$zip = ('a' * 64) + ' *release.zip'
function Verify([bool] $pass, [string[]] $manifest) {
    $script:lines = $manifest
    $accepted = $true
    try { Assert-ReleaseHashes 'SHA256SUMS' @('setup.exe', 'release.zip') }
    catch { $accepted = $false }
    if ($accepted -ne $pass) { throw "unexpected hash verdict for [$manifest]" }
}
Verify $true @($exe, $zip)
Verify $false @()
Verify $false @($exe)
Verify $false @($zip)
Verify $false @($exe, $exe, $zip)
Verify $false @($exe, $zip, $zip)
Verify $false @($exe, 'bad  release.zip')
Verify $false @($exe, (('b' * 64) + '  release.zip'))
""")

    def test_smoke_rejects_early_exit_kill_and_nonzero_exit_even_with_good_stats(self):
        script = (ROOT / 'rust/release/smoke.ps1').read_text(encoding='utf-8')
        body = script[script.index('    $process = Start-Process $Moonlight'):script.index('    Write-Host ("[$codec] "')]
        self.execute(r"""
$Seconds = 60
$MinFps = 115
$MaxHostMs = 5
$started = Get-Date
function Start-Process { $script:fake }
function Get-ChildItem { [pscustomobject]@{ LastWriteTime = Get-Date; FullName = 'log' } }
function Get-Content { 'stats' }
function Read-Stats { @{ incoming_fps = 120; host_avg_ms = 1 } }
foreach ($scenario in 'early', 'kill', 'bad', 'clean') {
    $script:fake = [pscustomobject]@{ ExitCode = [int]($scenario -eq 'bad'); killed = $false }
    $fake | Add-Member ScriptMethod WaitForExit {
        if ($args.Count -eq 0) { return }
        if ($args[0] -eq 60000) { return $scenario -eq 'early' }
        return $scenario -ne 'kill'
    }
    $fake | Add-Member ScriptMethod Kill { $this.killed = $true }
    $fake | Add-Member ScriptMethod CloseMainWindow { return $true }
""" + body + r"""
    if ($run.passed -ne ($scenario -eq 'clean')) { throw "wrong verdict for $scenario" }
    if ([bool]$run.stats -ne $run.passed) { throw "wrong stats for $scenario" }
    if ($run.seconds -ge $Seconds) { throw 'reported the requested duration' }
    if ($fake.killed -ne ($scenario -eq 'kill')) { throw "wrong kill for $scenario" }
}
""")


class SmokeDefaults(unittest.TestCase):
    """The real-client smoke test's defaults: a 30 s session average missed 115 fps on every release check."""

    def test_runs_are_long_enough_for_the_startup_and_reach_the_host(self):
        script = (ROOT / 'rust/release/smoke.ps1').read_text(encoding='utf-8')
        params = re.search(r'(?ms)^param\((.*?)^\)', script)[1]
        default = lambda name: re.search(r'\$%s = (\S+?),?$' % name, params, re.M)[1]
        self.assertGreaterEqual(int(default('Seconds')), 60)
        self.assertEqual(default('Server'), "'192.168.6.69'")
        readme = (ROOT / 'rust/release/README.md').read_text(encoding='utf-8')
        self.assertIn('for %s seconds per codec' % default('Seconds'), readme)

    def test_a_run_over_ssh_moves_to_the_desktop_session(self):
        # 3.11.0: started over ssh, Moonlight ran in session 0 and could not open a decoder.
        script = (ROOT / 'rust/release/smoke.ps1').read_text(encoding='utf-8')
        relaunch = script.index('(Get-Process -Id $PID).SessionId -eq 0')
        self.assertLess(relaunch, script.index('Start-Process $Moonlight'))
        block = script[relaunch:script.index('$tag = $Version')]
        self.assertIn('-LogonType Interactive', block)
        self.assertIn('Unregister-ScheduledTask', block)
        self.assertIn('exit [int](Get-Content $exitFile)', block)

    def test_the_smoke_test_and_the_laptop_host_rig_exclude_each_other(self):
        script = (ROOT / 'rust/release/smoke.ps1').read_text(encoding='utf-8')
        block = script[script.index('(Get-Process -Id $PID).SessionId -eq 0'):script.index('$tag = $Version')]
        rig = (ROOT / 'tools/hw/laptop-host/start.ps1').read_text(encoding='utf-8')
        self.assertIn(r"$laptopLock = 'C:\src\butterpollo-release\LAPTOP-LOCK'", block)
        self.assertIn(r"$lockDir = 'C:\src\butterpollo-release'", rig)
        self.assertIn(r'$lock = "$lockDir\LAPTOP-LOCK"', rig)
        for text in (block, rig):
            self.assertIn('[IO.FileMode]::CreateNew', text)
            self.assertIn(r'C:\tests\LAP-LOCK', text)
        finally_part = block[block.index('} finally {'):]
        self.assertIn('Remove-Item $laptopLock', finally_part)
        self.assertIn('-eq $laptopLockText', finally_part)

    @unittest.skipUnless(shutil.which('pwsh'), 'no pwsh')
    def test_session0_smoke_wrapper_writes_exit_file_on_throw(self):
        script = (ROOT / 'rust/release/smoke.ps1').read_text(encoding='utf-8')
        block = script[script.index('(Get-Process -Id $PID).SessionId -eq 0'):script.index('$tag = $Version')]
        self.assertIn('try {', block)
        self.assertIn('catch {', block)
        with tempfile.TemporaryDirectory() as td:
            d = pathlib.Path(td)
            child, out, exit_file = d / 'throw.ps1', d / 'out.log', d / 'code.exit'
            child.write_text("throw 'smoke boom'\n", encoding='utf-8')
            cmd = (f"$code = 1; try {{ & '{child}' *> '{out}'; $code = [int]$LASTEXITCODE }} "
                   f"catch {{ $_ | Out-String | Add-Content -LiteralPath '{out}' }}; "
                   f"Set-Content -LiteralPath '{exit_file}' $code")
            res = subprocess.run(['pwsh', '-NoProfile', '-Command', cmd], capture_output=True, text=True, timeout=30)
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertEqual(exit_file.read_text(encoding='utf-8').strip(), '1')
            self.assertIn('smoke boom', out.read_text(encoding='utf-8'))

    def test_upload_verifies_remote_real_client_asset_and_supports_no_upload(self):
        script = (ROOT / 'rust/release/smoke.ps1').read_text(encoding='utf-8')
        params = re.search(r'(?ms)^param\((.*?)^\)', script)[1]
        self.assertIn('[switch] $NoUpload', params)
        # Session 0 forwarding must preserve switch parameters like -NoUpload.
        relaunch = script[script.index('(Get-Process -Id $PID).SessionId -eq 0'):script.index('$tag = $Version')]
        self.assertIn('$value -is [switch]', relaunch)
        # Upload section must fail non-zero rather than merely warning.
        tail = script[script.index('$uploadFailed = $false'):]
        self.assertNotIn('Write-Warning "not uploaded', tail)
        self.assertIn('if ($Version -and -not $NoUpload)', tail)
        self.assertIn('& gh release upload $tag -R RamazanKara/Rubylight --clobber $upload', tail)
        self.assertIn('& gh release view $tag -R RamazanKara/Rubylight --json assets', tail)
        self.assertIn("_.name -eq 'REAL-CLIENT.json'", tail)
        self.assertIn('if (-not $result.passed -or $uploadFailed) { exit 1 }', tail)

    @unittest.skipUnless(shutil.which('pwsh'), 'no pwsh')
    def test_upload_verification_block_exits_nonzero_on_missing_or_failed_asset(self):
        script = (ROOT / 'rust/release/smoke.ps1').read_text(encoding='utf-8')
        tail = script[script.index('$uploadFailed = $false'):]
        with tempfile.TemporaryDirectory() as td:
            d = pathlib.Path(td)
            out_json = d / 'smoke.json'
            out_json.write_text('{"passed": true}\n', encoding='utf-8')
            cases = [
                # (no_upload, upload_rc, view_rc, view_json, expected_rc)
                (False, 0, 0, '{"assets":[{"name":"REAL-CLIENT.json"}]}', 0),
                (False, 1, 0, '{"assets":[{"name":"REAL-CLIENT.json"}]}', 1),
                (False, 0, 1, '{}', 1),
                (False, 0, 0, '{"assets":[{"name":"VALIDATION.json"}]}', 1),
                (True, 1, 1, '{}', 0),
            ]
            for no_upload, upload_rc, view_rc, view_json, expected_rc in cases:
                with self.subTest(no_upload=no_upload, upload_rc=upload_rc, view_rc=view_rc, view_json=view_json):
                    driver = d / 'driver.ps1'
                    driver.write_text(
                        f"$Version = '7.8.9'\n"
                        f"$tag = 'v7.8.9'\n"
                        f"$Out = '{out_json}'\n"
                        f"$NoUpload = ${str(no_upload).lower()}\n"
                        f"$result = @{{ passed = $true }}\n"
                        "function gh {\n"
                        "    if ($args[1] -eq 'upload') {\n"
                        f"        $global:LASTEXITCODE = {upload_rc}\n"
                        "        return\n"
                        "    }\n"
                        "    if ($args[1] -eq 'view') {\n"
                        f"        $global:LASTEXITCODE = {view_rc}\n"
                        f"        Write-Output '{view_json}'\n"
                        "        return\n"
                        "    }\n"
                        "    $global:LASTEXITCODE = 1\n"
                        "}\n"
                        + tail,
                        encoding='utf-8',
                    )
                    res = subprocess.run(
                        ['pwsh', '-NoProfile', '-File', str(driver)],
                        capture_output=True, text=True, timeout=30,
                    )
                    self.assertEqual(res.returncode, expected_rc, res.stdout + res.stderr)

class CheckStreamsGpuHang(unittest.TestCase):
    def test_gpu_hang_exit_code_is_never_masked_by_lock_loss_in_finally(self):
        script = (ROOT / 'rust/release/check_streams.ps1').read_text(encoding='utf-8')
        stop = script[script.index('function Stop-AtHang'):script.index('function Invoke-StreamCase')]
        invoke = script[script.index('function Invoke-StreamCase'):]
        self.assertIn('$script:StoppedAtGpuHang = $true', stop)
        self.assertIn('exit $EXIT_GPU_HANG', stop)
        self.assertIn('$script:StoppedAtGpuHang = $false', invoke)
        finally_block = invoke[invoke.index('} finally {'):]
        self.assertIn('$script:CheckLockLost.Count -and -not $script:StoppedAtGpuHang', finally_block)


class CheckUnpublishedPackage(unittest.TestCase):
    def test_a_package_check_never_uploads(self):
        text = (ROOT / 'rust/release/check.ps1').read_text(encoding='utf-8-sig')
        stop = ('if ($unpublished) {\n    Step "done, a build that isn\'t published is never uploaded: $reportPath"\n'
                '    return\n}\n')
        self.assertIn(stop, text)
        writes = [m.start() for m in re.finditer(r'\bgh (release (upload|edit|create|delete)|api)\b', text)]
        self.assertTrue(writes)
        self.assertGreater(min(writes), text.index(stop))
