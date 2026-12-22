"""Work and background games in a real Windows child session, on a PC that keeps its own Rubylight.

usage: workstation_run.py prepare --package DIR                       records the PC, turns child sessions on
       workstation_run.py run --package DIR --tools DIR [--hands] [--switch-installed-driver]
       workstation_run.py clean                                       puts everything back, any time, again and again
       workstation_run.py status
       workstation_run.py start --package DIR --tools DIR [--minutes N] [...]  prepare and run with nobody at the PC, as a job of the queue

All but `start` need an administrator. `--package` is what rust/build.ps1 -Package lays out, unpacked. `--tools` holds
game_probe.exe, nightjar-cli.exe with its DLLs, and driver_tests.exe (the test program of butterpollo-win-io).
workstation_rehearsal.py goes through all that a throw-away Windows of GitHub can show.

prepare   refuses a PC that Work can't run on, Windows Home first of all. Writes RECORD before it changes
          anything, lists the exact commands that bring the installed gamepad driver back in RESTORE.txt, proves
          that the clean-up task can start, and turns Windows child sessions on. If they were off, or the last
          sign-in was not with the password, the person signs out and in again with the password, which Windows
          needs before it opens such a session.
run       starts an isolated host (own profile, ports and RunManifest) as SYSTEM through one scheduled task,
          goes through STEPS, each with a time limit, and cleans up, also after a failure. `--hands` keeps the
          host running at the end for the steps that need a person.
start     does both from an ordinary program in the session at the screen, on a PC that gives administrators their
          rights without asking. It writes to RubylightWorkRun/last.log in the account's folder and goes on if the
          program that started it is ended. Where a person would be needed, such as for a new sign-in, it cleans
          up and ends.
clean     ends the host and its own child session, takes the test driver and the test certificate out, turns child
          sessions, clipboard settings and default sound devices back, and compares the PC with RECORD.

A child session counts as this run's own only if one of the run's programs was seen running in it. Any other new
Windows session may hold somebody's unsaved work: it is left alone and named, and the PC is then NOT CLEAN. Before every
step the installed Rubylight has to be idle and no such session open; otherwise the run cleans up and ends.

A second scheduled task looks every five minutes and cleans up when this script died, Windows restarted, or
nobody came back after `prepare` (see `due`). A child session that does not end is never answered with a
restart: the run stops, says so, and leaves the rest of its record for a person. After a restart nobody may be
signed in yet: everything of the PC itself goes back at once, the person's own settings and the comparison follow
with the sign-in.

No setting of a monitor is changed. The one ordinary stream shows the 1080p monitor and no other.

The installed Rubylight is not touched. Its gamepad device keeps its driver: the test driver only waits in
Windows' driver store, where the pads of a test find it. The published drivers up to 8.0.2 have no private
pad, and the host asks the installed device for it, so with one of those every step with a background game is
"not run". `--switch-installed-driver` lends that device the test driver for the run. It needs the owner's
own yes.

An AMD video-engine hang ends the run with exit code 3 (gpu_hang.py), also when the clean-up has something to say or
does the cleaning alone after the script died: find out why, never start it again.
"""
import argparse, contextlib, ctypes, getpass, hashlib, itertools, json, os, pathlib, re, secrets, shutil, subprocess, sys, threading, time
from collections import Counter
from datetime import datetime, timezone

import driver_update as du
from gpu_hang import EXIT_GPU_HANG, STALL_GRACE, Guard, exit_hang_process

FOLDER = pathlib.Path(os.environ.get('ProgramData', r'C:\ProgramData')) / 'RubylightWorkRun'
RECORD = FOLDER / 'record.json'
# The game of the steps, where the PC's user may write, and what the clean-up task said last.
GAMES = pathlib.Path(os.environ.get('PUBLIC', r'C:\Users\Public')) / 'RubylightWorkRunGame'
CLEANED = FOLDER.with_name('RubylightWorkRun-cleaned.log')
HOST_TASK, CLEAN_TASK = 'RubylightWorkRun-host', 'RubylightWorkRun-clean'
SUBJECT = 'CN=Rubylight isolated run (throw-away test certificate)'
# Inside the block of isolated tests, 48518 to 48599. The host's other ports follow from its HTTP port.
HTTP, WORK_PORT = 48523, 48590
# After this long a PC that was only prepared goes back by itself.
FORGOTTEN = 3 * 3600
# A host whose script died may still be opening a session. It shows itself within this time, or not at all.
PENDING = 60
# A host that hangs in the graphics driver outlives its end by up to 34 s (gpu_hang.py).
HOST_ENDS = 60
# What has to be as before. Everything else in the comparison is Windows' own life and only listed.
EXACT = ('children', 'gamepad', 'packages', 'certificates', 'devices', 'clipboard', 'sound', 'remote_desktop', 'screens', 'sessions')
# Work refuses to start with one of these on.
PRIVACY = ('EnableClipboardHistory', 'EnableCloudClipboard')
ELSEWHERE = 'Start this at the PC itself, not through Remote Desktop or SSH.'
# What `start` writes, for reading it from elsewhere.
LOG = pathlib.Path.home() / 'RubylightWorkRun' / 'last.log'
LOUD = .001  # A default output above this plays something.
CLIPBOARD = r'Software\Microsoft\Clipboard'


# Decisions. No Windows needed; test_workstation_run.py covers these.

def due(record, now, held):
    """Whether the clean-up task has to act: a run whose script is gone, or one nobody came back to.
    `held` says that a script of this run is still at work."""
    if held or not record:
        return False
    if record['phase'] == 'prepared':
        return now - record['at'] > FORGOTTEN
    # 'stuck' waits for a person. After 'closed' only the run's own folder and task can be left.
    return record['phase'] in ('preparing', 'running', 'cleaning', 'closed')


class Refused(Exception):
    """The run can't start here, and nothing was changed."""


def no_work(edition):
    """Why Windows itself has no Work here, None if it does. The host's own list: rust/windows/io/src/workstation.rs."""
    if edition.startswith(('Professional', 'Education', 'Enterprise')):
        return None
    name = 'Windows Home' if edition.startswith('Core') else f'the Windows edition "{edition}"'
    return f'This is {name}, which can\'t run Workstation Mode. It needs Windows Pro, Education or Enterprise.'


def test_monitor(diagnostics):
    """The device id of the monitor that the ordinary stream shows: the only one, or the only one with 1080p.
    `diagnostics` is what `butterpollo.exe --diagnostics` prints."""
    sizes = {display['display_name']: (display['width'], display['height']) for display in diagnostics['displays']}
    monitors = diagnostics['monitors']
    if len(monitors) > 1:
        monitors = [monitor for monitor in monitors if sizes.get(monitor['display_name']) == (1920, 1080)]
    if len(monitors) != 1:
        raise Refused(f'The run needs exactly one 1080p monitor for its ordinary stream, and {len(monitors)} are on.')
    return monitors[0]['device_id']


def restarted(before, now):
    """Whether Windows started again between two readings of `boot`. The clock is set a little now and then."""
    return before is not None and abs(now - before) > 60


def obstacles(state):
    """Why Work can't run on this PC. The run changes no Remote Desktop setting, so these end it at once."""
    desktop, found = state['remote_desktop'], []
    if desktop['refused'] != 0:
        found.append('Remote Desktop is off')
    if desktop['nla'] != 1:
        found.append('Remote Desktop does not ask for network level authentication')
    if desktop['service'] != 'Running':
        found.append(f'the Remote Desktop service is {desktop["service"]}')
    return found


def same_driver(before, after):
    """`after` with the old name of the installed gamepad driver's package, if only its number changed: it gets a
    new one when its copy had to come back."""
    old, new = before.get('gamepad'), after.get('gamepad')
    if not old or not new or old['inf'] == new['inf'] or {**new, 'inf': old['inf']} != old:
        return after
    named = [line.replace(new['inf'], old['inf'], 1) if line.split(' ', 1)[0] == new['inf'] else line for line in after['packages']]
    return {**after, 'gamepad': old, 'packages': named}


def compare(before, after):
    """({kind: [differences]} that must not be, the same for what Windows may change by itself)."""
    found, after = {}, same_driver(before, after)
    for kind in sorted(before.keys() | after.keys()):
        old, new = before.get(kind), after.get(kind)
        if kind == 'screens' and None in (old, new):
            continue  # SYSTEM in session 0 sees no monitor.
        if isinstance(old, list) and isinstance(new, list):
            old, new = ([item for item in items if 'RubylightWorkRun' not in item] for items in (old, new))
            lines = [f'gone: {item}' for item in sorted((Counter(old) - Counter(new)).elements())]
            lines += [f'new: {item}' for item in sorted((Counter(new) - Counter(old)).elements())]
        else:
            lines = [] if old == new else [f'was {old}, is {new}']
        if lines:
            found[kind] = lines
    return ({kind: lines for kind, lines in found.items() if kind in EXACT},
            {kind: lines for kind, lines in found.items() if kind not in EXACT})


def is_ours(path):
    """Whether a program of this run lies at `path`. None, a path Windows would not tell, is no."""
    found = pathlib.PureWindowsPath(path or '')
    return any(found.is_relative_to(str(folder)) for folder in (FOLDER / 'host', GAMES))


def proofs(programs, people):
    """The sessions that prove to be this run's: one of its programs runs in them. `programs` is what
    `Pc.programs` found. Never one of `people`, where somebody was signed in at the screen and this run's host
    itself runs, and never one with another Rubylight in it: that may be the installed one's Work."""
    ours = {session for _, _, path, session in programs if is_ours(path)}
    return ours - {0, *people} - {session for _, name, path, session in programs if name.lower() == 'butterpollo.exe' and not is_ours(path)}


def driver_version(inf):
    """The version in a driver's INF text, None without one."""
    found = re.search(r'(?im)^\s*DriverVer\s*=\s*[^,\n]+,\s*([\d.]+)', inf)
    return found and found[1]


def account(password):
    """sunshine_state.json with the console's account, so that nobody can claim the console first."""
    salt = secrets.token_hex(8)
    digest = hashlib.sha256((password + salt).encode()).digest()[::-1].hex().upper()
    return json.dumps({'username': 'test', 'salt': salt, 'password': digest})


def pad_packages(listing):
    """The published names of Rubylight's gamepad packages, from `(name, INF text)` pairs."""
    return sorted(name for name, text in listing
                  if re.search(r'(?im)^\s*CatalogFile\S*\s*=\s*rubylight_vgamepad\.cat', text))


