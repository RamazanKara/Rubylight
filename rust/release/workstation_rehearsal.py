"""What a throw-away Windows of GitHub can show of workstation_run.py, before that runs on somebody's PC.

usage: workstation_rehearsal.py --package DIR --tools DIR --old DIR

The PC's own part of the run is the real one: the record, the test driver and its certificate in and out, child
sessions on and off, and the clean-up through its own scheduled task as SYSTEM after the script is gone. A published
driver plays the installed Rubylight. Everything else has a stand-in: a small program for the isolated host, started
by the run's own task, and a second Windows session through Remote Desktop to the machine itself. `ROUNDS` lists what
is gone through. GitHub's Windows Server has no Work and no GPU encoder, so no real host opens a session here.

It adds an account, turns Remote Desktop on and replaces drivers. So it runs on GitHub's own runners only.
"""
import argparse, contextlib, ctypes, io, json, os, pathlib, secrets, shutil, subprocess, sys, time

import driver_update as du
import workstation_run as wr
from gpu_hang import EXIT_GPU_HANG

# The isolated host in the clean-up's eyes: its name, its place, started by its task. It starts a program of its own
# as the host does with Work's worker (rust/windows/io/src/process/spawn/workstation.rs), which must be in no job.
# With an argument it only waits: that is the program, and the test game.
STAND_IN = r'''
using System; using System.Diagnostics; using System.IO; using System.Runtime.InteropServices; using System.Security.Principal; using System.Text; using System.Threading;
static class StandIn {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Startup { public int cb; public string reserved, desktop, title;
        public int x, y, width, height, columns, rows, fill, flags; public short show, more; public IntPtr bytes, stdin, stdout, stderr; }
    [StructLayout(LayoutKind.Sequential)] struct Started { public IntPtr process, thread; public int pid, tid; }
    [DllImport("kernel32", SetLastError = true, CharSet = CharSet.Unicode)] static extern bool CreateProcessW(string program, StringBuilder line,
        IntPtr process, IntPtr thread, bool inherit, uint flags, IntPtr environment, string folder, ref Startup startup, out Started started);
    [DllImport("kernel32", SetLastError = true)] static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool inside);
    static int Main(string[] arguments) {
        if (arguments.Length > 0) Thread.Sleep(Timeout.Infinite);
        Process own = Process.GetCurrentProcess();
        string path = own.MainModule.FileName;
        Startup startup = new Startup(); startup.cb = Marshal.SizeOf(startup);
        Started started; bool inside, childInside = false; int error = 0;
        // Detached, with a Unicode environment, out of the job.
        if (!CreateProcessW(path, new StringBuilder("\"" + path + "\" wait"), IntPtr.Zero, IntPtr.Zero, false, 0x8 | 0x400 | 0x01000000,
                IntPtr.Zero, null, ref startup, out started)) error = Marshal.GetLastWin32Error();
        else IsProcessInJob(started.process, IntPtr.Zero, out childInside);
        IsProcessInJob(own.Handle, IntPtr.Zero, out inside);
        string report = Path.Combine(Path.GetDirectoryName(path), "stand-in.json");
        File.WriteAllText(report + ".half", string.Format("{{\"pid\":{0},\"session\":{1},\"user\":\"{2}\",\"in_job\":{3},\"child\":{4},\"child_in_job\":{5},\"error\":{6}}}",
            own.Id, own.SessionId, WindowsIdentity.GetCurrent().User.Value, inside ? "true" : "false", started.pid, childInside ? "true" : "false", error));
        File.Move(report + ".half", report);
        Thread.Sleep(Timeout.Infinite);
        return 0;
    }
}'''
# A process that doesn't end at once: Windows lets a debugger hold it in its last moment.
HOLD = r'''
using System; using System.Diagnostics; using System.Runtime.InteropServices; using System.Threading;
static class Hold {
    [DllImport("kernel32", SetLastError = true)] static extern bool DebugActiveProcess(int pid);
    [DllImport("kernel32", SetLastError = true)] static extern bool DebugSetProcessKillOnExit(bool kill);
    [DllImport("kernel32", SetLastError = true)] static extern bool WaitForDebugEvent(IntPtr found, uint wait);
    [DllImport("kernel32", SetLastError = true)] static extern bool ContinueDebugEvent(int pid, int tid, uint status);
    static void Say(string text) { Console.WriteLine(text); Console.Out.Flush(); }
    static int Main(string[] arguments) {
        try { Process.EnterDebugMode(); } catch (Exception why) { Say("no debug right: " + why.Message); }
        if (!DebugActiveProcess(int.Parse(arguments[0]))) { Say("not attached: " + Marshal.GetLastWin32Error()); return 1; }
        DebugSetProcessKillOnExit(false);
        Say("attached");
        IntPtr found = Marshal.AllocHGlobal(256);
        while (WaitForDebugEvent(found, 0xffffffff)) {
            int kind = Marshal.ReadInt32(found, 0), pid = Marshal.ReadInt32(found, 4), tid = Marshal.ReadInt32(found, 8);
            if (kind == 5) { Say("held"); Thread.Sleep(1000 * int.Parse(arguments[1])); ContinueDebugEvent(pid, tid, 0x00010002); Say("let go"); return 0; }
            bool own = kind != 1 || Marshal.ReadInt32(found, 16) == unchecked((int)0x80000003);
            ContinueDebugEvent(pid, tid, own ? 0x00010002 : 0x80010001);
        }
        return 2;
    }
}'''
GAME_TASK = 'RubylightWorkRun-game'
KEYS = [pathlib.Path(os.environ.get('ProgramData', r'C:\ProgramData')) / 'Microsoft' / 'Crypto' / name for name in ('Keys', r'RSA\MachineKeys')]