def restore_text(gamepad, backup):
    """How a person brings the installed gamepad driver back, with this PC's own names."""
    if not gamepad:
        return 'There was no Rubylight gamepad device before the run, so there is none to bring back.\n'
    return (f'''The installed Rubylight's gamepad driver before the run:
  device   {gamepad['instance']}
  package  {gamepad['inf']}, version {gamepad['version']}
  copy     {backup}

In a PowerShell window opened as administrator:

1. See what the device uses now:
     Get-PnpDeviceProperty -InstanceId '{gamepad['instance']}' -KeyName DEVPKEY_Device_DriverInfPath, DEVPKEY_Device_DriverVersion
   If it says {gamepad['inf']} and {gamepad['version']}, nothing has to be done.
2. Otherwise take the test driver out, with the oemNN.inf that step 1 showed:
     pnputil /delete-driver oemNN.inf /uninstall /force
   Windows gives the device its older package back, which stayed in its driver store.
3. If step 1 still shows no driver, or another one, install the copy:
     pnputil /add-driver '{backup}\\*.inf' /subdirs /install
4. Start the device again, and check step 1:
     pnputil /restart-device '{gamepad['instance']}'

Never use install-local.ps1 -Uninstall here: it removes the installed Rubylight's driver too.
''')


def lines_of(text):
    """A game_probe report. A last line that was cut off when the program was ended is left out."""
    found = []
    for line in text.splitlines():
        with contextlib.suppress(ValueError):
            found.append(json.loads(line))
    return found


def parts_seen(report):
    """Which parts of nightjar-cli's test controller (pad_state in its harness.rs) reached a report."""
    seen = set()
    for line in report:
        for pad in line.get('players', ()):
            if pad['buttons'] & 0x1000:
                seen.add('button')
            if pad['triggers'][0] >= 150:
                seen.add('trigger')
            if pad['left'][0] >= 12_000 and abs(pad['left'][1]) >= 6_000:
                seen.add('stick')
    return seen


def judge_game(report, console):
    """What is wrong with what the game saw. An empty list is a pass."""
    start = next((line for line in report if line['event'] == 'start'), None)
    if not start:
        return ['the game wrote no report']
    wrong = []
    if start['session'] == console:
        wrong.append('the game ran in the session of the PC\'s own user')
    if missing := {'button', 'trigger', 'stick'} - parts_seen(report):
        wrong.append(f'the device\'s controller did not reach the game: no {", ".join(sorted(missing))}')
    if max((len(line['players']) for line in report if line['event'] == 'pads'), default=0) > 1:
        wrong.append('the game saw more than one controller')
    if any(line['event'] == 'input' for line in report):
        wrong.append('a key or a click reached the game')
    if any(line['event'] == 'no_tone' for line in report):
        wrong.append('the game had no speakers')
    return wrong


def judge_console(report):
    """What of a background game showed at the PC, from the listener in its session."""
    wrong = []
    if not any(line['event'] == 'end' for line in report):
        wrong.append('the listener at the PC did not finish')
    if any(line['players'] for line in report if line['event'] == 'pads'):
        wrong.append('a program at the PC saw a controller')
    levels = [line['loudest'] for line in report if line['event'] == 'sound']
    if not levels or None in levels:
        wrong.append('the level of the PC\'s speakers could not be read')
    elif max(levels) > LOUD:
        wrong.append(f'the PC\'s default speakers played something (level {max(levels):.4f})')
    return wrong


def judge_client(text):
    """What is wrong with what nightjar-cli received."""
    number = lambda pattern: float(found[1]) if (found := re.search(pattern, text)) else 0
    wrong = []
    if number(r'RESULT frames=\d+ decoded_frames=(\d+)') < 30:
        wrong.append('hardly any picture arrived')
    if not number(r'frames_with_luma_contrast=(\d+)'):
        wrong.append('the pictures were blank')
    if number(r'AUDIO_SIGNAL samples=\d+ peak=([\d.]+)') < .01:
        wrong.append('no sound arrived')
    if not re.search(r'RUMBLE controller=0 low=[1-9]', text):
        wrong.append('no rumble arrived')
    return wrong


# This PC.

class Pc:
    """Reads and changes Windows, each change behind a line in RECORD that says it may have happened."""

    def __init__(self):
        self.wts = ctypes.WinDLL('wtsapi32', use_last_error=True)
        self.kernel = ctypes.WinDLL('kernel32', use_last_error=True)

    def children(self):
        on = ctypes.c_int()
        if not self.wts.WTSIsChildSessionsEnabled(ctypes.byref(on)):
            raise ctypes.WinError(ctypes.get_last_error())
        return bool(on.value)

    def set_children(self, on):
        if not self.wts.WTSEnableChildSessions(int(on)):
            raise ctypes.WinError(ctypes.get_last_error())
        if self.children() != on:
            raise RuntimeError(f'Windows did not turn child sessions {"on" if on else "off"}')

    def console(self):
        return self.kernel.WTSGetActiveConsoleSessionId()

    def session(self):
        found = ctypes.c_ulong()
        self.kernel.ProcessIdToSessionId(os.getpid(), ctypes.byref(found))
        return found.value

    def child(self):
        """The child session of the calling session, None without one."""
        found = ctypes.c_ulong(0xffffffff)
        if self.wts.WTSGetChildSessionId(ctypes.byref(found)) and found.value not in (0, 0xffffffff):
            return found.value
        return None

    def sessions(self):
        """{number: when somebody signed in there} of every session Windows still has, without its listeners.
        0 for a time Windows does not tell. A number alone may be another session's later."""
        class Info(ctypes.Structure):
            _fields_ = [('id', ctypes.c_ulong), ('name', ctypes.c_wchar_p), ('state', ctypes.c_int)]

        class Times(ctypes.Structure):  # WTSINFOW
            _fields_ = [('state', ctypes.c_int), ('id', ctypes.c_ulong), ('traffic', ctypes.c_ulong * 6), ('station', ctypes.c_wchar * 32),
                        ('domain', ctypes.c_wchar * 17), ('user', ctypes.c_wchar * 21), ('connected', ctypes.c_longlong),
                        ('left', ctypes.c_longlong), ('input', ctypes.c_longlong), ('signed_in', ctypes.c_longlong), ('now', ctypes.c_longlong)]

        def signed_in(session):
            times, size = ctypes.POINTER(Times)(), ctypes.c_ulong()
            if not self.wts.WTSQuerySessionInformationW(None, session, 24, ctypes.byref(times), ctypes.byref(size)):
                return 0
            try:
                return times.contents.signed_in if size.value >= ctypes.sizeof(Times) else 0
            finally:
                self.wts.WTSFreeMemory(times)
        items, count = ctypes.POINTER(Info)(), ctypes.c_ulong()
        if not self.wts.WTSEnumerateSessionsW(None, 0, 1, ctypes.byref(items), ctypes.byref(count)):
            raise ctypes.WinError(ctypes.get_last_error())
        try:
            listening = 6
            return {items[at].id: signed_in(items[at].id) for at in range(count.value) if items[at].state != listening}
        finally:
            self.wts.WTSFreeMemory(items)

    def sign_off(self, session):
        self.wts.WTSLogoffSession(None, session, 0)

    def programs(self):
        """[(pid, name, path, session)] of everything that runs outside of session 0. The path is None where
        Windows does not tell it."""
        class Entry(ctypes.Structure):
            _fields_ = [('size', ctypes.c_ulong), ('usage', ctypes.c_ulong), ('pid', ctypes.c_ulong), ('heap', ctypes.c_void_p),
                        ('module', ctypes.c_ulong), ('threads', ctypes.c_ulong), ('parent', ctypes.c_ulong), ('priority', ctypes.c_long),
                        ('flags', ctypes.c_ulong), ('exe', ctypes.c_wchar * 260)]
        self.kernel.CreateToolhelp32Snapshot.restype = self.kernel.OpenProcess.restype = ctypes.c_void_p

        def path(pid):
            handle = ctypes.c_void_p(self.kernel.OpenProcess(0x1000, False, pid))
            if not handle.value:
                return None
            try:
                text, size = ctypes.create_unicode_buffer(32768), ctypes.c_ulong(32768)
                return text.value if self.kernel.QueryFullProcessImageNameW(handle, 0, text, ctypes.byref(size)) else None
            finally:
                self.kernel.CloseHandle(handle)
        snapshot = ctypes.c_void_p(self.kernel.CreateToolhelp32Snapshot(2, 0))
        entry, found = Entry(size=ctypes.sizeof(Entry)), []
        try:
            more = self.kernel.Process32FirstW(snapshot, ctypes.byref(entry))
            while more:
                session = ctypes.c_ulong()
                if self.kernel.ProcessIdToSessionId(entry.pid, ctypes.byref(session)) and session.value:
                    found.append((entry.pid, entry.exe, path(entry.pid), session.value))
                more = self.kernel.Process32NextW(snapshot, ctypes.byref(entry))
        finally:
            self.kernel.CloseHandle(snapshot)
        return found

    def suspend(self, pid):
        """A program that hangs, without ending it."""
        self.kernel.OpenProcess.restype = ctypes.c_void_p
        handle = ctypes.c_void_p(self.kernel.OpenProcess(0x0800, False, pid))
        if not handle.value:
            raise ctypes.WinError(ctypes.get_last_error())
        try:
            if status := ctypes.WinDLL('ntdll').NtSuspendProcess(handle):
                raise RuntimeError(f'could not suspend {pid}: {status & 0xffffffff:#x}')
        finally:
            self.kernel.CloseHandle(handle)

    def kill(self, pid):
        du.run(['taskkill', '/f', '/pid', str(pid)], ok=None)

    def gamepad(self):
        """The installed gamepad device with its driver, None without one."""
        found = json.loads(du.powershell(r'''
            $device = @(Get-PnpDevice -PresentOnly | Where-Object { $_.HardwareID -contains 'Root\RubylightVirtualGamepad' })[0]
            if (-not $device) { 'null' } else {
                $of = { param($key) [string]($device | Get-PnpDeviceProperty -KeyName $key).Data }
                ConvertTo-Json -Compress -InputObject ([pscustomobject]@{ instance = $device.InstanceId; status = [string]$device.Status
                    inf = & $of DEVPKEY_Device_DriverInfPath; version = & $of DEVPKEY_Device_DriverVersion }) }'''))
        return found or None

    INF = pathlib.Path(os.environ.get('SystemRoot', r'C:\Windows')) / 'INF'

    def pad_packages(self):
        return pad_packages((path.name, read_inf(path)) for path in self.INF.glob('oem*.inf'))

    def inf(self, name):
        return read_inf(self.INF / name)

    def edition(self):
        import winreg
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r'SOFTWARE\Microsoft\Windows NT\CurrentVersion') as key:
            return winreg.QueryValueEx(key, 'EditionID')[0]

    def steam_game(self, sid):
        """The game Steam runs, 0 without one or without Steam."""
        import winreg
        try:
            with winreg.OpenKey(winreg.HKEY_USERS, rf'{sid}\Software\Valve\Steam') as key:
                return winreg.QueryValueEx(key, 'RunningAppID')[0]
        except FileNotFoundError:
            return 0

    def signed_in(self, sid):
        """Whether the person's own settings can be read and written now."""
        import winreg
        try:
            winreg.OpenKey(winreg.HKEY_USERS, rf'{sid}\Software').Close()
            return True
        except FileNotFoundError:
            return False

    def screens(self):
        """Each monitor's place, size, refresh rate and which is the main one. None where no monitor can be seen."""
        if self.session() != self.console():
            return None
        from e2e_result import display_refresh
        found = json.loads(du.powershell(r'''
            Add-Type -AssemblyName System.Windows.Forms
            ConvertTo-Json -Compress -InputObject @([Windows.Forms.Screen]::AllScreens | ForEach-Object {
                "$($_.DeviceName) $($_.Bounds)$(if ($_.Primary) { ' main' })" })'''))
        return [f'{line} {display_refresh(line.split(" ")[0])} Hz' for line in found]

    def owner(self):
        """The SID of the person at the PC, whose settings count, also when SYSTEM asks."""
        return du.powershell(r'''
            $name = (Get-CimInstance Win32_ComputerSystem).UserName
            if ($name) { [Security.Principal.NTAccount]::new($name).Translate([Security.Principal.SecurityIdentifier]).Value }''').strip()

    def clipboard(self, sid):
        import winreg
        found = {}
        for name in ('EnableClipboardHistory', 'EnableCloudClipboard', 'CloudClipboardAutomaticUpload'):
            try:
                with winreg.OpenKey(winreg.HKEY_USERS, rf'{sid}\{CLIPBOARD}') as key:
                    found[name] = winreg.QueryValueEx(key, name)[0]
            except FileNotFoundError:
                found[name] = None
        return found

    def set_clipboard(self, sid, values):
        import winreg
        with winreg.CreateKeyEx(winreg.HKEY_USERS, rf'{sid}\{CLIPBOARD}', 0, winreg.KEY_ALL_ACCESS) as key:
            for name, value in values.items():
                if value is None:
                    with contextlib.suppress(FileNotFoundError):
                        winreg.DeleteValue(key, name)
                else:
                    winreg.SetValueEx(key, name, 0, winreg.REG_DWORD, value)

    SOUND = r'''
            Add-Type -TypeDefinition @'
            using System; using System.Runtime.InteropServices;
            [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
            interface IDevice { int Activate(); int OpenPropertyStore(); int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id); }
            [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
            interface IEnumerator { int EnumAudioEndpoints(); [PreserveSig] int GetDefaultAudioEndpoint(int flow, int role, out IDevice device); }
            [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class Enumerator { }
            public static class Sound { public static string Default(int flow, int role) { IDevice device; string id;
                if (((IEnumerator)new Enumerator()).GetDefaultAudioEndpoint(flow, role, out device) != 0) return "none";
                device.GetId(out id); return id; } }
            [ComImport, Guid("F8679F50-850A-41CF-9C72-430F290290C8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
            interface IPolicy { int M0(); int M1(); int M2(); int M3(); int M4(); int M5(); int M6(); int M7(); int M8(); int M9();
                [PreserveSig] int SetDefaultEndpoint([MarshalAs(UnmanagedType.LPWStr)] string id, int role); }
            [ComImport, Guid("870AF99C-171D-4F9E-AF0D-E63DF40C2BC9")] class Policy { }
            public static class SoundBack { public static int Default(string id, int role) {
                return ((IPolicy)new Policy()).SetDefaultEndpoint(id, role); } }
'@
'''

    def sound(self):
        """The default playback and recording devices, for each of Windows' three roles."""
        return json.loads(du.powershell(self.SOUND + r'''
            ConvertTo-Json -Compress -InputObject @(foreach ($flow in 0, 1) { foreach ($role in 0, 1, 2) {
                "$flow/$role $([Sound]::Default($flow, $role))" } })'''))

    def set_sound(self, line):
        """One line of `sound` again."""
        where, device = line.split(' ', 1)
        code = du.powershell(self.SOUND + f"[SoundBack]::Default('{device}', {where[-1]})").strip()
        if code != '0':
            raise RuntimeError(f'Windows did not take {device} as default sound device: {code}')

    def remote_desktop(self):
        return json.loads(du.powershell(r'''
            $server = 'HKLM:\SYSTEM\CurrentControlSet\Control\Terminal Server'
            ConvertTo-Json -Compress -InputObject ([pscustomobject]@{ service = [string](Get-Service TermService).Status
                start = [string](Get-Service TermService).StartType; refused = (Get-ItemProperty $server).fDenyTSConnections
                nla = (Get-ItemProperty "$server\WinStations\RDP-Tcp").UserAuthentication })'''))

    def state(self, sid):
        """Everything `compare` looks at."""
        return {**du.snapshot(), 'children': self.children(), 'gamepad': self.gamepad(), 'sound': self.sound(),
                'clipboard': self.clipboard(sid), 'remote_desktop': self.remote_desktop(), 'screens': self.screens()}