def compiled(source, program):
    """Windows' own C# compiler."""
    text = program.with_suffix('.cs')
    text.write_text(source, encoding='utf-8')
    compiler = pathlib.Path(os.environ['SystemRoot']) / 'Microsoft.NET' / 'Framework64' / 'v4.0.30319' / 'csc.exe'
    du.run([str(compiler), '/nologo', '/platform:x64', f'/out:{program}', str(text)])
    return program


def look(pc):
    """What the script sees of the sessions and programs, for a comparison between an administrator and SYSTEM."""
    return dict(own=pc.session(), console=pc.console(), games=str(wr.GAMES), sessions=pc.sessions(), hosts=sorted(wr.hosts(pc)), programs=pc.programs())


def wrong_look(seen, host, path, now):
    """What is wrong with one `look`, as JSON brings it: `host` is the stand-in's report, `now` in seconds."""
    wrong, console = [], str(seen['console'])
    for pid in (host['pid'], host['child']):
        found = next((program for program in seen['programs'] if program[0] == pid), None)
        if not found or found[1].lower() != 'butterpollo.exe' or (found[2] or '').lower() != str(path).lower() or found[3] != seen['console']:
            wrong.append(f'program {pid} is seen as {found}')
    if seen['hosts'] != sorted((host['pid'], host['child'])):
        wrong.append(f'the isolated host is {seen["hosts"]}')
    signed_in = seen['sessions'].get(console, 0) / 1e7 - 11_644_473_600  # From 1601 to 1970.
    if not 0 < signed_in <= now + 1:
        wrong.append(f'the sign-in in session {console} was at {seen["sessions"].get(console)}')
    if seen['games'].lower() != str(wr.GAMES).lower():
        wrong.append(f'the test game is looked for in {seen["games"]}')
    return wrong


@contextlib.contextmanager
def held():
    """As the script holds the run: the clean-up task finds it at work and does nothing."""
    for _ in range(60):
        with wr.alone() as mine:
            if mine:
                yield
                return
        time.sleep(1)
    raise RuntimeError('another script of the run is still at work')