# The run's own files and tasks.

def read_inf(path):
    data = path.read_bytes()
    return data.decode('utf-16' if data[:2] in (b'\xff\xfe', b'\xfe\xff') else 'utf-8-sig', 'replace')


def write(path, text):
    """Whole or not at all: a script that dies here leaves the older record."""
    half = path.with_name(path.name + '.half')
    with open(half, 'w', encoding='utf-8') as file:
        file.write(text)
        file.flush()
        os.fsync(file.fileno())
    os.replace(half, path)


def load():
    return json.loads(RECORD.read_text(encoding='utf-8')) if RECORD.is_file() else None


NOTING = threading.RLock()


def note(record, **changes):
    """Notes what is about to change, before it does."""
    with NOTING:
        record.update(changes, at=time.time())
        write(RECORD, json.dumps(record, indent=1))


def note_ours(pc, record, programs=None):
    """Notes which open sessions prove to be this run's, and which have been at the screen. Returns the numbers
    of those that prove it now. `programs` is what ran a moment ago, if that was looked at already."""
    console, open_now = pc.console(), pc.sessions()
    with NOTING:
        if console in open_now and console not in record['people']:
            note(record, people=[*record['people'], console])
        now = {number for number in proofs(programs or pc.programs(), record['people']) if number in open_now}
        seen = [[number, open_now[number]] for number in sorted(now)]
        if fresh := [one for one in seen if one not in record['ours']]:
            note(record, ours=[*record['ours'], *fresh])
    return now


def new_sessions(pc, record):
    """(this run's own, not proven to be) of the sessions that nobody was signed in to at the screen. One of
    this run's stays its own after its programs ended, as long as it is the same sign-in and no other Rubylight
    runs in it."""
    now, open_now = note_ours(pc, record), pc.sessions()
    others = {session for _, name, path, session in pc.programs() if name.lower() == 'butterpollo.exe' and not is_ours(path)}
    new = sorted(open_now.keys() - {0, pc.console(), *record['people']})
    ours = [number for number in new if number not in others and
            (number in now or open_now[number] and [number, open_now[number]] in record['ours'])]
    return ours, [number for number in new if number not in ours]


# Rubylight 8.0.2 asks Windows only once whether the child session of its own Work check is gone. When that comes too
# early, this note stays and the host counts as busy until it restarts, with nobody at it.
LEFT_NOTE = {'version': 2, 'pending': [{'owner': 'rubylight.windows.child.v1', 'generation': 1, 'step': 'desktop',
                                        'resource': 'supervised-child', 'previous': False, 'desired': True}]}
LEFT_FOR = 3600
APP_STARTS = re.compile(r'(?:Moonlight|WebRTC) session launched|starting the deferred application|Co-op helper: session|is the running app')


def installed_host():
    """What the installed host says of itself, the note it left and when, and its last line on an app. Only read."""
    from e2e_host import INSTALLED_LOG
    import requests, xml.etree.ElementTree as ET
    with requests.Session() as plain:
        plain.trust_env = False
        try:
            info = ET.fromstring(plain.get('http://127.0.0.1:47989/serverinfo', timeout=3).text)
        except requests.ConnectionError:  # Stopped, which `installed_idle` calls idle too.
            info = ET.Element('stopped')
    names = ('RustHostVersion', 'state', 'currentgame', 'RustHostSessionCount', 'RustHostPendingSessionCount', 'RustHostApplicationActive')
    path, last = INSTALLED_LOG.parents[1] / 'workstation-recovery-v2.json', None
    for line in INSTALLED_LOG.read_text(errors='replace').splitlines():
        if APP_STARTS.search(line):
            last = 'started'
        elif 'stopping the application' in line:
            last = 'stopped'
    return {**{name: info.findtext(name) for name in names}, 'last_app': last,
            'note': path.read_text() if path.exists() else None, 'note_time': path.stat().st_mtime if path.exists() else None}


def only_left_note(host, child, ours, now):
    """Why the installed host may be in use after all. None: it only waits for a child session that is long gone."""
    said = tuple(host[name] for name in ('state', 'currentgame', 'RustHostSessionCount', 'RustHostPendingSessionCount', 'RustHostApplicationActive'))
    if said != ('SUNSHINE_SERVER_FREE', '0', '0', '0', '1'):
        return 'it does not say that it is free'
    try:
        if json.loads(host['note'] or 'null') != LEFT_NOTE:
            return 'no note of exactly one Work check is there'
    except ValueError:
        return 'its note cannot be read'
    if now - host['note_time'] < LEFT_FOR:
        return 'its note is less than an hour old'
    if child is not None and child not in ours:
        return 'a child session is open'
    if host['last_app'] != 'stopped':
        return 'its log does not end with a stopped app'
    return None


def installed_free(pc, record):
    """The installed host is idle, or busy only with that note, and Steam runs nothing. Anything else is raised."""
    from e2e_host import installed_idle
    if game := pc.steam_game(record['sid']):
        raise AssertionError(f'Steam runs the game {game}')
    try:
        installed_idle()
    except AssertionError as busy:
        if str(busy) != 'the installed host runs an app':
            raise
        ours = new_sessions(pc, record)[0] if record.get('people') else []
        if why := only_left_note(installed_host(), pc.child(), ours, time.time()):
            raise AssertionError(f'{busy}: {why}') from busy


def not_proven(numbers):
    return (f'Windows session {", ".join(map(str, numbers))} does not prove to be this run\'s. It is left alone: '
            'a person has to look at what is open in it.')


@contextlib.contextmanager
def alone():
    """One script of this run at a time. Windows lets go when its process ends, however it ends."""
    kernel = ctypes.WinDLL('kernel32', use_last_error=True)
    kernel.CreateMutexW.restype = ctypes.c_void_p
    handle = ctypes.c_void_p(kernel.CreateMutexW(None, False, 'Global\\RubylightWorkRun'))
    # 0 and 0x80 (its last owner died) both mean that it is ours.
    if not handle.value or kernel.WaitForSingleObject(handle, 0) not in (0, 0x80):
        yield False
        return
    try:
        yield True
    finally:
        kernel.ReleaseMutex(handle)
        kernel.CloseHandle(handle)


def make_folder():
    """A folder only administrators and SYSTEM can change: SYSTEM runs what is in it."""
    FOLDER.mkdir()
    du.run(['icacls', str(FOLDER), '/inheritance:r', '/grant:r', '*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F', '*S-1-5-32-545:(OI)(CI)RX'])
    du.run(['icacls', str(FOLDER), '/setowner', '*S-1-5-32-544'])
    here = pathlib.Path(__file__).parent
    for name in ('workstation_run.py', 'driver_update.py', 'gpu_hang.py', 'e2e_result.py'):
        shutil.copy2(here / name, FOLDER / name)


def system_task(name, arguments, *when):
    line = subprocess.list2cmdline([sys.executable, str(FOLDER / 'workstation_run.py'), *map(str, arguments)])
    du.run(['schtasks', '/create', '/f', '/tn', name, '/ru', 'SYSTEM', '/rl', 'HIGHEST', '/tr', line, *when])


def remove_task(name):
    du.run(['schtasks', '/end', '/tn', name], ok=None)
    du.run(['schtasks', '/delete', '/f', '/tn', name], ok=None)
    if du.run(['schtasks', '/query', '/tn', name], ok=None).returncode == 0:
        raise RuntimeError(f'the scheduled task {name} is still there')


def host_as_system(command):
    """In the task, as SYSTEM in session 0: starts the host in the session at the screen and waits for it."""
    from ctypes import wintypes
    advapi, kernel = ctypes.WinDLL('advapi32', use_last_error=True), ctypes.WinDLL('kernel32', use_last_error=True)

    class Startup(ctypes.Structure):
        _fields_ = [('cb', wintypes.DWORD), ('reserved', wintypes.LPWSTR), ('desktop', wintypes.LPWSTR), ('title', wintypes.LPWSTR),
                    ('numbers', wintypes.DWORD * 8), ('show', wintypes.WORD), ('more', wintypes.WORD), ('bytes', ctypes.c_void_p),
                    ('stdin', wintypes.HANDLE), ('stdout', wintypes.HANDLE), ('stderr', wintypes.HANDLE)]

    class Started(ctypes.Structure):
        _fields_ = [('process', wintypes.HANDLE), ('thread', wintypes.HANDLE), ('pid', wintypes.DWORD), ('tid', wintypes.DWORD)]

    def must(done):
        if not done:
            raise ctypes.WinError(ctypes.get_last_error())
    kernel.GetCurrentProcess.restype = wintypes.HANDLE
    kernel.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    own, token = wintypes.HANDLE(), wintypes.HANDLE()
    must(advapi.OpenProcessToken(wintypes.HANDLE(kernel.GetCurrentProcess()), 0xf01ff, ctypes.byref(own)))
    must(advapi.DuplicateTokenEx(own, 0x02000000, None, 2, 1, ctypes.byref(token)))
    session = wintypes.DWORD(kernel.WTSGetActiveConsoleSessionId())
    must(advapi.SetTokenInformation(token, 12, ctypes.byref(session), 4))
    startup, started = Startup(cb=ctypes.sizeof(Startup), desktop='winsta0\\default'), Started()
    must(advapi.CreateProcessAsUserW(token, None, ctypes.create_unicode_buffer(subprocess.list2cmdline(command)), None, None, False,
                                     0x08000000, None, str(pathlib.Path(command[0]).parent), ctypes.byref(startup), ctypes.byref(started)))
    write(FOLDER / 'host.pid', str(started.pid))
    kernel.WaitForSingleObject(started.process, 0xffffffff)
    code = wintypes.DWORD()
    must(kernel.GetExitCodeProcess(wintypes.HANDLE(started.process), ctypes.byref(code)))
    write(FOLDER / 'host.code', str(code.value))
    return 0


# Preparing and cleaning up.

def record_pc(pc, package, work=True):
    """Everything as it is now, before the first change. Without `work` also on a PC that Work can't run on."""
    if RECORD.is_file():
        raise Refused(f'{RECORD} is from an earlier run. Run `workstation_run.py clean` first.')
    if (child := pc.child()) is not None:
        raise Refused(f'Windows session {child} is a child session that is not ours.')
    if not (sid := pc.owner()):
        raise Refused('Nobody is signed in at the PC itself.')
    if GAMES.exists():
        raise Refused(f'{GAMES} is there already. This run did not make it; look at it and take it away.')
    state = pc.state(sid)
    staged = driver_version(read_inf(package / 'drivers' / 'rubylight-gamepad' / 'rubylight_vgamepad.inf'))
    if state['gamepad'] and state['gamepad']['version'] == staged:
        raise Refused(f'The installed gamepad driver is {staged} too, so the two could not be told apart.')
    if work and (why := obstacles(state)):
        raise Refused(f'Work can\'t run here: {"; ".join(why)}. This run changes no Remote Desktop setting.')
    make_folder()
    try:
        backup = FOLDER / 'installed-gamepad-driver'
        if gamepad := state['gamepad']:
            backup.mkdir()
            du.run(['pnputil', '/export-driver', gamepad['inf'], str(backup)])
            if not list(backup.rglob('rubylight_vgamepad.dll')):
                raise Refused(f'The copy of {gamepad["inf"]} has no driver in it.')
        write(FOLDER / 'RESTORE.txt', restore_text(gamepad, backup))
        record = dict(phase='preparing', sid=sid, before=state, pad_packages=pc.pad_packages(), package=str(package),
                      boot=boot(), people=sorted(pc.sessions()), ours=[])
        note(record)
        # Whether SYSTEM can start the clean-up at all. It finds this script at work and does nothing.
        if code := du.as_system([sys.executable, FOLDER / 'workstation_run.py', 'clean', '--if-due'], 60):
            raise Refused(f'The clean-up can\'t start as SYSTEM (exit code {code}).')
        system_task(CLEAN_TASK, ['clean', '--if-due'], '/sc', 'minute', '/mo', '5')
    except BaseException:
        shutil.rmtree(FOLDER)
        raise
    return record


def prepare(pc, args):
    # First of all: without Work there is nothing to record.
    if why := no_work(pc.edition()):
        raise Refused(why)
    if pc.session() != pc.console():
        raise Refused(ELSEWHERE)
    record = record_pc(pc, args.package)
    if not record['before']['children']:
        pc.set_children(True)
        print('Child sessions are on. Save your work, sign out of Windows and sign in again with your PASSWORD,\n'
              'not a PIN, face or fingerprint. Then start `workstation_run.py run`.')
    else:
        print('Child sessions were on already. If you signed in with a PIN, face or fingerprint, sign out and in\n'
              'again with your PASSWORD. Then start `workstation_run.py run`.')
    note(record, phase='prepared')
    print(f'If nobody comes back within {FORGOTTEN // 3600} hours, the PC is put back by itself.\n{FOLDER / "RESTORE.txt"}')
    return 0


def stage_driver(record, package, switch):
    """The test driver into Windows' driver store, signed with a certificate of this run. With `switch` the
    installed gamepad device takes it too."""
    source, work = package / 'drivers' / 'rubylight-gamepad', FOLDER / 'test-driver'
    work.mkdir()
    for name in ('inf', 'dll', 'cat'):
        shutil.copy2(source / f'rubylight_vgamepad.{name}', work)
    note(record, driver=True, switched=switch)
    if switch:
        print(f'{time.strftime("%H:%M:%S")} the installed gamepad device takes the test driver', flush=True)
    status = du.powershell(rf'''
        $catalog = '{work}\rubylight_vgamepad.cat'
        if ((Get-AuthenticodeSignature -LiteralPath $catalog).Status -eq 'Valid') {{ return 'signed already' }}
        $signer = New-SelfSignedCertificate -Type CodeSigningCert -Subject '{SUBJECT}' -CertStoreLocation Cert:\LocalMachine\My `
            -KeyExportPolicy NonExportable -KeyAlgorithm RSA -KeyLength 2048 -HashAlgorithm SHA256 -NotAfter (Get-Date).AddDays(7)
        try {{
            Set-AuthenticodeSignature -LiteralPath $catalog -Certificate $signer -HashAlgorithm SHA256 | Out-Null
            $public = [Security.Cryptography.X509Certificates.X509Certificate2]::new($signer.RawData)
            foreach ($name in 'Root', 'TrustedPublisher') {{
                $store = [Security.Cryptography.X509Certificates.X509Store]::new($name, 'LocalMachine')
                $store.Open('ReadWrite'); $store.Add($public); $store.Close() }}
        }} finally {{ Remove-Item "Cert:\LocalMachine\My\$($signer.Thumbprint)" -DeleteKey }}
        [string](Get-AuthenticodeSignature -LiteralPath $catalog).Status''').strip()
    if status not in ('Valid', 'signed already'):
        raise RuntimeError(f'the test driver\'s catalog is {status}')
    # 259: the package is there and no device needed it.
    done = du.run(['pnputil', '/add-driver', str(work / 'rubylight_vgamepad.inf'), *(['/install'] if switch else [])], ok=(0, 259, 3010))
    if done.returncode == 3010:
        raise RuntimeError('Windows wants a restart for the test driver; this run does not restart the PC')


def staged_inf():
    return read_inf(FOLDER / 'test-driver' / 'rubylight_vgamepad.inf')


def test_packages(pc, record):
    """This run's packages in the driver store: new ones with the very INF that was staged. Another new one came
    with the copy of the installed driver, or with an update of the installed Rubylight."""
    staged = staged_inf()
    return [name for name in pc.pad_packages() if name not in record['pad_packages'] and pc.inf(name) == staged]


def driver_out(pc, record):
    """The test driver out again, and the installed device back on its own package."""
    if not record.get('driver'):
        return  # Never staged. The pads in Windows then belong to the installed Rubylight.
    for instance in json.loads(du.powershell(r'''
            ConvertTo-Json -Compress -InputObject @(Get-PnpDevice -ErrorAction SilentlyContinue |
                Where-Object InstanceId -Like 'SWD\RubylightXInput\*' | ForEach-Object InstanceId)''')):
        du.run(['pnputil', '/remove-device', instance], ok=None)
    for name in test_packages(pc, record):
        du.run(['pnputil', '/delete-driver', name, '/uninstall', '/force'], ok=(0, 3010))
    before = record['before']['gamepad']
    same = lambda: before == pc.gamepad()
    if before and not same():
        now = pc.gamepad()
        if now and now['version'] not in (before['version'], driver_version(staged_inf())):
            raise RuntimeError(f'the installed gamepad device has driver {now["version"]}, which is neither the old one nor '
                               'this run\'s. Was the installed Rubylight updated meanwhile? It is left alone.')
        if not now or now['inf'] != before['inf']:
            du.run(['pnputil', '/add-driver', str(FOLDER / 'installed-gamepad-driver' / '*.inf'), '/subdirs', '/install'], ok=(0, 259, 3010))
        du.run(['pnputil', '/restart-device', before['instance']], ok=None)
        # The number of the package may be new if the copy had to come back; the driver has to be the same.
        du.wait_until('the installed gamepad driver', lambda: (now := pc.gamepad()) and
                      (now['version'], now['status']) == (before['version'], before['status']), 30)
    if left := test_packages(pc, record):
        raise RuntimeError(f'still in the driver store: {left}')