class SecondSession:
    """Another account, signed in through Remote Desktop to the machine itself."""
    NAME = 'rubylight-second'

    def __init__(self, pc, folder):
        self.pc, self.folder, self.client, self.number = pc, folder, None, None
        # By environment, so that no log shows it.
        self.environment = {**os.environ, 'TEST_PASSWORD': secrets.token_urlsafe(18) + 'aA1!'}
        du.powershell(rf'''
            $server = 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server'
            Set-ItemProperty $server fDenyTSConnections 0
            Set-ItemProperty "$server\WinStations\RDP-Tcp" UserAuthentication 1
            Set-Service TermService -StartupType Manual; Start-Service TermService
            New-LocalUser {self.NAME} -Password (ConvertTo-SecureString $env:TEST_PASSWORD -AsPlainText -Force) | Out-Null
            foreach ($group in 'S-1-5-32-545', 'S-1-5-32-555') {{ Add-LocalGroupMember -SID $group -Member {self.NAME} }}
            # The machine's own certificate is not one the client knows.
            $client = 'HKCU:\Software\Microsoft\Terminal Server Client'
            New-Item $client -Force | Out-Null
            Set-ItemProperty $client AuthenticationLevelOverride 0 -Type DWord
            cmdkey.exe /generic:TERMSRV/127.0.0.2 "/user:$env:COMPUTERNAME\{self.NAME}" "/pass:$env:TEST_PASSWORD" | Out-Null
            if ($LASTEXITCODE) {{ throw 'cmdkey failed' }}''', env=self.environment)

    def open(self):
        before = self.pc.sessions()
        self.client = subprocess.Popen(['mstsc.exe', '/v:127.0.0.2', '/w:1024', '/h:768'])
        try:
            self.number = du.wait_until('a second Windows session', lambda: next(
                (number for number, at in self.pc.sessions().items() if number not in before and at), None), 150)
            du.wait_until('the desktop of the second session', lambda: any(
                session == self.number and name.lower() == 'explorer.exe' for _, name, _, session in self.pc.programs()), 120)
        except TimeoutError:
            self.picture()
            raise
        return self.number

    def picture(self):
        """What the screen showed when no session came."""
        with contextlib.suppress(Exception):
            print(du.run(['query', 'session'], ok=None).stdout)
            du.powershell(rf'''
                Add-Type -AssemblyName System.Windows.Forms, System.Drawing
                $size = [Windows.Forms.Screen]::PrimaryScreen.Bounds
                $picture = [Drawing.Bitmap]::new($size.Width, $size.Height)
                [Drawing.Graphics]::FromImage($picture).CopyFromScreen($size.Location, [Drawing.Point]::Empty, $size.Size)
                $picture.Save('{self.folder / "no-second-session.png"}')''')

    def play(self):
        """The test game in this session, as the second account's own program."""
        du.powershell(rf'''
            $principal = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\{self.NAME}" -LogonType Interactive
            $action = New-ScheduledTaskAction -Execute '{wr.GAMES / "game_probe.exe"}' -Argument wait
            Register-ScheduledTask '{GAME_TASK}' -Principal $principal -Action $action -Force | Out-Null
            Start-ScheduledTask '{GAME_TASK}' ''')
        du.wait_until('the test game in the second session', lambda: any(
            session == self.number and name.lower() == 'game_probe.exe' for _, name, _, session in self.pc.programs()), 60)

    def is_open(self):
        return self.number in self.pc.sessions()

    def close(self):
        du.run(['schtasks', '/delete', '/f', '/tn', GAME_TASK], ok=None)
        if self.number and self.is_open():
            self.pc.sign_off(self.number)
            du.wait_until('the end of the second session', lambda: not self.is_open(), 60)
        if self.client and self.client.poll() is None:
            self.client.kill()
        self.number = self.client = None