def certificate_out(pc, record):
    left = du.powershell(rf'''
        # In every store: Windows may put a copy of a new certificate into others by itself.
        $ours = {{ Get-ChildItem Cert:\LocalMachine -Recurse -ErrorAction SilentlyContinue | Where-Object {{ -not $_.PSIsContainer -and $_.Subject -eq '{SUBJECT}' }} }}
        foreach ($one in @(& $ours)) {{
            $path = $one.PSPath -replace '^.*::', 'Cert:\'
            if ($one.HasPrivateKey) {{ Remove-Item $path -DeleteKey -ErrorAction SilentlyContinue }}
            else {{ Remove-Item $path -ErrorAction SilentlyContinue }} }}
        @(& $ours).Count''').strip()
    if left != '0':
        raise RuntimeError(f'{left} test certificates are still trusted')


def hosts(pc):
    """The process numbers of the isolated host and its helpers. By their path: the installed host has the same name."""
    return {pid for pid, name, path, _ in pc.programs() if name.lower() == 'butterpollo.exe' and is_ours(path)}


def host_out(pc, record):
    ended = hosts(pc)
    with contextlib.suppress(OSError, ValueError):
        ended.add(int((FOLDER / 'host.pid').read_text()))
    remove_task(HOST_TASK)
    du.powershell(f'''Get-CimInstance Win32_Process -Filter "Name='butterpollo.exe'" | Where-Object ExecutablePath -eq '{FOLDER / 'host' / 'butterpollo.exe'}' |
        ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}''')
    # One that is ending may not tell its path any more.
    left = lambda: any(is_ours(path) or path is None and pid in ended for pid, name, path, _ in pc.programs() if name.lower() == 'butterpollo.exe')
    du.wait_until('the end of the isolated host', lambda: not left(), HOST_ENDS)


def child_known(pc, record):
    """While the host still runs: which session is its own. Its end takes the proof along, and a script that died
    may have asked for a session that Windows shows only now."""
    with contextlib.suppress(TimeoutError):
        du.wait_until('a session of the run\'s own', lambda: note_ours(pc, record) or not hosts(pc), PENDING)


def child_out(pc, record):
    """Signs the run's own child session off, and nobody else's. In it are the run's programs and what the account
    starts with every sign-in."""
    # One that the end of the host takes along needs no proof any more.
    with contextlib.suppress(TimeoutError):
        du.wait_until('the end of a session', lambda: not new_sessions(pc, record)[1], 15)
    ours, others = new_sessions(pc, record)
    for number in ours:
        pc.sign_off(number)
        try:
            du.wait_until(f'Windows session {number}', lambda: number not in pc.sessions(), 45)
        except TimeoutError as error:
            raise RuntimeError(f'child session {number} does not end. Do not restart the PC; tell the lead.') from error
    if others:
        raise RuntimeError(not_proven(others))


def children_back(pc, record):
    if not record['before']['children'] and (left := sorted(sum(new_sessions(pc, record), []))):
        raise RuntimeError(f'left on while Windows session {", ".join(map(str, left))} is open')
    pc.set_children(record['before']['children'])


def games_out(pc, record):
    if record.get('games') and GAMES.exists():
        shutil.rmtree(GAMES)


def clipboard_back(pc, record):
    if pc.clipboard(record['sid']) != record['before']['clipboard']:
        pc.set_clipboard(record['sid'], record['before']['clipboard'])


def sound_back(pc, record):
    now = pc.sound()
    for line in record['before']['sound']:
        if line not in now and not line.endswith(' none'):
            pc.set_sound(line)


# In this order. The driver goes back even if a child session is stuck: every ordinary stream of the
# installed Rubylight depends on it.
CLEANING = (('it is known which child session is the run\'s own', child_known),
            ('the isolated host is gone', host_out), ('its child session is gone', child_out), ('the test game is gone', games_out),
            ('the test driver is out and the installed one back', driver_out), ('the test certificate is out', certificate_out),
            ('child sessions are as before', children_back), ('the clipboard settings are as before', clipboard_back),
            ('the default sound devices are as before', sound_back))


def clean(pc, record, check=None):
    """Puts everything back and compares. True if the PC is as it was. Can run again at any time.
    While nobody is signed in the person's own settings can't be read: the task comes back for them."""
    say = check or (lambda name, passed, detail='': print('ok  ' if passed else 'FAIL', name, detail, flush=True))
    if restarted(record.get('boot'), boot()):
        # None of its sessions is left, and the numbers are other sessions' now. If only the clock was set, one of
        # its own is still there, with its sign-in time.
        record.update(people=sorted(number for number, at in pc.sessions().items() if not at or [number, at] not in record['ours']))
    note(record, phase='cleaning')
    whole, here = True, pc.signed_in(record['sid'])
    for name, back in CLEANING:
        if back is clipboard_back and not here:
            continue
        try:
            back(pc, record)
            say(name, True)
        except Exception as error:
            whole = say(name, False, f'{type(error).__name__}: {error}') and False
    if not here:
        print('Nobody is signed in. The clipboard settings and the comparison follow after the sign-in.', flush=True)
        return False
    try:
        left = [f'Windows session {number}' for number in sum(new_sessions(pc, record), [])]
        wrong, others = compare({**record['before'], 'sessions': []}, {**pc.state(record['sid']), 'sessions': left})
        write(FOLDER / 'comparison.json', json.dumps(dict(must_not_be=wrong, windows_own=others), indent=1))
        say('the PC is as recorded', not wrong, json.dumps(wrong) if wrong else '')
        if others:
            print('also changed, not by this run as far as it knows:', json.dumps(others, indent=1), flush=True)
        whole = whole and not wrong
    except Exception as error:
        whole = say('the PC is as recorded', False, f'{type(error).__name__}: {error}') and False
    if not whole:
        note(record, phase='stuck')
        print(f'NOT CLEAN. Do not restart the PC. {FOLDER} stays, with RESTORE.txt and comparison.json; `clean` can run again.', flush=True)
        # The log first, and the task is only deleted, never ended: it may be this very task that runs.
        keep_log()
        delete_clean_task()
        return False
    note(record, phase='closed')
    return True


def keep_log():
    """What the clean-up task wrote, where a person looks: the folder goes when all is well."""
    with contextlib.suppress(FileNotFoundError):
        shutil.copy2(FOLDER / 'clean.log', CLEANED)


def delete_clean_task():
    du.run(['schtasks', '/delete', '/f', '/tn', CLEAN_TASK], ok=None)


def forget():
    """After a clean comparison. The evidence is copied out before."""
    # The record and this script last: with them the clean-up task can come back for what is still in use.
    for path in FOLDER.iterdir():
        if path.is_dir():
            shutil.rmtree(path)
    shutil.rmtree(FOLDER)
    # Last: it may be this very task that runs.
    delete_clean_task()


def boot():
    """When Windows started, in seconds. See `restarted`."""
    kernel = ctypes.WinDLL('kernel32')
    kernel.GetTickCount64.restype = ctypes.c_ulonglong
    return time.time() - kernel.GetTickCount64() / 1000


# The steps.

class NotRun(Exception):
    """This step can say nothing here, and why."""


class Run:
    until = None  # When `--minutes` are over.

    def __init__(self, pc, record, args, report, monitor='', password=None):
        self.pc, self.record, self.args, self.report, self.monitor = pc, record, args, report, monitor
        self.package, self.tools, self.folder = FOLDER / 'host', args.tools, report.folder
        self.profile = FOLDER / 'profile'
        self.games = GAMES
        # The host runs as SYSTEM: a password from this file would let any program on the PC start others through it.
        self.password = password or secrets.token_urlsafe(24)
        self.console_session, self.console, self.device, self.owned = pc.console(), None, None, []
        self.guard, self.hang, self.expired, self.over = None, None, threading.Event(), threading.Event()
        self.settings, self.saved = {}, None

    # Time and processes.

    def spawn(self, command, name, **options):
        with open(self.folder / name, 'w') as out:
            process = subprocess.Popen([str(part) for part in command], stdout=out, stderr=subprocess.STDOUT,
                                       creationflags=subprocess.CREATE_NO_WINDOW, **options)
        self.owned.append(process)
        return process

    def expire(self):
        """The step's time is up: end what it waits for, so that it ends too."""
        self.expired.set()
        if self.until and time.monotonic() >= self.until - 1:
            # Nothing hangs, the run is just over: the host ends its game itself, as when a service stops.
            with contextlib.suppress(Exception):
                self.stop_host(20)
        for process in self.owned:
            with contextlib.suppress(OSError):
                process.kill()
        with contextlib.suppress(Exception):
            if pid := self.host_pid():
                self.pc.kill(pid)

    def step(self, name, limit, action, needed=False):
        """One step with its time limit. If a `needed` one fails, `du.Stop` ends the run."""
        if self.hang:
            self.report.not_tested(name, 'an AMD video-engine hang ended the run')
            return
        if self.until:
            left = self.until - time.monotonic()
            if left < TOO_SHORT:
                self.report.not_tested(name, 'the minutes for this run were over')
                return
            limit = min(limit, left)
        self.expired.clear()
        timer = threading.Timer(limit, self.expire)
        timer.start()
        try:
            with self.report.step(name, needed):
                try:
                    action()
                except NotRun as why:
                    self.report.not_tested(name, str(why))
                if self.expired.is_set():
                    raise TimeoutError(f'not done within {limit:.0f} s')
        finally:
            timer.cancel()
            with contextlib.suppress(Exception):
                note_ours(self.pc, self.record)
            self.look_for_hang()
        if self.hang:
            self.report.check('no AMD video-engine hang', False, self.hang)

    def look_for_hang(self):
        """Noted at once, so that the clean-up knows of it also if this script dies."""
        if not self.hang and self.guard and (found := self.guard.check()):
            self.hang = found
            note(self.record, hang=found)
        return self.hang

    def watch_child(self):
        """So that the clean-up knows the run's own child session also if this script dies."""
        while not self.over.wait(.5):
            with contextlib.suppress(Exception):
                note_ours(self.pc, self.record)

    def undisturbed(self):
        """Before every step: the run must not get into the way of somebody who came meanwhile."""
        with contextlib.suppress(TimeoutError):
            du.wait_until('the end of a session', lambda: not new_sessions(self.pc, self.record)[1], 30)
        try:
            installed_free(self.pc, self.record)
        except Exception as busy:  # No answer is no "idle" either.
            self.report.check('the installed Rubylight is idle', False, f'{type(busy).__name__}: {busy}')
            raise du.Stop('somebody uses the installed Rubylight') from busy
        if others := new_sessions(self.pc, self.record)[1]:
            self.report.check('no Windows session of somebody else is open', False, not_proven(others))
            raise du.Stop('a Windows session that is not this run\'s')

    # The host.

    def host_pid(self):
        path = FOLDER / 'host.pid'
        return int(path.read_text()) if path.is_file() and not (FOLDER / 'host.code').is_file() else None

    def start_host(self):
        for name in ('host.pid', 'host.code'):
            (FOLDER / name).unlink(missing_ok=True)
        du.run(['schtasks', '/run', '/tn', HOST_TASK])
        du.wait_until('the isolated host', lambda: (FOLDER / 'host.code').is_file() or du.host_version(HTTP), 60)
        if not self.host_pid():
            raise RuntimeError('the isolated host ended right away')
        self.console = du.Console('test', self.password)

    def stop_host(self, within=25):
        """Asks it to stop, as the service does, and returns how long it took."""
        started = time.monotonic()
        self.console.post('/api/quit', {})
        du.wait_until('the host\'s own end', lambda: not self.host_pid(), within)
        return time.monotonic() - started

    def kill_host(self):
        self.pc.kill(self.host_pid())
        du.wait_until('the end of the killed host', lambda: not self.host_pid(), 15)

    # Work's setup.

    def setup(self):
        """Saves Work's setup, which starts its check. Returns at once."""
        revision = self.console.get('/api/workstations').get('provisioning_revision')
        applications = [dict(id=1, name='Notepad', path=str(pathlib.Path(os.environ['SystemRoot']) / 'System32' / 'notepad.exe'))]
        provisioning = {**dict(enabled=True, port=WORK_PORT, playback=False, microphone=False, applications=applications), **self.settings}
        self.saved = self.settings
        self.console.post('/api/workstations', dict(action='save_setup', expected_revision=revision, provisioning=provisioning))

    def readiness(self):
        answer = self.console.get('/api/workstations')
        return answer.get('setup_state'), answer.get('setup_message')

    def checked(self, within=150):
        """Work's state once its check is over."""
        du.wait_until('Work\'s own check', lambda: self.readiness()[0] != 'checking', within)
        return self.readiness()

    def child_comes(self, within=60):
        return du.wait_until('the child session', self.pc.child, within, .05)

    def child_goes(self, within=45):
        du.wait_until('the end of the child session', lambda: self.pc.child() is None, within, .1)

    def worker_comes(self):
        """The isolated host's own program inside the child session. Never the installed host's."""
        def found():
            child, programs = self.pc.child(), self.pc.programs()
            worker = next((pid for pid, name, path, session in programs
                           if child and session == child and name.lower() == 'butterpollo.exe' and is_ours(path)), None)
            # On record before anything else happens: a step may end the host next, and the worker goes with it.
            return worker if worker and child in note_ours(self.pc, self.record, programs) else None
        return du.wait_until('the worker in the child session', found, 60, .1)

    def ready(self):
        """Work checked and ready, as the next step needs it."""
        if not self.host_pid():
            self.start_host()
        if self.readiness()[0] != 'ready' or self.saved != self.settings:
            self.setup()
            state, message = self.checked()
            if state != 'ready':
                raise RuntimeError(f'Work is {state}: {message}')

    # Games.

    def needs_games(self):
        if not self.record.get('switched') and not self.record.get('pad_installed'):
            raise NotRun('the installed gamepad driver has no private pad, and it was not to be switched')
        self.settings = dict(GAMES_ON)
        if not self.device:
            self.device = self.pair()

    def turn_on_games(self):
        """As a person does it in the console, which locks a device's switch until the host says that games can start."""
        if not self.host_pid():
            self.start_host()
        self.needs_games()
        uuid = next(key for key, client in self.console.devices().items() if client['name'] == 'Isolated run')
        config = self.console.get('/api/config')
        answers = 'background_start' in config
        if not answers:
            self.report.not_tested('the console\'s switch for background games', 'this package\'s host does not say yet whether it opens')
        if config['background_mode'] != 'workstation' and not answers:
            self.console.post('/api/config', dict(background_mode='workstation'))
        elif config['background_mode'] != 'workstation':
            start = config['background_start']
            # A copy that an earlier Rubylight put on this PC would run, and rightly open it.
            self.report.check('without a co-op helper its mode keeps the switch locked', start['open'] or start['closed'] == 'no_helper', start)
            self.console.post('/api/config', dict(background_mode='workstation'))
        self.ready()
        start = self.console.get('/api/config').get('background_start')
        if start and not start['open']:
            raise RuntimeError(f'the console keeps Stream in the background locked: {start["reason"]}')
        if not self.console.devices()[uuid].get('background_stream'):
            self.console.post('/api/clients/update', dict(uuid=uuid, background_stream=True))
            saved = self.console.devices()[uuid].get('background_stream')
            self.report.check('the console\'s own settings turn background games on', saved is True, saved)

    def pair(self, name='Isolated run', **settings):
        folder = self.folder / name.replace(' ', '-')
        folder.mkdir()
        device = du.Device(folder)
        device.pair(self.console, name)
        uuid = next(key for key, client in self.console.devices().items() if client['name'] == name)
        self.console.post('/api/clients/update', dict(uuid=uuid, perm=0x071f1f00, **settings))
        return device

    def app(self, device, title):
        import xml.etree.ElementTree as ET
        listed = ET.fromstring(device.session.get(f'https://127.0.0.1:{du.HTTPS}/applist', timeout=20).text)
        return next(app.findtext('ID') for app in listed.findall('App') if app.findtext('AppTitle').endswith(title))

    def launch(self, device, title='Rubylight game probe', mode='1280x720x60'):
        """(session URL, None) or (None, why not)."""
        import xml.etree.ElementTree as ET
        # An `rl` option marks Nightjar, whose format alone a background game speaks.
        answer = ET.fromstring(device.session.get(f'https://127.0.0.1:{du.HTTPS}/launch', timeout=120, params={
            'appid': self.app(device, title), 'mode': mode, 'rikey': bytes(range(16)).hex(), 'rikeyid': '123', 'corever': '1',
            'rlIsolatedRun': '1'}).text)
        if answer.attrib.get('status_code') != '200':
            return None, answer.attrib.get('status_message')
        return answer.findtext('sessionUrl0'), None

    def play(self, url, seconds, name):
        """Nightjar's own receiver without a window, with a controller in its hands."""
        return self.spawn([self.tools / 'nightjar-cli.exe', url, 'h264', 1280, 720, 60, seconds, 15000, 2], name,
                          cwd=self.folder, env={**os.environ, 'NIGHTJAR_CLI_PAD': '1', 'PATH': f'{self.tools};{os.environ["PATH"]}'})

    def cancel(self, device):
        device.session.get(f'https://127.0.0.1:{du.HTTPS}/cancel', timeout=60)

    def game(self):
        """The running game's process, None without one."""
        return next((pid for pid, name, path, session in self.pc.programs()
                     if name.lower() == 'game_probe.exe' and is_ours(path) and session != self.console_session), None)

    def game_report(self):
        reports = [path for path in self.games.glob('seen-*.jsonl') if path.name != f'seen-{self.console_session}.jsonl']
        newest = max(reports, key=lambda path: path.stat().st_mtime, default=None)
        return lines_of(newest.read_text(encoding='utf-8')) if newest else []

    def reaches_clipboard(self):
        """What was not refused, asked while the game's stream runs."""
        ask, url = self.device.session.request, f'https://127.0.0.1:{du.HTTPS}/actions/clipboard'
        answers = {method: ask(method, url, params={'type': 'text'}, data='from the isolated run' if method == 'POST' else None, timeout=20).status_code
                   for method in ('GET', 'POST')}
        return [f'{method} answered {code}' for method, code in answers.items() if code != 403]

    def game_running(self, seconds, name):
        """A running game with its stream. Returns the receiver and how long the start took."""
        self.turn_on_games()
        started = time.monotonic()
        url, why = self.launch(self.device)
        if why:
            raise RuntimeError(f'the game was refused: {why}')
        took = time.monotonic() - started
        if not self.game():
            raise RuntimeError('the host says the game runs, but it does not')
        return self.play(url, seconds, name), took

    def game_ends(self, within=60):
        du.wait_until('the end of the game', lambda: not self.game(), within)
        self.child_goes()

    def check(self, name, wrong):
        self.report.check(name, not wrong, wrong)

    # One function for each step of the list below.

    def installed_untouched(self):
        now, before = self.pc.gamepad(), self.record['before']['gamepad']
        if not self.record.get('switched'):
            self.report.check('the installed gamepad device keeps its driver', now == before, '' if now == before else f'was {before}, is {now}')

    def driver(self):
        stage_driver(self.record, self.args.package, self.args.switch_installed_driver)
        self.report.check('the test driver is in the driver store', bool(test_packages(self.pc, self.record)) or
                          bool(self.record['pad_packages']), test_packages(self.pc, self.record))
        self.installed_untouched()

    def pads(self):
        """The driver's own tests, which make their pads themselves and don't ask the installed device."""
        for test in ('four_pads_reach_games_through_every_xinput_library', 'a_private_pad_is_read_in_its_own_session_only'):
            done = du.run([str(self.tools / 'driver_tests.exe'), f'input::xinput_pad::driver_tests::{test}', '--exact', '--ignored', '--nocapture'],
                          150, None, env={**os.environ, 'PATH': f'{self.tools};{os.environ["PATH"]}'})
            (self.folder / f'{test}.log').write_text(done.stdout + done.stderr, encoding='utf-8')
            self.report.check(test.replace('_', ' '), done.returncode == 0 and '1 passed' in done.stdout, (done.stdout + done.stderr)[-600:] if done.returncode else '')
        self.installed_untouched()

    def work_check(self):
        self.start_host()
        self.guard = Guard(self.profile / 'logs' / 'butterpollo.log')
        self.setup()
        child = self.child_comes()
        self.report.check('the child session is another than the PC\'s own', child != self.console_session, f'{child}')
        state, message = self.checked()
        self.report.check('Work\'s own start check passes', state == 'ready', message)
        self.child_goes()

    def hung_worker(self):
        self.setup()
        self.pc.suspend(self.worker_comes())
        state, message = self.checked()
        self.report.check('Work gives up on a worker that hangs', state == 'blocked', f'{state}: {message}')
        self.child_goes()
        self.ready()

    def stop_half_way(self):
        self.setup()
        self.child_comes()
        took = self.stop_host()
        self.report.check('the host stops within 20 s while a child session comes up', took < 20, f'{took:.1f} s')
        self.child_goes()
        self.start_host()
        self.ready()

    def killed_host(self):
        self.setup()
        child = self.child_comes()
        self.worker_comes()
        self.kill_host()
        time.sleep(5)
        left = child in self.pc.sessions()
        print(f'after the host was killed, child session {child} {"is still there" if left else "ended by itself"}')
        self.start_host()
        state, message = self.checked()
        if left and child in self.pc.sessions():
            self.report.check('the next start opens nothing beside the session that was left', state != 'ready', f'{state}: {message}')
            child_out(self.pc, self.record)
        self.ready()

    def game_start(self):
        watch = self.spawn([self.games / 'console_watch.exe', 'watch', 45, self.folder / 'console.jsonl'], 'console-watch.log')
        time.sleep(4)
        quiet = not judge_console(lines_of((self.folder / 'console.jsonl').read_text()) + [{'event': 'end'}])
        client, took = self.game_running(20, 'game-start.log')
        self.report.check('the game starts', True, f'{took:.1f} s until the device may connect')
        self.check('the device can\'t reach the PC\'s clipboard', self.reaches_clipboard())
        code = client.wait(60)
        self.check('picture, sound and rumble at the device', judge_client((self.folder / 'game-start.log').read_text()) + ([f'exit code {code}'] if code else []))
        self.check('only the device\'s controller in the game', judge_game(self.game_report(), self.console_session))
        watch.wait(60)
        name = 'nothing of the game at the PC'
        if quiet:
            self.check(name, judge_console(lines_of((self.folder / 'console.jsonl').read_text())))
        else:
            self.report.not_tested(name, 'the PC was not quiet, or had a controller, before the game started')

    def game_return(self):
        before = self.game()
        if not before:
            raise NotRun('no game is running from the step before')
        client, took = self.game_running(8, 'game-return.log')
        self.report.check('the device returns to the same game', self.game() == before, f'{took:.1f} s')
        client.wait(45)
        self.cancel(self.device)
        self.game_ends()
        client, _ = self.game_running(30, 'game-console-end.log')
        time.sleep(5)
        self.console.post('/api/workstations', dict(action='stop_background_game'))
        client.wait(60)
        self.game_ends()
        self.report.check('quit from the device and End game in the console close it', True)
        state, message = self.checked(60)
        self.report.check('Work is ready again after the games', state == 'ready', message)

    def game_lost(self):
        client, _ = self.game_running(60, 'game-killed.log')
        time.sleep(5)
        self.pc.kill(self.game())
        client.wait(45)
        self.game_ends()
        self.report.check('a game that ends takes its session along', True)
        for name, hurt in (('killed', self.pc.kill), ('hung', self.pc.suspend)):
            client, _ = self.game_running(90, f'game-worker-{name}.log')
            time.sleep(5)
            hurt(self.worker_comes())
            client.wait(75)
            # The host gives a worker that hangs its time, then ends it.
            self.game_ends(90)
            self.report.check(f'a {name} worker ends the game', True)

    def game_host_killed(self):
        client, _ = self.game_running(60, 'game-host-killed.log')
        time.sleep(5)
        child = self.pc.child()
        self.kill_host()
        client.wait(45)
        self.start_host()
        state, message = self.checked()
        if child in self.pc.sessions():
            self.report.check('the next start names the game that was left', state == 'blocked' and 'background game from before' in (message or ''), f'{state}: {message}')
            child_out(self.pc, self.record)
        self.ready()

    def game_beside_stream(self):
        """What happens is noted, not judged: a stream's own pad is a controller at the PC."""
        client, _ = self.game_running(60, 'game-beside.log')
        other = self.pair('Second device', config_overrides={'gamepad': 'xinput_x360'})
        url, why = self.launch(other, 'Desktop')
        if why:
            raise RuntimeError(f'the ordinary stream was refused: {why}')
        beside = self.play(url, 15, 'ordinary-stream.log')
        beside.wait(60)
        ended = client.poll() is not None or not self.game()
        self.report.check('an ordinary stream runs beside a background game', 'RESULT frames=' in (self.folder / 'ordinary-stream.log').read_text(),
                          f'its own controller {"ended the game" if ended else "left the game alone"}')
        self.cancel(other)
        if self.game():
            self.cancel(self.device)
        client.wait(75)
        self.game_ends()

    # All of it.

    def lay_out(self):
        """The isolated host's files, profile and task."""
        shutil.copytree(self.args.package, self.package)
        (self.profile / 'logs').mkdir(parents=True)
        note(self.record, games=True)
        self.games.mkdir()
        for name in ('game_probe.exe', 'console_watch.exe'):
            shutil.copy2(self.tools / 'game_probe.exe', self.games / name)
        # The game runs as the PC's user and writes its report beside itself.
        du.run(['icacls', str(self.games), '/grant', '*S-1-5-32-545:(OI)(CI)M'])
        (self.profile / 'sunshine.conf').write_text('\n'.join([
            f'port = {HTTP}', 'capture = wgc', f'output_name = {self.monitor}', 'virtual_display_mode = disabled',
            'dd_configuration_option = disabled', 'dd_resolution_option = disabled', 'dd_refresh_rate_option = disabled',
            'dd_hdr_option = disabled', 'dd_always_restore_from_golden = false', 'dd_config_revert_on_disconnect = false',
            'upnp = false', 'enable_discovery = false', 'system_tray = false', 'updates = off', 'vulkan_hdr_layer = false', 'frame_limiter_enable = false',
            'install_steam_audio_drivers = false', 'keep_sink_default = false', 'auto_capture_sink = false', 'background_mode = coop_helper', '']))
        (self.profile / 'apps.json').write_text(json.dumps({'apps': [
            {'name': 'Desktop', 'cmd': '', 'virtual-display': False},
            {'name': 'Rubylight game probe', 'cmd': f'"{self.games / "game_probe.exe"}"', 'virtual-display': False}]}))
        (self.profile / 'sunshine_state.json').write_text(account(self.password))
        command = [str(self.package / 'butterpollo.exe'), '--config-dir', str(self.profile), '--assets', str(self.package / 'assets' / 'web'),
                   '--bind', '127.0.0.1', '--no-tray', '--rust-log', 'info']
        write(FOLDER / 'host.json', json.dumps(command))
        system_task(HOST_TASK, ['host'], '/sc', 'once', '/st', '00:00')
        manifest = pathlib.Path(__file__).resolve().parents[2] / 'tools' / 'mcp_e2e.py'
        du.run([sys.executable, str(manifest), 'manifest', 'create', '--out', str(self.folder / 'run-manifest.json'), '--profile-dir', str(self.profile),
                '--host-exe', command[0], '--port', f'http={HTTP}'])
        du.run([sys.executable, str(manifest), 'manifest', 'validate', str(self.folder / 'run-manifest.json')])

    def clipboard_off(self):
        now = self.pc.clipboard(self.record['sid'])
        if on := {name: 0 for name in PRIVACY if now[name]}:
            note(self.record, clipboard_changed=True)
            self.pc.set_clipboard(self.record['sid'], on)
            print('Clipboard history or roaming was on and is off for this run.')

    def all(self):
        threading.Thread(target=self.watch_child, daemon=True).start()
        self.lay_out()
        self.clipboard_off()
        gamepad = self.record['before']['gamepad']
        note(self.record, pad_installed=bool(gamepad and du.version(gamepad['version']) >= PAD_SINCE))
        if self.args.minutes:
            # From here on the installed device may have the test driver. One check of Work's then has to do for the games too.
            self.until = time.monotonic() + self.args.minutes * 60
            self.settings = dict(GAMES_ON)
        for number, (name, limit, action) in enumerate(STEPS, 1):
            if self.args.only and number not in self.args.only:
                self.report.not_tested(f'{number}. {name}', 'left out with --only')
                continue
            if not self.hang:
                self.undisturbed()
            self.step(f'{number}. {name}', limit, lambda: action(self), needed=number <= NEEDED)
        if self.args.hands and not self.hang:
            with contextlib.suppress(Exception):
                self.settings = {}
                self.ready()
            print(f'\nThe isolated host runs. Console: https://127.0.0.1:{du.WEB} (user test, with your password), Work port {WORK_PORT}.\n'
                  'Go through the sheet now, then press Enter here. After 90 minutes this goes on by itself.', flush=True)
            waited = threading.Thread(target=input, daemon=True)
            waited.start()
            waited.join(90 * 60)

    def end(self):
        """Ends what this script started and keeps the logs."""
        self.over.set()
        with contextlib.suppress(Exception):
            note_ours(self.pc, self.record)  # Before the host ends: its end takes the proof along.
        for process in self.owned:
            if process.poll() is None:
                process.kill()
        with contextlib.suppress(Exception):
            if self.host_pid() and self.console:
                self.stop_host()
        with contextlib.suppress(OSError):
            shutil.copytree(self.profile / 'logs', self.folder / 'host-logs', dirs_exist_ok=True)
        with contextlib.suppress(OSError):
            for path in self.games.glob('*.jsonl'):
                shutil.copy2(path, self.folder)
        with contextlib.suppress(Exception):
            for pid, name, path, _ in self.pc.programs():
                if is_ours(path) and name.lower() in ('game_probe.exe', 'console_watch.exe'):
                    self.pc.kill(pid)
        time.sleep(1)
        shutil.rmtree(self.games, ignore_errors=True)