class Rehearsal:
    def __init__(self, pc, args, report):
        self.pc, self.args, self.report, self.second = pc, args, report, None
        self.stand_in = compiled(STAND_IN, report.folder.parent / 'stand-in.exe')
        self.hold = compiled(HOLD, report.folder.parent / 'hold.exe')

    # Parts of a round.

    def begin(self, switch=False):
        """As `prepare` and `run` begin."""
        self.args.switch_installed_driver = switch
        self.record = wr.record_pc(self.pc, self.args.package, work=False)
        self.pc.set_children(True)
        wr.note(self.record, phase='running', boot=wr.boot())
        return wr.Run(self.pc, self.record, self.args, self.report)

    def host(self):
        """The stand-in, laid out and started as `Run.lay_out` and `Run.start_host` do it."""
        folder = wr.FOLDER / 'host'
        folder.mkdir(exist_ok=True)
        for name in (folder / 'stand-in.json', wr.FOLDER / 'host.pid', wr.FOLDER / 'host.code'):
            name.unlink(missing_ok=True)
        self.host_path = folder / 'butterpollo.exe'
        shutil.copy2(self.stand_in, self.host_path)
        wr.write(wr.FOLDER / 'host.json', json.dumps([str(self.host_path)]))
        wr.system_task(wr.HOST_TASK, ['host'], '/sc', 'once', '/st', '00:00')
        du.run(['schtasks', '/run', '/tn', wr.HOST_TASK])
        du.wait_until('the stand-in for the host', (folder / 'stand-in.json').is_file, 60)
        return json.loads((folder / 'stand-in.json').read_text())

    def held_back(self, pid, seconds):
        """Lets `pid` end only `seconds` after it was told to."""
        said = self.report.folder / f'hold-{pid}.log'
        with open(said, 'w') as out:
            holder = subprocess.Popen([str(self.hold), str(pid), str(seconds)], stdout=out, stderr=subprocess.STDOUT)
        du.wait_until('the hold on the stand-in', lambda: 'attached' in said.read_text(), 20)
        return holder, said

    def clean_by_task(self, whole, *named):
        """The clean-up as it comes when the script is gone: the run's own task. Returns how long it took."""
        wr.CLEANED.unlink(missing_ok=True)
        started = time.monotonic()
        du.run(['schtasks', '/run', '/tn', wr.CLEAN_TASK])
        try:
            du.wait_until('the end of the clean-up task', lambda: du.run(['schtasks', '/query', '/tn', wr.CLEAN_TASK], ok=None).returncode, 400, 1)
        except TimeoutError as error:
            self.report.check('the clean-up task ends and takes itself away', False, error)
        took = time.monotonic() - started
        log = wr.CLEANED.read_text(encoding='utf-8') if wr.CLEANED.is_file() else 'no log'
        print(log)
        if whole:
            self.report.check('its own task cleans up: folder and task gone, nothing failed', 'ok   the PC is as recorded' in log and
                              'FAIL' not in log and not wr.FOLDER.exists(), log[-1200:] if 'FAIL' in log or wr.FOLDER.exists() else f'{took:.0f} s')
        else:
            missing = [text for text in ('NOT CLEAN', *named) if text not in log]
            self.report.check('its own task says NOT CLEAN, names what is left and keeps the record', not missing and
                              (wr.load() or {}).get('phase') == 'stuck', f'missing: {missing}, {log[-1200:]}' if missing else '')
        return took

    def clean_by_hand(self):
        """`workstation_run.py clean`, as a person starts it."""
        done = du.run([sys.executable, str(wr.FOLDER / 'workstation_run.py'), 'clean'], 400, None)
        print(done.stdout, done.stderr)
        return done.returncode

    def start_over(self):
        """After a round that broke off, so that the next one says something of its own."""
        if self.second:
            self.second.close()
        if not wr.FOLDER.exists():
            return
        print('This round left something. Taken away for the next one:')
        with contextlib.suppress(Exception), held():
            if wr.RECORD.is_file():
                wr.clean_now(self.pc, if_due=False)
        for task in (wr.HOST_TASK, wr.CLEAN_TASK):
            du.run(['schtasks', '/delete', '/f', '/tn', task], ok=None)
        for pid in wr.hosts(self.pc):
            self.pc.kill(pid)
        time.sleep(2)
        for folder in (wr.FOLDER, wr.GAMES):
            shutil.rmtree(folder, ignore_errors=True)

    # The rounds.

    def driver_waits(self):
        with held():
            turn = self.begin()
            self.report.check('child sessions can be turned on', self.pc.children())
            turn.driver()
            turn.pads()
            host = self.host()
            self.report.check('the run\'s own task starts a host as SYSTEM at the screen', (host['user'], host['session']) ==
                              ('S-1-5-18', self.pc.console()), host)
            self.report.check('that host can start a worker outside of every job', not host['error'] and not host['child_in_job'], host)
            self.looks(host)
            key = self.stray_certificates()
        self.clean_by_task(True)
        left = du.powershell(f"@(Get-ChildItem Cert:\\ -Recurse | Where-Object {{ $_.Subject -eq '{wr.SUBJECT}' }}).Count").strip()
        self.report.check('no copy of the certificate and no private key is left', left == '0' and not self.key_files(key), f'{left}, {self.key_files(key)}')
        self.report.check('the host and its worker are gone', not wr.hosts(self.pc), wr.hosts(self.pc))

    def looks(self, host):
        seen = self.report.folder / 'look-system.json'
        code = du.as_system([sys.executable, pathlib.Path(__file__).resolve(), 'look', seen], 60)
        views = {'an administrator': json.loads(json.dumps(look(self.pc))), 'SYSTEM': json.loads(seen.read_text(encoding='utf-8')) if code == 0 else None}
        for who, view in views.items():
            wrong = wrong_look(view, host, self.host_path, time.time()) if view else [f'exit code {code}']
            self.report.check(f'{who} sees the sessions and programs right', not wrong, wrong)
        self.report.check('SYSTEM looked from session 0', bool(views['SYSTEM']) and views['SYSTEM']['own'] == 0)

    def stray_certificates(self):
        """A test certificate that kept its private key, and a copy in one more store. Returns the key file's name."""
        key = du.powershell(rf'''
            $one = New-SelfSignedCertificate -Type CodeSigningCert -Subject '{wr.SUBJECT}' -CertStoreLocation Cert:\LocalMachine\My `
                -KeyAlgorithm RSA -KeyLength 2048 -HashAlgorithm SHA256
            $store = [Security.Cryptography.X509Certificates.X509Store]::new('CA', 'LocalMachine')
            $store.Open('ReadWrite'); $store.Add([Security.Cryptography.X509Certificates.X509Certificate2]::new($one.RawData)); $store.Close()
            [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPrivateKey($one).Key.UniqueName''').strip()
        self.report.check('a stray certificate has a key file', bool(self.key_files(key)), key)
        return key

    @staticmethod
    def key_files(name):
        return [str(folder) for folder in KEYS if (folder / name).exists()]

    def driver_lent(self):
        with held():
            self.begin(switch=True).driver()
            now, before = self.pc.gamepad(), self.record['before']['gamepad']
            self.report.check('the installed device uses the test driver', now['version'] != before['version'] and now['status'] == 'OK', now)
            holder, said = self.held_back(self.host()['pid'], 25)
        took = self.clean_by_task(True)
        holder.wait(60)
        self.report.check('the clean-up waited for a host that hung for 25 s', took > 25 and 'let go' in said.read_text(), f'{took:.0f} s, {said.read_text()}')

    def own_session(self):
        with held():
            self.begin()
            wr.note(self.record, games=True)
            wr.GAMES.mkdir()
            shutil.copy2(self.stand_in, wr.GAMES / 'game_probe.exe')
            self.second.open()
            self.second.play()
        self.clean_by_task(True)
        self.report.check('a session with the test game in it was signed off', not self.second.is_open() and not wr.GAMES.exists())

    def strange_session(self):
        with held():
            self.begin()
            number = self.second.open()
        self.clean_by_task(False, f'Windows session {number} does not prove to be this run\'s')
        self.report.check('a session without the test game was left alone', self.second.is_open(), f'session {number}')
        self.report.check('child sessions stay on while it is open', self.pc.children())
        self.second.close()
        self.report.check('once a person signed it off, `clean` puts the rest back', self.clean_by_hand() == 0 and not wr.FOLDER.exists())

    def not_to_be_put_back(self):
        invented = 'Root CN=Rubylight, a certificate that was never there 00'
        with held():
            self.begin()
            self.record['before']['certificates'].append(invented)
            wr.note(self.record)
        self.clean_by_task(False, f'gone: {invented}')
        with held():
            record = wr.load()
            record['before']['certificates'].remove(invented)
            wr.note(record)
            holder, said = self.held_back(self.host()['pid'], 45)
            with wr_values(HOST_ENDS=5, PENDING=5), contextlib.redirect_stdout(io.StringIO()) as printed:
                code = wr.clean_now(self.pc, if_due=False)
        print(printed.getvalue())
        self.report.check('a host that outlasts the wait makes the clean-up fail', code == 1 and wr.FOLDER.exists() and
                          'FAIL the isolated host is gone' in printed.getvalue(), code)
        holder.wait(90)
        # A made-up line of the host's log: exit code 3 has to come out of the script itself.
        logs = wr.FOLDER / 'profile' / 'logs'
        logs.mkdir(parents=True)
        (logs / 'butterpollo.log').write_text('WARN slow encoder call call="SubmitInput" elapsed_ms=2950\n')
        code = self.clean_by_hand()
        self.report.check('after a hang of the video engine the clean-up ends with 3', code == EXIT_GPU_HANG and not wr.FOLDER.exists(), code)


@contextlib.contextmanager
def wr_values(**values):
    before = {name: getattr(wr, name) for name in values}
    vars(wr).update(values)
    try:
        yield
    finally:
        vars(wr).update(before)


# (what, how, whether it needs the second session).
ROUNDS = (
    ('The test driver only waits in the driver store', Rehearsal.driver_waits, False),
    ('The test driver is lent to the installed device, and the host hangs for a while', Rehearsal.driver_lent, False),
    ('A second session with the test game in it', Rehearsal.own_session, True),
    ('A second session that proves nothing', Rehearsal.strange_session, True),
    ('Something that can\'t be put back, a host that stays, and a video engine that hung', Rehearsal.not_to_be_put_back, False),
)


def rehearse(pc, args):
    wr.ports()
    report = du.Report(pathlib.Path(os.environ['RUNNER_TEMP']) / 'workstation-run' / 'evidence')
    with report.step('What this Windows is'):
        print(du.run(['cmd', '/c', 'ver']).stdout, du.run(['query', 'session'], ok=None).stdout, du.run(['whoami', '/all']).stdout)
        print('edition', pc.edition(), '\nscreens', pc.screens())
        report.check('prepare would refuse this Windows Server', bool(wr.no_work(pc.edition())), wr.no_work(pc.edition()) or '')
    turn = Rehearsal(pc, args, report)
    with report.step('The published driver, as an installed Rubylight has it'):
        installer = args.old / 'drivers' / 'rubylight-gamepad' / 'install-local.ps1'
        du.run(['powershell.exe', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', str(installer)], 300)
        report.check('it is installed', (pc.gamepad() or {}).get('status') == 'OK', pc.gamepad())
    # Once before any record: the first sign-in makes the account's profile and Remote Desktop's certificate.
    with report.step('Whether this Windows opens a second session'):
        try:
            second = SecondSession(pc, report.folder)
            try:
                number = second.open()
            finally:
                second.close()
            report.check('a second session opens and ends', True, f'session {number}')
            turn.second = second
        except (OSError, RuntimeError) as why:  # TimeoutError is an OSError.
            print(f'{type(why).__name__}: {why}')
    for name, action, needs_second in ROUNDS:
        if needs_second and not turn.second:
            report.not_tested(name, 'this Windows opened no second session; the first real proof is then the run on a PC')
            continue
        with report.step(name):
            action(turn)
        try:
            turn.start_over()
        except Exception as error:
            report.check('the next round starts afresh', False, f'{type(error).__name__}: {error}')
    for name in ('Work in a child session', 'hung worker', 'stopping half way', 'killed host', 'background game'):
        report.not_tested(name, 'needs a Windows that has Work, a new sign-in with a password, and a GPU encoder for games')
    return report.finish()


def main():
    # As in workstation_run.py: PowerShell 7's module path hides Windows PowerShell's own modules.
    os.environ.pop('PSModulePath', None)
    if sys.argv[1:2] == ['look']:  # From `Rehearsal.looks`, as SYSTEM. It only reads.
        pathlib.Path(sys.argv[2]).write_text(json.dumps(look(wr.Pc())), encoding='utf-8')
        return 0
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ('package', 'tools', 'old'):
        parser.add_argument(f'--{name}', type=pathlib.Path, required=True)
    args = parser.parse_args()
    hosted = os.environ.get('GITHUB_ACTIONS') == 'true' and os.environ.get('RUNNER_ENVIRONMENT') == 'github-hosted'
    if os.name != 'nt' or not hosted or not ctypes.windll.shell32.IsUserAnAdmin():
        parser.error('it replaces drivers and adds an account: only a GitHub-hosted Windows runner may run it')
    for name in ('package', 'tools', 'old'):
        folder = getattr(args, name)
        if not folder.is_dir():
            parser.error(f'--{name} is no folder')
        setattr(args, name, folder.resolve())
    return rehearse(wr.Pc(), args)


if __name__ == '__main__':
    sys.exit(main())