# Work's setup with games. A game's sound needs Steam's virtual speakers.
GAMES_ON = dict(playback=True, background_games=True)
# Seconds: with fewer left of `--minutes`, a step isn't begun.
TOO_SHORT = 20
# The first driver version with a pad that can belong to one Windows session.
PAD_SINCE = (8, 0, 3)
# (what, seconds, how). The first four games steps follow each other: the second returns to the first one's game.
# Without these first ones nothing else can work, and trying again and again would only cost the PC.
NEEDED = 3
STEPS = (
    ('The test driver', 120, Run.driver),
    ('Controllers of the driver alone', 330, Run.pads),
    ('Work\'s own check opens and closes a child session', 240, Run.work_check),
    ('A worker that hangs', 420, Run.hung_worker),
    ('Stopping the host while a child session comes up', 360, Run.stop_half_way),
    ('A killed host', 420, Run.killed_host),
    ('A background game starts', 420, Run.game_start),
    ('Returning, quitting, End game', 420, Run.game_return),
    ('The game or its worker is lost', 700, Run.game_lost),
    ('The host is killed during a game', 420, Run.game_host_killed),
    ('An ordinary stream beside a game', 300, Run.game_beside_stream),
)


def ports():
    """driver_update.py's console and device speak to the isolated host."""
    du.HTTP, du.HTTPS, du.WEB = HTTP, HTTP - 5, HTTP + 1


def evidence():
    folder = pathlib.Path.home() / 'RubylightWorkRun' / datetime.now(timezone.utc).strftime('%Y%m%d-%H%M%S')
    folder.mkdir(parents=True)
    return folder


def run(pc, args):
    record = load()
    if not record or record['phase'] != 'prepared':
        raise Refused('Run `workstation_run.py prepare` first, then sign out and in again.' if not record else
                      f'The last run is "{record["phase"]}". Run `workstation_run.py clean` first.')
    if pc.session() != pc.console():
        raise Refused(ELSEWHERE)
    if pc.child() is not None:
        raise Refused('A child session is open already. It is not ours.')
    try:
        installed_free(pc, record)
        host_before = installed_host()
    except AssertionError as busy:
        raise Refused(f'Not now: {busy}.') from busy
    password = None
    if args.hands:
        password = getpass.getpass('A password for the isolated host\'s console, at least 12 characters: ')
        if len(password) < 12 or password != getpass.getpass('Again: '):
            raise Refused('The two were different, or too short.')
    monitor = test_monitor(json.loads(du.run([str(args.package / 'butterpollo.exe'), '--diagnostics']).stdout))
    ports()
    report = du.Report(evidence())
    now = pc.state(record['sid'])
    wrong, _ = compare({**record['before'], 'children': True}, now)
    report.check('the PC is still as recorded', not wrong, json.dumps(wrong) if wrong else '')
    # Whoever is signed in now was there before the first session of this run.
    note(record, phase='running', boot=boot(), people=sorted(pc.sessions()), ours=[])
    turn = Run(pc, record, args, report, monitor, password)
    (report.folder / 'installed-host.json').write_text(json.dumps({'before': host_before}, indent=1))
    code = 1
    try:
        try:
            if not wrong:
                turn.all()
        except BaseException as error:
            report.check('the run', False, f'{type(error).__name__}: {error}')
        try:
            turn.end()
        except Exception as error:
            report.check('the end of what the run started', False, f'{type(error).__name__}: {error}')
        if turn.guard and turn.guard.scanner.stalls:
            time.sleep(STALL_GRACE)
        turn.look_for_hang()
        whole = clean(pc, record, report.check)
        try:
            host_after = installed_host()
        except Exception as error:
            host_after = {'error': f'{type(error).__name__}: {error}'}
        (report.folder / 'installed-host.json').write_text(json.dumps({'before': host_before, 'after': host_after}, indent=1))
        report.check('the installed host kept its note as it was', all(name in host_after and host_after[name] == host_before[name] for name in ('note', 'note_time')),
                     host_after.get('error', ''))
        # Windows writes its report of a hang some seconds later.
        if turn.look_for_hang():
            report.check('no AMD video-engine hang until the end', False, turn.hang)
        for name in ('RESTORE.txt', 'comparison.json', 'record.json'):
            with contextlib.suppress(OSError):
                shutil.copy2(FOLDER / name, report.folder)
        code = report.finish()
        if whole:
            forget()
    except BaseException as error:
        code = code or 1
        with contextlib.suppress(OSError):
            print(f'FAIL the end of the run: {type(error).__name__}: {error}. The clean-up task comes back within minutes.', flush=True)
    # Whatever else went wrong, a hang of the video engine stays the result.
    with contextlib.suppress(Exception):
        turn.look_for_hang()
    code = EXIT_GPU_HANG if turn.hang else code
    with contextlib.suppress(OSError):
        print('PASSED' if code == 0 else 'FAILED', report.folder, flush=True)
    return code


def unattended(pc, args):
    """`prepare` and `run` with nobody there: what needs a person ends it, with the PC as it was."""
    if code := prepare(pc, args):
        return code
    try:
        if not load()['before']['children']:
            raise Refused('Windows needs a new sign-in with the password after child sessions were turned on.')
        return run(pc, args)
    except Exception as why:
        print(why if isinstance(why, Refused) else f'{type(why).__name__}: {why}', flush=True)
        return clean_now(pc, if_due=False) or 1


def asks_first(uac, prompt):
    """Whether Windows shows a question before it gives an administrator's program its rights."""
    return bool(uac) and prompt != 0


def start(pc, args):
    """Runs `unattended` with administrator rights from an ordinary program of the person who is signed in, such as
    a job of the test queue, and repeats what it writes. It goes on by itself if this program is ended."""
    import winreg
    if pc.session() != pc.console():
        raise Refused(ELSEWHERE)
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r'SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System') as policy:
        uac, prompt = (winreg.QueryValueEx(policy, name)[0] for name in ('EnableLUA', 'ConsentPromptBehaviorAdmin'))
    if asks_first(uac, prompt):
        raise Refused('Windows would ask for administrator rights on the screen, and nobody is there to answer.')

    class Execute(ctypes.Structure):
        _fields_ = [('size', ctypes.c_ulong), ('mask', ctypes.c_ulong), ('window', ctypes.c_void_p), ('verb', ctypes.c_wchar_p),
                    ('file', ctypes.c_wchar_p), ('parameters', ctypes.c_wchar_p), ('folder', ctypes.c_wchar_p), ('show', ctypes.c_int),
                    ('instance', ctypes.c_void_p), ('ids', ctypes.c_void_p), ('kind', ctypes.c_wchar_p), ('key', ctypes.c_void_p),
                    ('hotkey', ctypes.c_ulong), ('icon', ctypes.c_void_p), ('process', ctypes.c_void_p)]
    command = [str(pathlib.Path(__file__).resolve()), 'unattended', '--package', str(args.package), '--tools', str(args.tools)]
    command += ['--switch-installed-driver'] if args.switch_installed_driver else []
    command += ['--minutes', str(args.minutes)] if args.minutes else []
    command += ['--only', *map(str, args.only)] if args.only else []
    LOG.unlink(missing_ok=True)
    # Hand the process over, show no error box, no window.
    execute = Execute(size=ctypes.sizeof(Execute), mask=0x40 | 0x400, verb='runas', file=sys.executable,
                      parameters=subprocess.list2cmdline(command), show=0)
    if not ctypes.WinDLL('shell32', use_last_error=True).ShellExecuteExW(ctypes.byref(execute)) or not execute.process:
        raise Refused(f'Windows refused the administrator rights ({ctypes.WinError(ctypes.get_last_error())}).')
    print(f'Started. It writes to {LOG}.', flush=True)
    process, code, told = ctypes.c_void_p(execute.process), ctypes.c_ulong(), 0
    while True:
        over = pc.kernel.WaitForSingleObject(process, 1000) == 0
        text = LOG.read_text(encoding='utf-8', errors='replace') if LOG.is_file() else ''
        with contextlib.suppress(OSError):  # Whoever listened may be gone.
            print(text[told:], end='', flush=True)
        told = len(text)
        if over:
            pc.kernel.GetExitCodeProcess(process, ctypes.byref(code))
            return code.value


def hang_left(record):
    """What the run noted of an AMD video-engine hang or, after it died, the isolated host's own log says of one."""
    # Two looks at the whole log, ten seconds apart by this clock: a stall that nothing resumed counts too.
    guard = Guard(FOLDER / 'profile' / 'logs' / 'butterpollo.log', clock=itertools.count(0, 10).__next__)
    guard.offset = 0
    return record.get('hang') or guard.check() or guard.check()


def clean_now(pc, if_due):
    record = load()
    if if_due and not due(record, time.time(), held=False):
        return 0
    if not record:
        print('Nothing to clean up.')
        return 0

    def all_of_it():
        # First, so that no trouble with the clean-up covers it, and once more: Windows' own report comes later.
        hang = hang_left(record)
        try:
            # A closed one was compared already. What the PC's owner changed since is not this run's.
            whole = record['phase'] == 'closed' or clean(pc, record)
        except Exception as error:
            whole = False
            print(f'FAIL the clean-up: {type(error).__name__}: {error}', flush=True)
        if hang := hang or hang_left(record):
            print(f'AMD VIDEO-ENGINE HANG in this run: {hang}\nFind out why. Never start the run again before that.', flush=True)
        return whole, hang
    if if_due:
        with open(FOLDER / 'clean.log', 'a', encoding='utf-8') as log, contextlib.redirect_stdout(log):
            whole, hang = all_of_it()
        keep_log()
    else:
        whole, hang = all_of_it()
    if whole:
        try:
            forget()
        except OSError as error:
            whole = False
            print(f'The PC is as recorded, but {FOLDER} is still in use: {error}. The clean-up task comes back for it.', flush=True)
    return EXIT_GPU_HANG if hang else 0 if whole else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('what', choices=('prepare', 'run', 'clean', 'status', 'start', 'unattended', 'host'))
    parser.add_argument('--package', type=pathlib.Path)
    parser.add_argument('--tools', type=pathlib.Path)
    parser.add_argument('--hands', action='store_true')
    parser.add_argument('--switch-installed-driver', action='store_true')
    parser.add_argument('--only', type=int, nargs='*', help='numbers of STEPS')
    parser.add_argument('--minutes', type=float, help='how long the steps may take in all; the clean-up follows at once')
    parser.add_argument('--if-due', action='store_true', help=argparse.SUPPRESS)
    args = parser.parse_args()
    if os.name != 'nt' or not (args.what == 'start' or ctypes.windll.shell32.IsUserAnAdmin()):
        parser.error('it needs Windows and an administrator')
    for name, needed in (('package', ('prepare', 'run', 'start', 'unattended')), ('tools', ('run', 'start', 'unattended'))):
        folder = getattr(args, name)
        if args.what in needed:
            if not folder or not folder.is_dir():
                parser.error(f'{args.what} needs --{name}, a folder')
            setattr(args, name, folder.resolve())
    # As in driver_update.py: PowerShell 7's module path hides Windows PowerShell's own modules.
    os.environ.pop('PSModulePath', None)
    if args.what == 'host':
        return host_as_system(json.loads((FOLDER / 'host.json').read_text(encoding='utf-8')))
    pc = Pc()
    if args.what == 'start':
        try:
            return start(pc, args)
        except Refused as why:
            print(f'{why} Nothing was changed.')
            return 1
    if args.what == 'status':
        record = load()
        print(json.dumps({key: value for key, value in (record or {'phase': 'nothing open'}).items() if key != 'before'}, indent=1))
        return 0
    with alone() as mine:
        if not mine:
            print('Another script of this run is at work.')
            return 0 if args.if_due else 1
        try:
            if args.what == 'prepare':
                return prepare(pc, args)
            if args.what == 'unattended':
                LOG.parent.mkdir(exist_ok=True)
                with open(LOG, 'w', encoding='utf-8', buffering=1) as log, contextlib.redirect_stdout(log), contextlib.redirect_stderr(log):
                    try:
                        code = unattended(pc, args)
                    except Refused as why:
                        print(f'{why} Nothing was changed.')
                        code = 1
                    except Exception as error:
                        print(f'{type(error).__name__}: {error}. If anything was changed, the clean-up task puts it back within minutes.')
                        code = 1
                    with contextlib.suppress(OSError):
                        print(f'END {code}')
                    return code
            return run(pc, args) if args.what == 'run' else clean_now(pc, args.if_due)
        except Refused as why:
            print(f'{why} Nothing was changed.')
            return 1


if __name__ == '__main__':
    if (code := main()) == EXIT_GPU_HANG:
        exit_hang_process()  # Also when nobody reads the output any more.
    sys.exit(code)
