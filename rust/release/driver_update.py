"""Proves the update from published releases with their drivers, and the removal, on a GitHub runner.

usage: driver_update.py update --candidate DIR --old rubylight-setup-<version>.exe [--signed] [--without-xinput]
       driver_update.py fresh --candidate DIR [--signed] [--without-xinput]
       driver_update.py input --candidate DIR
       driver_update.py needed
       driver_update.py passed COMMIT

`update` and `fresh` install drivers, certificates and an account, so they refuse to run anywhere
but on a GitHub-hosted runner, which is thrown away afterwards. `--candidate` holds what the windows job
of rust-windows.yml uploads: butterpollo-setup-<version>.exe, butterpollo-rust-release.zip and
installed_driver_probe.exe. Those drivers are unsigned; setup signs them on the PC, as it does for
every unsigned build. With `--signed` it holds a release's setup and zip instead: their signatures
must be valid, the drivers must keep the publisher the older ones have, and nothing is signed on
the PC.

update: installs one of the published versions in OLD quietly, saves settings, a pairing and a
    gamepad choice, then runs the candidate's setup as the host does for an update from the console
    (as SYSTEM, `--quiet --update --install-dir`). The first time it is ended while it replaces
    files, as by a power cut, and the second time once it has replaced a driver. The service must
    bring the old version back, and the third update both drivers in line. Reads input back
    through the drivers, ends the gamepad driver's process while its devices are in use, removes
    both devices for `--repair-drivers`, repairs, and uninstalls, keeping the settings. Last, it
    goes back: the old installer refuses while the newer version is there and installs after it,
    with its own drivers, and input arrives through them.
fresh: runs the portable package as a standard user and as an administrator, installs the
    candidate on a PC that never had Rubylight, sets the sign-in with `--creds`, and uninstalls it
    with everything it brought.
input: before a release, on a real PC that has the candidate installed: only the part that reads
    input back, with XInput, which GitHub's Windows lacks. It installs nothing. It presses F13,
    moves the mouse, plugs a controller in and ends the gamepad driver's process, which Windows
    starts again, so nobody may use the PC or stream from it meanwhile.
needed: whether a push has to run this (see WATCHED), for the workflow.
passed: before a release, on any PC with gh: ends with 0 only if every part passed for this commit,
    or for an earlier one since which nothing in WATCHED changed.

What a runner cannot show, and this never claims:
- A graphics card. There is none, so one registry entry stands in for setup's check and nothing
  is captured or encoded. No stream runs. 7.9.7's setup refuses Intel's, so while it runs an AMD
  entry and a library under the name of AMD's encoder stand in.
- A monitor. The display driver must install, start and answer; a display it creates, HDR and
  refresh rates need a real PC.
- Windows 10 and 11 themselves. The runner is Windows Server 2025, the same build as Windows 11
  24H2, without Smart App Control.
- Setup's windows: every run is quiet, so what a person sees and answers is not covered.
- XInput, on a Windows without its files, as GitHub's Windows Server 2025 was in December 2026. The
  controller is still read as raw input. That games see it fails there, or with `--without-xinput`,
  as the workflow has it, is listed as not tested; `input` on a real PC shows it. Where the files
  are there, it is tested with that option too.
- The console's own download of an update: setup is started as the host starts it, not by it.
- A real power cut. Setup is killed and the service started again; Windows itself does not restart.

INSTALLED_CHECKS run each time an installation should be whole: after installing, updating and
repairing. A further check of an installed Rubylight is one more function there.
"""
import argparse, contextlib, ctypes, hashlib, json, os, pathlib, queue, re, secrets, shutil, subprocess, sys, tempfile
import threading, time, traceback, urllib.request, zipfile
from datetime import datetime, timedelta, timezone

# The published installers it updates from: the last of the series before, and those of this one.
# A release joins once it is published; driver-update.yml has one part for each.
OLD = {
    '7.9.7': '28c9caa956628375a851762c40f0ed5cde48ef7d144e7b3649814fb6fbae8347',
    '8.0.0': '5ea1abb2fb9d4ae83e16ccaf976f090d2eba1dddd7441b7f6f17628e574e70ed',
    '8.0.1': '09c4ceee9674f5e9b90dae6b750123176e6fbe7849374fdaa0d28323205e8ae2',
    '8.0.2': '99db38b053fa5397909fd07442f2f6e34cabfffeeec74eb2b3986ed068c6f503',
    '8.1.0': 'f3d0b3e08b1a1b9ef2ca8e18a2dbcce1cb0ff3f1687d75f018941091fa02f6d5',
    '8.1.1': '0f2be5bb8bb6bbfd4ffaf8cc64a1a7a2d47ba9d0e215d55fcd0b8938b4472ca3',
    '8.1.2': 'f4d88c260a5babcb6986e43a65eacd4a466f0a6789933271e93cf73ac2c69191',
    '8.1.3': '43a22cb38fb58ad9ebee3c09099466a6dbd690a4fd556ef9b7d73cf5ecead0c8',
    '8.1.4': '3fa37698db07238be9370fe183d249a397105dbed9e2d37a1f59b9f8aeb41da2',
    '8.1.5': '219a32fe01aded75cdfb6c08535bdf70366b147b259c8ca1b07328d62d396e24',
    '8.1.6': '905c2d3568b63be8b4e46b92a095f5d8c948743039fc3b938660e388852e4add',
    '8.1.7': '7000e40029108d662c4c09c09b205b2dd1a7541c40bfcf8d16fb06d70ab9be0d',
    '8.2.0': '10d38e39a4aa218f1e2010d4bff62e8fda22e370337312f970187adedd61d2a1',
    '8.2.1': '0034f5a30205c4db2c827151c331d66a4b613713013be4638c6525cb9f5ec702',
    '8.3.0': '833ced755cc2af44ff65c6e7590c834ec87e0f3da14b6ab3eee700be0996dd49',
    '8.3.1': '2908bd2280a75c8e6e2bc80a8724b768aa2d31e896abe85e7271052fef554ce9',
}
# The workflow's jobs. All of them have to pass.
PARTS = {'fresh', *(f'update from {old}' for old in OLD)}
PROFILE = pathlib.Path(os.environ.get('ProgramData', r'C:\ProgramData')) / 'Butterpollo' / 'config'
INSTALL = pathlib.Path(os.environ.get('ProgramFiles', r'C:\Program Files')) / 'Rubylight'
PORTABLE = pathlib.Path(r'C:\RubylightPortable')
SYSTEM32 = pathlib.Path(os.environ.get('SystemRoot', r'C:\Windows')) / 'System32'
SERVICE = 'ApolloService'
PROBE = 'installed_driver_probe.exe'
HTTP, HTTPS, WEB = 47989, 47984, 47990
DEVICES = {'gamepad': r'Root\RubylightVirtualGamepad', 'display': r'Root\RubylightVDisplay'}
INFS = {'gamepad': r'drivers\rubylight-gamepad\rubylight_vgamepad.inf',
        'display': r'drivers\rubylight-display\rubylight_vdisplay.inf'}
# Saved through the console before the update. vhf_xbox is a choice, not the default.
SETTINGS = {'gamepad': 'vhf_xbox', 'fec_percentage': '33', 'mouse_mode': 'virtual_mouse', 'updates': 'off'}
# Log lines that only say what a runner lacks. Anything else fails the check.
EXPECTED_HOST_LOG = (
    r'no graphics adapter yet',
    # Said only when Windows names no graphics card. 7.9.7 left Intel out of the sentence, so its log does not cover it.
    r'and Windows lists no graphics card with a working driver on this PC\.',
    # True of a runner, which is a Windows Server, with the type SETTINGS chooses. The sentence for an old gamepad driver
    # ends differently and stays a fault.
    r"games can't see it\. Windows Server comes without that driver\. code=",
)
# 7.9.7's display driver bears the driver kit's version, 10.0.28000, above every Rubylight version.
KIT_VERSION = {('7.9.7', 'display')}
EXPECTED_SETUP_LOG = (
    # taskkill's own answer about a program that does not run.
    r'^ERROR: The process "[^"]+" not found\.$',
)
# Without these Windows itself has no XInput for a HID controller.
XINPUT_FILES = (r'C:\Windows\INF\xinputhid.inf', r'C:\Windows\System32\xinput1_4.dll')
# A push runs this when one of these changed since the last push that passed it.
WATCHED = (
    'rust/setup/', 'rust/service/', 'rust/service.ps1', 'rust/drivers/', 'rust/windows/io/src/input.rs',
    'rust/windows/io/src/input/', 'rust/windows/pnp/', 'rust/host/stream/src/updater.rs',
    'rust/host/stream/src/updater/', 'rust/windows/io/src/service.rs',
    # Compiled into setup or the service by #[path].
    'rust/core/src/update_recovery.rs', 'rust/core/src/state/file.rs',
    'rust/core/session/src/acl.rs', 'rust/core/session/src/host_service.rs',
    'rust/core/session/src/installed_by.rs', 'rust/core/session/src/private_files.rs', 'rust/core/session/src/version.rs',
    'rust/core/src/update_files.rs', 'rust/core/media-policy/src/encoder_gpu.rs',
    'rust/windows/io/src/net_adapter.rs', 'rust/windows/io/src/wmi.rs',
    'rust/build.ps1', 'rust/release/package.ps1',
    'rust/probes/src/installed_driver_probe.rs', 'rust/release/driver_update.py',
    '.github/workflows/driver-update.yml',
)


# Reading versions, logs and changes. No Windows needed; test_driver_update.py covers these.

def version(text):
    """A dotted version as numbers, for comparing."""
    return tuple(int(part) for part in text.split('.'))


def rose(old, name, was, now, expected):
    """Whether a driver of the earlier version `old` gave way to the candidate's."""
    return now == expected != was and ((old, name) in KIT_VERSION or version(now) > version(was))


def inf_version(data):
    """The version in an INF's DriverVer line, whatever encoding stampinf left it in."""
    text = data.decode('utf-16' if data[:2] in (b'\xff\xfe', b'\xfe\xff') else 'utf-8-sig', errors='replace')
    return re.search(r'(?im)^\s*DriverVer\s*=\s*[\d/]+\s*,\s*([\d.]+)', text).group(1)


def locked_version(text):
    """The version the host was built as, from the package's Cargo.lock."""
    return re.search(r'(?m)^name = "butterpollo"\r?\nversion = "([^"]+)"', text).group(1)


def driver_publishers(text):
    """Who signed each installed Rubylight driver package, from `pnputil /enum-drivers`."""
    found = {}
    for block in re.split(r'\n\s*\n', text):
        name = re.search(r'Original Name:\s*rubylight_v(gamepad|display)\.inf', block)
        if name:
            found.setdefault(name[1], set()).add(re.search(r'Signer Name:[ \t]*(.*)', block)[1].strip())
    return found


def setup_problems(text, expected=EXPECTED_SETUP_LOG):
    """Setup's own warnings, errors and notes, less the expected ones."""
    lines = re.findall(r'(?im)^\[\s*[\d.]+\] ((?:warning|error|note)\b.*)$', text)
    return [line for line in lines if not any(re.search(known, line) for known in expected)]


def restart_reasons(text):
    return [line.strip() for line in text.splitlines() if re.search(r'restart|3010|reboot', line, re.I)]


def shape(message):
    """A log message without what differs from run to run."""
    return re.sub(r'\d+', '#', re.sub(r'\b[0-9a-f]{8,}\b|\{[0-9a-fA-F-]{36}\}', '#', message)).strip()


def host_problems(text, since='', known=(), levels=('WARN', 'ERROR'), expected=EXPECTED_HOST_LOG):
    """The host's warnings and errors from `since` on (an ISO time), less the expected ones and those in `known`,
    which an earlier version already logged on this PC."""
    known = {shape(message) for message in known}
    found = []
    for line in text.splitlines():
        match = re.match(r'(\d{4}-\d\d-\d\dT[\d:.]+)Z\s+([A-Z]+)\s+(.*)$', line)
        if not match or match[2] not in levels or match[1] < since:
            continue
        message = match[3]
        if shape(message) in known or any(re.search(pattern, message) for pattern in expected):
            continue
        found.append(f'{match[2]} {message}')
    return found


def leftovers(before, after):
    """What a PC has after uninstalling that it did not have before installing."""
    return [f'{kind}: {item}' for kind in after for item in sorted(set(after[kind]) - set(before.get(kind, ())))]


def watched(paths):
    return [path for path in paths if path.startswith(WATCHED)]


def tested(jobs):
    """Whether a run's jobs include this test, passed: every part of it."""
    ended = {job['name'].split('driver-update / ', 1)[1]: job['conclusion'] for job in jobs
             if 'driver-update / ' in job['name']}
    return all(ended.get(part) == 'success' for part in PARTS)


def old_version(name):
    """The version of a published installer, from its name; one this test does not know is an error."""
    found = re.fullmatch(r'rubylight-setup-(\d+\.\d+\.\d+)\.exe', name)
    if not found or found[1] not in OLD:
        raise ValueError(f'{name} is none of the installers of {", ".join(OLD)}')
    return found[1]


def newer(version_text, than):
    """Whether a version is above a published one. A pre-release counts as its release: `than` is never one."""
    return version(version_text.split('-')[0]) > version(than)


# What a replaced package file is called while it is written, and the old one when it could not go at once.
HALF_REPLACED = re.compile(r'\.butterpollo-(new|old)-[\d-]+$')


def program_files(files):
    """An installation's files, from tree(), without setup's work folder and half replaced ones."""
    return {name: digest for name, digest in files.items()
            if not name.replace('\\', '/').startswith('.staging/') and not HALF_REPLACED.search(name)}


def half_replaced(files):
    return sorted(name for name in files if HALF_REPLACED.search(name)
                  and not name.replace('\\', '/').startswith('.staging/'))


# The report.

class Stop(Exception):
    """What follows needs what just failed."""


class Report:
    def __init__(self, folder):
        self.folder, self.rows = folder, []
        folder.mkdir(parents=True, exist_ok=True)

    def check(self, name, passed, detail=''):
        detail = '; '.join(map(str, detail)) if isinstance(detail, (list, tuple, set)) else str(detail)
        self.rows.append((name, bool(passed), detail))
        print(f"{'PASS' if passed else 'FAIL'} {name}{f': {detail}' if detail else ''}", flush=True)
        return bool(passed)

    def not_tested(self, name, why):
        """A check left out on purpose: neither passed nor failed, and never quiet."""
        self.rows.append((name, None, f'NOT TESTED: {why}'))
        print(f'::warning::NOT TESTED {name}: {why}', flush=True)

    @contextlib.contextmanager
    def step(self, name, needed=False):
        """Everything in it is one part of the run: an error there is one failed check, and the rest goes on
        unless the step is `needed`; a warning in a log never stops the run."""
        failures = lambda: sum(passed is False and not name.endswith('log is clean') for name, passed, _ in self.rows)
        started, failed = time.monotonic(), failures()
        print(f'::group::{name}', flush=True)
        try:
            yield
        except Stop:
            raise
        except Exception as error:
            traceback.print_exc()
            self.check(name, False, f'{type(error).__name__}: {error}'[:1500])
        finally:
            print(f'::endgroup::\n{name}: {time.monotonic() - started:.0f} s', flush=True)
        if needed and failures() > failed:
            raise Stop(name)

    def finish(self):
        failed = [row for row in self.rows if row[1] is False]
        cell = lambda text: text.replace('|', '\\|').replace('\n', ' ')
        table = ['| | Check | |', '|---|---|---|'] + [
            f"| {'⚠️' if passed is None else '✅' if passed else '❌'} | {cell(name)} | {cell(detail)} |" for name, passed, detail in self.rows]
        (self.folder / 'result.md').write_text('\n'.join(table) + '\n', encoding='utf-8')
        if summary := os.environ.get('GITHUB_STEP_SUMMARY'):
            with open(summary, 'a', encoding='utf-8') as out:
                for name, passed, detail in self.rows:
                    if passed is None:
                        out.write(f'**{cell(name)}: {cell(detail)}**\n\n')
                out.write('\n'.join(table) + '\n')
        for name, _, detail in failed:
            print(f'::error::{name}: {detail}'.replace('\n', ' '), flush=True)
        return 1 if failed or not any(passed for _, passed, _ in self.rows) else 0


# Windows.

def run(command, timeout=300, ok=(0,), **options):
    # Files, not pipes: a program left running, such as the host, keeps a pipe open and the caller waiting.
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        done = subprocess.run(command, timeout=timeout, stdout=out, stderr=err, stdin=subprocess.DEVNULL, **options)
        for name, file in (('stdout', out), ('stderr', err)):
            file.seek(0)
            setattr(done, name, file.read().decode('utf-8', 'replace').replace('\r\n', '\n'))
    if ok is not None and done.returncode not in ok:
        raise RuntimeError(f'{command} ended with {done.returncode}: {(done.stderr or done.stdout).strip()[-800:]}')
    return done


def powershell(script, timeout=180, **options):
    """Windows PowerShell, which setup's driver scripts use too."""
    head = "$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'; " \
           '[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); '
    return run(['powershell.exe', '-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
                '-Command', head + script], timeout, **options).stdout


def as_system(command, timeout=600):
    """Runs a command as SYSTEM, as the service's children do, and returns its exit code."""
    folder = pathlib.Path(tempfile.mkdtemp(prefix='rubylight-system-', dir=r'C:\Windows\Temp'))
    code, script, task = folder / 'code.txt', folder / 'run.cmd', f'rubylight-test-{secrets.token_hex(4)}'
    # start /wait also waits for a program without a console, such as setup, and passes its exit code on.
    # Every word is quoted: list2cmdline leaves an & bare, where cmd starts a new command.
    line = ' '.join(f'"{word}"' for word in map(str, command))
    script.write_text(f'@echo off\r\nstart "" /b /wait {line}\r\n'
                      # The redirection comes first: "echo 0> file" would redirect handle 0 and write nothing.
                      f'> "{code}.tmp" echo %errorlevel%\r\nmove /y "{code}.tmp" "{code}" >nul\r\n', encoding='ascii')
    run(['schtasks', '/create', '/f', '/tn', task, '/ru', 'SYSTEM', '/rl', 'HIGHEST', '/sc', 'once', '/st', '00:00',
         '/tr', f'cmd.exe /d /c "{script}"'])
    try:
        run(['schtasks', '/run', '/tn', task])
        deadline = time.monotonic() + timeout
        while not code.is_file():
            if time.monotonic() > deadline:
                raise TimeoutError(f'{command} did not end in {timeout} s')
            time.sleep(.5)
        return int(code.read_text().strip())
    finally:
        run(['schtasks', '/delete', '/f', '/tn', task], ok=None)
        shutil.rmtree(folder, ignore_errors=True)


class StandardUser:
    """A new account that is only in the Users group."""
    NAME = 'rubylight-test'

    def __init__(self):
        # By environment, so that no command line shows it.
        self.environment = {**os.environ, 'TEST_PASSWORD': secrets.token_urlsafe(18) + 'aA1!'}
        self.profile = pathlib.Path(rf'C:\Users\{self.NAME}\AppData\Local\ButterpolloRust\config')
        powershell(rf'''
            $password = ConvertTo-SecureString $env:TEST_PASSWORD -AsPlainText -Force
            New-LocalUser {self.NAME} -Password $password | Out-Null
            Add-LocalGroupMember -SID S-1-5-32-545 -Member {self.NAME}''', env=self.environment)

    def start(self, program, arguments, folder):
        """Starts a program as this account on the runner's desktop and returns its process ID."""
        return int(powershell(rf'''
            $password = ConvertTo-SecureString $env:TEST_PASSWORD -AsPlainText -Force
            (Start-Process '{program}' '{arguments}' -WorkingDirectory '{folder}' -LoadUserProfile -PassThru `
                -Credential ([pscredential]::new('{self.NAME}', $password))).Id''', env=self.environment))


def devices():
    """Rubylight's driver devices: {'gamepad': {instance, status, problem, version}, ...}."""
    found = json.loads(powershell(r'''
        $all = @(Get-PnpDevice -PresentOnly | Where-Object { $_.HardwareID -like 'Root\Rubylight*' } | ForEach-Object {
            $version = $_ | Get-PnpDeviceProperty -KeyName DEVPKEY_Device_DriverVersion
            [pscustomobject]@{ hardware = [string]@($_.HardwareID)[0]; instance = $_.InstanceId
                status = [string]$_.Status; problem = [string]$_.Problem; version = [string]$version.Data } })
        ConvertTo-Json -Compress -InputObject $all'''))
    names = {hardware.lower(): name for name, hardware in DEVICES.items()}
    result = {}
    for device in found:
        name = names.get(device['hardware'].lower(), device['hardware'])
        if name in result:
            raise RuntimeError(f'two {name} devices: {found}')
        result[name] = device
    return result


def driver_signers(folder, label):
    """Keeps who signed the drivers in use, and what setup's driver scripts recorded about it."""
    text = powershell(r'''
        foreach ($name in 'VirtualGamepad', 'VirtualDisplay') {
            "== $name"
            Get-ItemProperty "HKLM:\SOFTWARE\Rubylight\$name" -ErrorAction SilentlyContinue |
                Format-List Installed, LocalSigner, PublisherAdded, Problem | Out-String }
        Get-ChildItem Cert:\LocalMachine\TrustedPublisher, Cert:\LocalMachine\Root |
            Where-Object { $_.Subject -match 'Rubylight|Kara' } | Format-List PSParentPath, Subject, Issuer, Thumbprint | Out-String''')
    # pnputil, not Win32_PnPSignedDriver, which still names the old version after an update.
    text += '\n\n'.join(block for block in run(['pnputil', '/enum-drivers']).stdout.split('\n\n') if 'rubylight_' in block)
    (folder / f'signers-{label}.txt').write_text(text, encoding='utf-8')
    print(re.sub(r'\n\s*\n+', '\n', text), flush=True)


def publishers():
    return driver_publishers(run(['pnputil', '/enum-drivers']).stdout)


def signature_problems(files):
    """The files Windows finds no valid signature on."""
    listed = ', '.join(f"'{path}'" for path in files)
    found = json.loads(powershell(f'''
        ConvertTo-Json -Compress -InputObject @(foreach ($file in {listed}) {{
            $signature = Get-AuthenticodeSignature -LiteralPath $file
            "$(Split-Path -Leaf $file): $($signature.Status) $($signature.SignerCertificate.Subject)" }})'''))
    print('\n'.join(found), flush=True)
    return [line for line in found if ': Valid ' not in line]


def tree(folder):
    """The files under a folder, with their SHA-256."""
    return {str(path.relative_to(folder)): sha256(path) for path in folder.rglob('*') if path.is_file()}


def differences(before, after):
    return sorted(name for name in before.keys() | after.keys() if before.get(name) != after.get(name))


def host_version(port=HTTP):
    """The version of the host that answers, None if none does."""
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(f'http://127.0.0.1:{port}/serverinfo', timeout=5) as answer:
            match = re.search(r'<RustHostVersion>([^<]+)<', answer.read().decode('utf-8', 'replace'))
            return match and match[1].strip()
    except OSError:
        return None


def wait_until(what, test, timeout=60, every=.5):
    deadline = time.monotonic() + timeout
    while not (result := test()):
        if time.monotonic() > deadline:
            raise TimeoutError(f'{what}: not within {timeout} s')
        time.sleep(every)
    return result


def service():
    return powershell(f"[string](Get-Service {SERVICE} -ErrorAction SilentlyContinue).Status").strip()


def sha256(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def host_log(profile=None):
    profile = profile or PROFILE
    logs = sorted((profile / 'logs').glob('butterpollo.log*'), key=lambda path: path.stat().st_mtime)
    return '\n'.join(path.read_text(encoding='utf-8', errors='replace') for path in logs)


def utc():
    return datetime.now(timezone.utc).strftime('%Y-%m-%dT%H:%M:%S.%f')


def snapshot():
    """What an installation can leave on a PC, by kind. Of the registry and the disk only the places where
    installers put a key or a folder of their own: a new one there counts, a change deeper inside one does not."""
    return json.loads(powershell(r'''
        $keys = 'HKLM:\SOFTWARE', 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall'
        $layers = 'HKLM:\SOFTWARE\Khronos\Vulkan\ImplicitLayers', 'HKLM:\SOFTWARE\WOW6432Node\Khronos\Vulkan\ImplicitLayers'
        $menu = "$env:ProgramData\Microsoft\Windows\Start Menu"
        ConvertTo-Json -Compress -Depth 3 -InputObject ([pscustomobject]@{
            services = @(Get-Service | ForEach-Object Name | Where-Object { $_ -notmatch '_[0-9a-f]{4,}$' })
            devices = @(Get-PnpDevice -PresentOnly | Where-Object InstanceId -like 'ROOT\*' | ForEach-Object { "$($_.InstanceId) $($_.FriendlyName)" })
            packages = @(Get-ChildItem "$env:SystemRoot\INF\oem*.inf" | ForEach-Object {
                "$($_.Name) $((Select-String -LiteralPath $_.FullName -Pattern '^\s*CatalogFile\S*\s*=.*' | Select-Object -First 1).Line)" })
            certificates = @(foreach ($store in 'Root', 'TrustedPublisher', 'My') {
                Get-ChildItem "Cert:\LocalMachine\$store" | ForEach-Object { "$store $($_.Subject) $($_.Thumbprint)" } })
            firewall = @((New-Object -ComObject HNetCfg.FwPolicy2).Rules | ForEach-Object Name)
            tasks = @(Get-ScheduledTask | ForEach-Object { $_.TaskPath + $_.TaskName })
            registry = @(Get-ChildItem $keys | ForEach-Object Name) + @(foreach ($key in $layers) {
                if (Test-Path $key) { (Get-Item $key).Property | ForEach-Object { "$key $_" } } })
            files = @(Get-ChildItem $env:ProgramFiles, $env:ProgramData -Force | ForEach-Object FullName) +
                @(Get-ChildItem $menu -Recurse -File | ForEach-Object FullName)
        })'''))


# The console and a paired device.

class Console:
    """Signed in to the web console, as protocol.py does."""
    def __init__(self, user, password, create=False):
        import requests, urllib3
        urllib3.disable_warnings(urllib3.exceptions.InsecureRequestWarning)
        self.session = requests.Session()
        self.session.verify, self.session.trust_env = False, False
        self.session.headers['X-CSRF-Token'] = self.get('/api/csrf-token')['csrf_token']
        if create:
            self.post('/api/password', {'newUsername': user, 'newPassword': password, 'confirmNewPassword': password})
        login = self.post('/api/auth/login', {'username': user, 'password': password})
        self.session.headers['X-CSRF-Token'] = login['csrf_token']

    def answer(self, response):
        response.raise_for_status()
        return response.json()

    def get(self, path):
        return self.answer(self.session.get(f'https://127.0.0.1:{WEB}{path}', timeout=20))

    def post(self, path, data):
        return self.answer(self.session.post(f'https://127.0.0.1:{WEB}{path}', json=data, timeout=20))

    def devices(self):
        return {client['uuid']: client for client in self.get('/api/clients/list')['clients']}


class Device:
    """A Moonlight client with a certificate of its own."""
    UNIQUE_ID = '0123456789ABCDEF'  # Moonlight's fixed one

    def __init__(self, folder):
        from cryptography import x509
        from cryptography.hazmat.primitives import hashes, serialization
        from cryptography.hazmat.primitives.asymmetric import rsa
        from cryptography.x509.oid import NameOID
        import requests
        self.key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, 'Driver update test')])
        now = datetime.now(timezone.utc)
        self.certificate = (
            x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(self.key.public_key())
            .serial_number(x509.random_serial_number()).not_valid_before(now - timedelta(days=1))
            .not_valid_after(now + timedelta(days=30)).sign(self.key, hashes.SHA256()))
        self.pem = self.certificate.public_bytes(serialization.Encoding.PEM)
        (folder / 'client.pem').write_bytes(self.pem)
        (folder / 'client-key.pem').write_bytes(self.key.private_bytes(
            serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption()))
        self.session = requests.Session()
        self.session.verify, self.session.trust_env = False, False
        self.session.cert = (str(folder / 'client.pem'), str(folder / 'client-key.pem'))

    def pair(self, console, name):
        from cryptography.hazmat.primitives import hashes
        from cryptography.hazmat.primitives.asymmetric import padding
        from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
        import requests
        import xml.etree.ElementTree as ET
        plain = requests.Session()
        plain.trust_env = False
        salt, pin = os.urandom(16), f'{secrets.randbelow(10000):04d}'
        cipher = Cipher(algorithms.AES(hashlib.sha256(salt + pin.encode()).digest()[:16]), modes.ECB())

        def ecb(data, way):
            return way.update(data) + way.finalize()

        def step(**parameters):
            answer = plain.get(f'http://127.0.0.1:{HTTP}/pair', timeout=60,
                               params={'uniqueid': self.UNIQUE_ID, **parameters})
            root = ET.fromstring(answer.text)
            if root.attrib.get('status_code') != '200' or root.findtext('paired') != '1':
                raise RuntimeError(f'the host declined the pairing: {answer.text[:300]}')
            return root

        first = queue.Queue()

        def ask():
            try:
                first.put(step(phrase='getservercert', salt=salt.hex(), clientcert=self.pem.hex(), devicename=name))
            except Exception as error:
                first.put(error)

        threading.Thread(target=ask, daemon=True).start()
        request = wait_until('the pairing request', lambda: next(
            (r for r in console.get('/api/clients/pending')['requests'] if r['name'] == name), None), 30)
        console.post('/api/pin', {'pin': pin, 'name': name, 'uniqueid': request['uniqueid']})
        if isinstance(answer := first.get(timeout=60), Exception):
            raise answer
        challenge = step(clientchallenge=ecb(os.urandom(16), cipher.encryptor()).hex()).findtext('challengeresponse')
        response, secret = ecb(bytes.fromhex(challenge), cipher.decryptor()), os.urandom(16)
        proof = hashlib.sha256(response[32:] + self.certificate.signature + secret).digest()
        step(serverchallengeresp=ecb(proof, cipher.encryptor()).hex())
        step(clientpairingsecret=(secret + self.key.sign(secret, padding.PKCS1v15(), hashes.SHA256())).hex())

    def reads_apps(self):
        """Whether the host takes this device's certificate."""
        answer = self.session.get(f'https://127.0.0.1:{HTTPS}/applist', timeout=20)
        return answer.status_code == 200 and 'status_code="200"' in answer.text and '<AppTitle>' in answer.text


# What an installation must be.

class Test:
    def __init__(self, report, candidate, signed=False, without_xinput=False):
        self.report, self.check, self.step, self.signed = report, report.check, report.step, signed
        self.without_xinput = without_xinput
        [self.setup], [package] = candidate.glob('*setup-*.exe'), candidate.glob('*.zip')
        with zipfile.ZipFile(package) as archive:
            archive.extractall(report.folder.parent / 'package')
        [self.package] = (report.folder.parent / 'package').iterdir()
        # Not from the file's name, which says nothing about its programs.
        self.version = locked_version((self.package / 'licenses' / 'Cargo.lock').read_text(encoding='utf-8'))
        # Beside the package's DLLs, which it needs as the host does.
        self.probe = self.package / PROBE
        if (candidate / self.probe.name).is_file():
            shutil.copy2(candidate / self.probe.name, self.probe)
        else:
            self.probe = None
        self.driver_versions = {name: inf_version((self.package / inf).read_bytes()) for name, inf in INFS.items()}
        self.setup_logs = 0

    def logs(self):
        """The logs setup keeps, with when each was written."""
        folders = {pathlib.Path(tempfile.gettempdir()), pathlib.Path(r'C:\Windows\Temp'), pathlib.Path(r'C:\Windows\SystemTemp')}
        # A driver repair writes to the profile instead, over its last log.
        repair = PROFILE / 'logs' / 'driver-repair.log'
        return {(path, path.stat().st_mtime_ns) for path in
                [path for folder in folders for path in folder.glob('butterpollo-setup-*.log')]
                + [repair] * repair.is_file()}

    def new_logs(self, label, before):
        """Keeps the logs written since `before` and returns their text."""
        texts = []
        for path, _ in sorted(self.logs() - before):
            self.setup_logs += 1
            texts.append(path.read_text(encoding='utf-8', errors='replace'))
            shutil.copy2(path, self.report.folder / f'setup-{self.setup_logs:02}-{re.sub(r"[^a-z0-9]+", "-", label.lower())}.log')
        return '\n'.join(texts)

    def run_setup(self, label, start, clean=True, ok=(0,)):
        """Runs setup through `start`, which returns its exit code, and reads the log it wrote."""
        before, started = self.logs(), time.monotonic()
        code = start()
        took = time.monotonic() - started
        text = self.new_logs(label, before)
        detail = f'exit code {code}, {took:.0f} s'
        if code == 3010:
            detail += '; a restart is demanded: ' + ' / '.join(restart_reasons(text)[:12])
        elif code not in ok:
            detail += '; ' + ' / '.join(text.splitlines()[-6:])
        self.check(f'{label}: setup succeeds without a restart', code in ok, detail)
        self.check(f'{label}: setup kept a log', bool(text))
        if clean:
            problems = setup_problems(text)
            self.check(f'{label}: setup log is clean', not problems, problems[:12])
        return text

    def installed(self, label):
        """An installation of the candidate is whole."""
        for check in INSTALLED_CHECKS:
            with self.step(f'{label}: {check.__name__.replace("_", " ")}'):
                check(self, label)

    def xinput(self, label):
        """Whether the probe can read the controller through XInput too. If not, that alone fails."""
        missing = [path for path in XINPUT_FILES if not os.path.isfile(path)]
        if missing:
            name, why = f'{label}: XInput shows the controller to games', f"this Windows lacks {' and '.join(missing)}"
            if self.without_xinput:
                self.report.not_tested(name, why)
            else:
                self.check(name, False, f'not tested, {why}')
        return not missing

    def input(self, label, *options, older_driver=False):
        """Reads the input of all four virtual devices back, as another program. Drivers before 8.1 have no XInput."""
        if not self.probe:
            # Never a quiet gap: a run without it has not shown that controllers work.
            self.check(f'{label}: controller, keyboard, mouse and touchpad arrive', False,
                       'not tested, there is no installed_driver_probe.exe beside the candidate')
            return
        xinput = not older_driver and self.xinput(label)
        command = [str(self.probe), '--gamepad', SETTINGS['gamepad'], *(['--xinput'] if xinput else []), *options]
        lines, output = queue.Queue(), []
        errors = open(self.report.folder / f'probe-{re.sub(r"[^a-z0-9]+", "-", label.lower())}.log', 'w', encoding='utf-8')
        with errors, subprocess.Popen(command, cwd=self.package, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                      stderr=errors, text=True, encoding='utf-8', errors='replace') as probe:
            def read():
                for line in probe.stdout:
                    lines.put(line.rstrip())
                lines.put(None)
            threading.Thread(target=read, daemon=True).start()
            deadline = time.monotonic() + 300
            try:
                while (line := lines.get(timeout=max(.1, deadline - time.monotonic()))) is not None:
                    print(f'  {line}', flush=True)
                    output.append(line)
                    if line == 'READY':
                        print(f'  the driver ran in process {end_driver_process()}', flush=True)
                        probe.stdin.write('GONE\n')
                        probe.stdin.flush()
                code = probe.wait(timeout=30)
            except BaseException:
                probe.kill()
                raise
        said = [line for line in output if line != 'READY']
        self.check(f'{label}: controller, keyboard, mouse and touchpad arrive', code == 0 and said[-1:] == ['PASSED'],
                   said[-6:] or f'exit code {code}')


def end_driver_process():
    """Ends the process the gamepad driver runs in, which is the driver's alone, and returns its ID."""
    return powershell(r'''
        [Diagnostics.Process]::EnterDebugMode()
        $own = @(Get-Process WUDFHost | Where-Object { $_.Modules.ModuleName -contains 'rubylight_vgamepad.dll' })
        if ($own.Count -ne 1) { throw "$($own.Count) processes hold the gamepad driver" }
        $own[0].Kill()
        if (!$own[0].WaitForExit(10000)) { throw 'the driver process did not end' }
        $own[0].Id''').strip()


def service_runs(test, label):
    test.check(f'{label}: the service runs', (state := service()) == 'Running', state or 'no service')


def host_answers(test, label):
    found = wait_until('an answer from the host', host_version, 90)
    test.check(f'{label}: the host answers', found == test.version, f'{found}, expected {test.version}')


def files_are_the_candidates(test, label):
    # The version alone would not tell: a candidate keeps the published one's until the release.
    names = ['butterpollo.exe', 'butterpollo-service.exe', 'butterpollo-setup.exe', *INFS.values()]
    other = [name for name in names if sha256(INSTALL / name) != sha256(test.package / name)]
    test.check(f"{label}: the installed files are the candidate's", not other, other)


def both_devices_run(test, label):
    def settled():
        found = devices()
        return found if all(found.get(name, {}).get('status') == 'OK' for name in DEVICES) else None
    try:
        found = wait_until('both devices', settled, 60, 2)
    except TimeoutError:
        found = devices()
    for name, expected in test.driver_versions.items():
        device = found.get(name, {})
        test.check(f'{label}: the {name} device is started', device.get('status') == 'OK', device or 'no device')
        test.check(f"{label}: the {name} driver is the candidate's", device.get('version') == expected,
                   f"{device.get('version')}, expected {expected}")


def host_sees_the_display_driver(test, label):
    done = run([str(INSTALL / 'butterpollo.exe'), '--diagnostics'], cwd=INSTALL)
    found = json.loads(done.stdout)
    test.check(f'{label}: the host can use the display driver', found['virtual_display_driver'] is True,
               found['virtual_display_status'])


# As rust/core/session/src/private_files.rs has them.
PRIVATE = ('sunshine.conf', 'sunshine_state.json', 'sunshine_credentials.json', 'vibeshine_state.json',
           'hooks.json', 'work-windows-changes.json', 'workstation-accounts.json',
           'credentials', 'networks', 'backups', 'crashes')


def allowed(sddl):
    """Whom the access list of a security descriptor lets in."""
    access = re.search(r'D:[A-Z]*((?:\([^)]*\))*)', sddl)
    if not access:
        raise ValueError(f'no access list in {sddl}')
    entries = [entry.split(';') for entry in re.findall(r'\(([^)]*)\)', access[1])]
    return {entry[5] for entry in entries if entry[0] not in ('D', 'OD')}


def private_files_are_for_administrators(test, label):
    for name in (*PRIVATE, 'port.conf'):
        path = PROFILE / name
        if not path.exists():
            # Setup makes the folders; a host without the file has nothing to keep in it yet.
            test.check(f'{label}: {name} is there', path.suffix in ('.conf', '.json') and name != 'port.conf', path)
            continue
        found = allowed(powershell(f"(Get-Acl -LiteralPath '{path}').Sddl"))
        users = {'BU'} if name == 'port.conf' else set()
        test.check(f'{label}: {name} is for {"everybody" if users else "SYSTEM and administrators"}',
                   found == {'SY', 'BA'} | users, sorted(found))


INSTALLED_CHECKS = [service_runs, host_answers, files_are_the_candidates, both_devices_run,
                    host_sees_the_display_driver, private_files_are_for_administrators]


# The two runs.

DISPLAY_ADAPTERS = r'HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}'


def stand_in_graphics_card(key='0099', name='Intel(R) UHD Graphics 770', device=r'PCI\VEN_8086&DEV_4680'):
    """Setup installs only where it finds a graphics card with a video encoder. A runner has none, so one entry among
    the display adapters stands in for it. It changes nothing in setup, and the host does not read it."""
    for value, text in (('DriverDesc', name), ('MatchingDeviceId', device)):
        if code := as_system(['reg.exe', 'add', rf'{DISPLAY_ADAPTERS}\{key}', '/v', value, '/t', 'REG_SZ', '/d', text, '/f'], 60):
            raise RuntimeError(f'reg add ended with {code}')


@contextlib.contextmanager
def card_for(old):
    """The card a published setup accepts, while it runs. Before 8.0 that was none of Intel's: it wanted an AMD or NVIDIA
    entry and, in System32, its driver's encoder library, whose presence is all it looks at. Any other library of
    Windows stands in for that, and both go again before the candidate is judged."""
    if version(old) >= (8,):
        yield
        return
    library = SYSTEM32 / 'amfrt64.dll'
    if library.exists():
        raise RuntimeError(f'{library} is there already, so this is no PC without a graphics card')
    stand_in_graphics_card('0098', 'AMD Radeon RX 7900 XTX', r'PCI\VEN_1002&DEV_744C')
    shutil.copyfile(SYSTEM32 / 'version.dll', library)
    try:
        yield
    finally:
        library.unlink()
        if code := as_system(['reg.exe', 'delete', rf'{DISPLAY_ADAPTERS}\0098', '/f'], 60):
            raise RuntimeError(f'reg delete ended with {code}')


class Saved:
    """What a person saved through the console, and whether it is all still there."""

    def __init__(self, test, old):
        self.check, self.user, self.password = test.check, 'test', secrets.token_hex(16)
        # Without a sunshine.conf these versions save in a portable copy's profile; fresh() judges the candidate.
        said = run([str(INSTALL / 'butterpollo.exe'), '--creds', self.user, self.password], cwd=INSTALL).stdout.strip()
        # The first account, as a person creates it in the browser.
        console = Console(self.user, self.password, create=str(PROFILE).lower() not in said.lower())
        self.device = Device(test.report.folder.parent)
        console.post('/api/config', SETTINGS)
        self.device.pair(console, 'Update test phone')
        [paired] = [c for c in console.devices().values() if c['name'] == 'Update test phone']
        console.post('/api/clients/update', {'uuid': paired['uuid'], 'perm': 0x071f1f00})
        self.paired = console.devices()[paired['uuid']]
        self.check('the paired device reads the app list', self.device.reads_apps())
        console.post('/api/apps', {'name': 'Update test app', 'cmd': r'C:\Windows\System32\notepad.exe', 'index': -1})
        self.apps = self.listed(console)
        self.check('the app of its own is listed', 'Update test app' in dict(self.apps), self.apps)
        self.identity = tree(PROFILE / 'credentials')
        config = console.get('/api/config')
        self.check(f'{old} took the settings', all(str(config.get(k)) == v for k, v in SETTINGS.items()),
                   {k: config.get(k) for k in SETTINGS})

    @staticmethod
    def listed(console):
        return [(app.get('name'), app.get('cmd')) for app in console.get('/api/apps')['apps']]

    def kept(self, label):
        """Signs in with the same password and compares."""
        console = Console(self.user, self.password)
        config = console.get('/api/config')
        self.check(f'{label}: the settings are kept', all(str(config.get(k)) == v for k, v in SETTINGS.items()),
                   {k: config.get(k) for k in SETTINGS})
        kept = console.devices().get(self.paired['uuid'], {})
        self.check(f'{label}: the pairing and its permissions are kept',
                   all(kept.get(k) == self.paired[k] for k in ('name', 'perm')), kept or 'gone')
        self.check(f'{label}: the paired device still reads the app list', self.device.reads_apps())
        apps = self.listed(console)
        self.check(f'{label}: the apps are kept', apps == self.apps, f'{self.apps} to {apps}')
        now = tree(PROFILE / 'credentials')
        self.check(f"{label}: the host's own certificate and key are kept", {'cacert.pem', 'cakey.pem'} <= self.identity.keys()
                   and all(now.get(name) == self.identity[name] for name in ('cacert.pem', 'cakey.pem')), sorted(now))


def update_record():
    """What setup or the service last wrote about an update."""
    try:
        return json.loads((PROFILE / 'update-result.json').read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return {}


def end_update(test, label, what, happened):
    """Starts the update as the host does and ends setup, with all it started, as soon as `happened` says so."""
    ended, logs = queue.Queue(), test.logs()

    def setup():
        try:
            ended.put(as_system([test.setup, '--quiet', '--update', '--install-dir', INSTALL]))
        except Exception as error:
            ended.put(error)

    def now():
        if not ended.empty():
            raise RuntimeError(f'setup ended by itself: {ended.get()}')
        return happened()

    threading.Thread(target=setup, daemon=True).start()
    wait_until(what, now, 300, .02)
    # Its own exit code is no answer: a program setup started may have ended meanwhile, which it calls an error.
    run(['taskkill', '/f', '/t', '/im', test.setup.name], ok=None)
    code = ended.get(timeout=60)
    test.new_logs(label, logs)
    test.check(f'{label}: setup was ended before it was done', isinstance(code, int) and code != 0, code)


def old_version_is_back(test, label, old, files):
    """The service, started after a cut as Windows does then, puts the old version's program files back."""
    test.check(f'{label}: the service was stopped for it', (state := service()) == 'Stopped', state)
    powershell(f'Start-Service {SERVICE}')
    found = wait_until('an answer from the host', host_version, 120)
    test.check(f'{label}: {old} answers again', found == old, found)
    changed = differences(files, program_files(tree(INSTALL)))
    test.check(f"{label}: every program file is {old}'s again", not changed, changed)
    record = update_record()
    test.check(f'{label}: the record says what happened', record.get('phase') == 'rolled_back' and record.get('error'), record)
    return record


def cut_off(test, old, drivers):
    """Ends setup while it replaces the files, as a power cut would."""
    files = program_files(tree(INSTALL))
    # Setup writes every file anew, in order, and the first ones are the same in both versions: a cut there leaves
    # nothing to bring back. So it waits for one of those that are new or differ.
    change = [name for name, digest in tree(test.package).items() if files.get(name) != digest and name != PROBE]
    written = lambda: {path: (path.stat().st_mtime_ns, path.stat().st_ino) for path in map(INSTALL.joinpath, change)
                       if path.is_file()}
    first = written()

    def replacing():
        # Only looked at, not opened: an open record could keep setup from writing it.
        with contextlib.suppress(OSError):  # A file is being replaced at this moment.
            return written() != first

    end_update(test, 'Cut off', 'setup to replace the first file that changes', replacing)
    now, record = tree(INSTALL), update_record()
    changed = [name for name in differences(files, program_files(now)) if name in change]
    test.check('Cut off: it was in the middle', record.get('phase') == 'installing' and 0 < len(changed) < len(change),
               f'{record}, {len(changed)} files of the {len(change)} that change, half written: {half_replaced(now)}')
    old_version_is_back(test, 'Cut off', old, files)
    found = devices()
    test.check('Cut off: both devices are as before', found == drivers, f'{drivers} to {found}')


def driver_in_use(instance):
    """A device's driver version, and whether the device runs. At once, where devices() takes a second."""
    import winreg
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, rf'SYSTEM\CurrentControlSet\Enum\{instance}') as key:
        driver = winreg.QueryValueEx(key, 'Driver')[0]
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, rf'SYSTEM\CurrentControlSet\Control\Class\{driver}') as key:
        number = winreg.QueryValueEx(key, 'DriverVersion')[0]
    manager, node, status, problem = ctypes.windll.cfgmgr32, ctypes.c_ulong(), ctypes.c_ulong(), ctypes.c_ulong()
    started = manager.CM_Locate_DevNodeW(ctypes.byref(node), ctypes.c_wchar_p(instance), 0) == 0 \
        and manager.CM_Get_DevNode_Status(ctypes.byref(status), ctypes.byref(problem), node, 0) == 0 \
        and bool(status.value & 0x8)  # DN_STARTED
    return number, started


def cut_off_at_the_drivers(test, old, drivers):
    """Ends setup once it has replaced a driver. The service puts back the program files, not that driver."""
    label, files, since = 'Cut off at the drivers', program_files(tree(INSTALL)), {}
    for name, device in drivers.items():
        found = driver_in_use(device['instance'])
        test.check(f'{label}: the {name} driver is read right', found == (device['version'], True), found)

    def replaced():
        for name, device in drivers.items():
            number, started = None, False
            with contextlib.suppress(OSError):  # Windows is replacing it at this moment.
                number, started = driver_in_use(device['instance'])
            if not started or number == device['version']:
                since.pop(name, None)
            # Half a second, so that it is the new one that runs, not the old one about to stop.
            elif time.monotonic() - since.setdefault(name, time.monotonic()) > .5:
                return True
        return False

    end_update(test, label, 'setup to replace a driver', replaced)
    record = update_record()
    test.check(f'{label}: the record said so beforehand', record.get('phase') == 'installing'
               and record.get('drivers_started') is True, record)
    record = old_version_is_back(test, label, old, files)
    # Whichever driver Windows ended up with, the PC works with it, and with the older host.
    try:
        found = wait_until('both devices', lambda: (d := devices()).keys() == DEVICES.keys()
                           and all(x['status'] == 'OK' for x in d.values()) and d, 90, 2)
    except TimeoutError:
        found = devices()
    versions = {name: device['version'] for name, device in found.items()}
    changed = [name for name in DEVICES if versions.get(name) != drivers[name]['version']]
    # The older host shows only the error. From 8.1 on it adds what this mark means.
    test.check(f'{label}: the record tells that the drivers may be newer', changed and record.get('drivers_started') is True,
               f'{record}, drivers {versions}, changed: {changed}')
    test.check(f'{label}: both devices are started', found.keys() == DEVICES.keys()
               and all(device['status'] == 'OK' for device in found.values()), found)
    test.input(label, older_driver='gamepad' not in changed and not newer(old, '8.0.2'))


def update(test, old_setup):
    check, step = test.check, test.step
    old = old_version(old_setup.name)
    with step('Setup and its graphics card check', needed=True):
        check(f'{old} setup is the published file', sha256(old_setup) == OLD[old], sha256(old_setup))
        stand_in_graphics_card()
    with step(f'Install {old}', needed=True):
        # A restart it asks for on a fresh PC is no fault of the update.
        with card_for(old):
            first_log = test.run_setup(f'Install {old}', lambda: run([str(old_setup), '--quiet'], 420, ok=None).returncode,
                                       clean=False, ok=(0, 3010))
        check(f'{old} answers', wait_until(old, host_version, 90) == old, host_version())
        before = wait_until('both drivers', lambda: (d := devices()).keys() == DEVICES.keys() and d, 60, 2)
        check(f'both {old} devices are started', all(d['status'] == 'OK' for d in before.values()), before.values())
        # build.ps1 numbers the drivers by the hour, so a build soon after a release may bear the release's number.
        same = [name for name, device in before.items() if device['version'] == test.driver_versions[name]]
        check(f"the candidate's drivers have another number than {old}'s", not same,
              f'both were built within the same hour, {test.driver_versions}: build the candidate again')
        driver_signers(test.report.folder, 'old')
        old_publishers = publishers()
    with step('Settings, a pairing and a gamepad choice', needed=True):
        saved = Saved(test, old)
    with step('An update cut off in the middle'):
        cut_off(test, old, before)
        saved.kept('Cut off')
    with step('An update cut off at the drivers'):
        cut_off_at_the_drivers(test, old, before)
        saved.kept('Cut off at the drivers')
    old_log = host_log()
    started = utc()
    with step('Update', needed=True):
        test.run_setup('Update', lambda: as_system([test.setup, '--quiet', '--update', '--install-dir', INSTALL]))
        record = update_record()
        check('the update is recorded as installed', record.get('phase') == 'installed' and not record.get('error')
              and not record.get('warning') and not record.get('drivers_failed'), record)
        half = half_replaced(tree(INSTALL))
        check('nothing half written is left of the updates that were cut off', not half, half)
    test.installed('Update')
    with step('Both driver versions rose'):
        after = devices()
        for name in DEVICES:
            was, now = before[name]['version'], after[name]['version']
            check(f'the {name} driver rose', rose(old, name, was, now, test.driver_versions[name]), f'{was} to {now}')
        if test.signed:
            check(f"both drivers keep {old}'s publisher", publishers() == old_publishers, f'{old_publishers} to {publishers()}')
    with step(f'What {old} saved is kept'):
        saved.kept('Update')
        driver_signers(test.report.folder, 'updated')
    with step('A second run of setup changes nothing'):
        state = lambda: (snapshot(), tree(INSTALL), devices(), config_files())
        # What a person or the host saved. The rest of the profile is logs, caches and records of the run itself.
        config_files = lambda: {name: digest for name, digest in tree(PROFILE).items()
                                if name in ('sunshine.conf', 'apps.json') or name.startswith('credentials')}
        first = state()
        test.run_setup('Second run', lambda: as_system([test.setup, '--quiet', '--update', '--install-dir', INSTALL]))
        host_answers(test, 'Second run')
        both_devices_run(test, 'Second run')
        second = state()
        # An unsigned package is signed on the PC with a new certificate at each run, so for these builds the
        # certificates and the package's own number may change. A release's drivers are signed already.
        resigned = () if test.signed else ('certificates', 'packages')
        kinds = {kind: [f'-{item}' for item in sorted(set(first[0][kind]) - set(second[0][kind]))]
                 + [f'+{item}' for item in sorted(set(second[0][kind]) - set(first[0][kind]))] for kind in first[0]}
        for kind in resigned:
            print(f'::notice::second run, {kind}: {kinds[kind] or "unchanged"}')
            check(f'the second run leaves as many {kind}', len(first[0][kind]) == len(second[0][kind]), kinds[kind])
        other = {kind: items for kind, items in kinds.items() if items and kind not in resigned}
        check('the second run changes nothing else on the PC', not other, other)
        check('the second run leaves the program files', first[1] == second[1], differences(first[1], second[1]))
        check('the second run leaves the devices', first[2] == second[2], f'{first[2]} to {second[2]}')
        check('the second run leaves settings, apps and certificates', first[3] == second[3], differences(first[3], second[3]))
        saved.kept('Second run')
        driver_signers(test.report.folder, 'second')
    with step('Input arrives'):
        test.input('After the update')
    with step('The gamepad device restarts while in use'):
        test.input('Restart in use', '--restart')
        both_devices_run(test, 'After the restart in use')
    with step('--repair-drivers brings removed devices back'):
        for found in devices().values():
            run(['pnputil', '/remove-device', found['instance']])
        check('both devices are gone', not devices(), devices())
        # The service's own call, which it would make a minute later.
        test.run_setup('Repair drivers', lambda: as_system([INSTALL / 'uninstall.exe', '--repair-drivers']))
        test.installed('Repair drivers')
        test.input('After --repair-drivers')
    with step('--repair'):
        test.run_setup('Repair', lambda: run([str(INSTALL / 'uninstall.exe'), '--repair', '--quiet'], 420, ok=None).returncode)
        test.installed('Repair')
    with step('The host log is clean'):
        known = [line.split(' ', 1)[1] for line in host_problems(old_log, expected=())]
        problems = host_problems(host_log(), started, known)
        check('nothing new in the host log since the update', not problems, problems[:12])
    with step(f"{old}'s installer changes nothing while the newer version is there"):
        if newer(test.version, old):
            files = tree(INSTALL)
            logs = test.logs()
            with card_for(old):
                code = run([str(old_setup), '--quiet'], 420, ok=None).returncode
            text = test.new_logs('Refused', logs)
            check('the older installer refuses', code not in (0, 3010) and 'is newer than this installer' in text,
                  f"exit code {code}; {' / '.join(text.splitlines()[-4:])}")
            check('the older installer leaves the program files', files == tree(INSTALL), differences(files, tree(INSTALL)))
            check('the newer version still answers', host_version() == test.version, host_version())
        else:
            print(f'::notice::the candidate is still called {test.version}, so {old} is not older: its refusal is not tested')
    with step('Uninstall keeps settings and drivers'):
        entry = powershell(r"(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Butterpollo').QuietUninstallString").strip()
        test.run_setup('Uninstall', lambda: run(entry, 420, ok=None).returncode, clean=False)
        # The running uninstaller cannot delete itself: a command it leaves behind does, two seconds later.
        with contextlib.suppress(TimeoutError):
            wait_until('the program folder to go', lambda: not INSTALL.exists(), 30)
        left = [str(path.relative_to(INSTALL)) for path in INSTALL.rglob('*')] if INSTALL.exists() else []
        check('the program folder is gone', not INSTALL.exists(), left[:20])
        check('the service is gone', not service(), service())
        check('no host answers', host_version() is None)
        text = (PROFILE / 'sunshine.conf').read_text(encoding='utf-8')
        check('the settings stay', all(re.search(rf'(?m)^{k}\s*=\s*{v}\s*$', text) for k, v in SETTINGS.items()))
        check('the drivers stay', devices().keys() == DEVICES.keys(), list(devices()))
    with step(f'Back to {old}'):
        with card_for(old):
            text = test.run_setup(f'Back to {old}', lambda: run([str(old_setup), '--quiet'], 420, ok=None).returncode,
                                  clean=False, ok=(0, 3010))
        # What it said on the fresh PC too is the PC's or its own, not the way back's.
        known = {shape(line) for line in setup_problems(first_log)}
        problems = [line for line in setup_problems(text) if shape(line) not in known]
        check(f"Back: {old}'s setup warns of nothing it did not warn of at first", not problems, problems[:12])
        found = wait_until('an answer from the host', host_version, 90)
        check(f'Back: {old} answers', found == old, found)
        found = wait_until('both drivers', lambda: (d := devices()).keys() == DEVICES.keys() and d, 60, 2)
        for name in DEVICES:
            check(f"Back: the {name} device runs with {old}'s driver", found[name]['status'] == 'OK'
                  and found[name]['version'] == before[name]['version'], f"{found[name]}, before {before[name]['version']}")
        saved.kept('Back')
        test.input('Back', older_driver=not newer(old, '8.0.2'))


def portable(test, label, profile, start, stop):
    """The package runs from its folder: it answers, keeps to its own profile and installs nothing."""
    before = snapshot()
    start()
    try:
        found = wait_until('the portable host', host_version, 90)
        test.check(f'{label}: the host answers', found == test.version, found)
        test.check(f'{label}: it uses its own profile', (profile / 'logs' / 'butterpollo.log').is_file(), profile)
        problems = host_problems(host_log(profile), levels=('ERROR',))
        test.check(f'{label}: no errors in its log', not problems, problems[:12])
    finally:
        stop()
        with contextlib.suppress(OSError):
            shutil.copy2(profile / 'logs' / 'butterpollo.log', test.report.folder / f'host-{label.split()[-1]}.log')
    wait_until('the portable host to stop', lambda: host_version() is None, 30)
    left = [item for item in leftovers(before, snapshot()) if not item.startswith(('files', 'tasks'))]
    test.check(f'{label}: it installs nothing', not left, left)


def fresh(test):
    check, step = test.check, test.step
    stop, folder = lambda: run(['taskkill', '/f', '/t', '/im', 'butterpollo.exe'], ok=None), PORTABLE
    with step('Portable as a standard user'):
        shutil.copytree(test.package, folder)
        user = StandardUser()
        portable(test, 'Portable as a standard-user', user.profile,
                 lambda: user.start(folder / 'butterpollo.exe', '--no-tray', folder), stop)
    with step('Portable as an administrator'):
        # A config folder beside the program keeps the profile there.
        (folder / 'config').mkdir()
        start = lambda: subprocess.Popen([str(folder / 'butterpollo.exe'), '--no-tray'], cwd=folder, stdin=subprocess.DEVNULL,
                                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        portable(test, 'Portable as an administrator', folder / 'config', start, stop)
    with step('Fresh installation', needed=True):
        stand_in_graphics_card()
        before = snapshot()
        test.run_setup('Install', lambda: run([str(test.setup), '--quiet'], 420, ok=None).returncode)
    test.installed('Install')
    with step('Input arrives'):
        test.input('After a fresh installation')
    with step('--creds sets the sign-in'):
        # Before any setting is saved, as after forgetting what was typed in the browser.
        password, saved = secrets.token_hex(16), (PROFILE / 'sunshine.conf').is_file()
        said = run([str(INSTALL / 'butterpollo.exe'), '--creds', 'test', password], cwd=INSTALL).stdout.strip()
        check("--creds saves in the installed host's profile", str(PROFILE).lower() in said.lower(),
              f'{said} (a sunshine.conf was there: {saved})')
        check('the console takes the new sign-in', bool(Console('test', password).get('/api/config')))
    with step('The host log has no errors'):
        problems = host_problems(host_log(), levels=('ERROR',))
        check('no errors in the host log', not problems, problems[:12])
        shutil.copy2(PROFILE / 'logs' / 'butterpollo.log', test.report.folder / 'host-installed.log')
    with step('Uninstall leaves nothing'):
        test.run_setup('Uninstall', lambda: run(
            [str(test.setup), '--uninstall', '--quiet', '--factory-reset', '--remove-drivers'], 420, ok=None).returncode)
        wait_until('the program folder to go', lambda: not INSTALL.exists(), 60)
        left = leftovers(before, snapshot())
        for key in (item.split(': ', 1)[1] for item in left if item.startswith('registry: ')):
            print(f'what {key} holds:', run(['reg', 'query', key, '/s'], ok=None).stdout.split() or 'nothing, it is empty')
        check('nothing is left of the installation', not left, left)


RAW_INPUT_DEAD = (
    "Windows' gamepad filter may be the reason, not the driver: it gives a controller's reports only to the process "
    'whose number it keeps, and that can be one of a session that has closed. Then no virtual controller reaches Raw '
    'Input on this PC, with older drivers neither, while XInput still works. Rubylight repairs that at its start and '
    'before each controller, so its log says whether it could. The check stays failed.')


def input_only(test):
    """Reads input back through the drivers this PC has, which must be the candidate's."""
    with test.step("The installed drivers are the candidate's", needed=True):
        both_devices_run(test, 'This PC')
    with test.step('Input arrives'):
        test.input('This PC')
        if 'Controller: nothing arrived' in test.report.rows[-1][2]:
            print(f'::notice::{RAW_INPUT_DEAD}', flush=True)
    with test.step('The gamepad device restarts while in use'):
        test.input('Restart in use', '--restart')
        both_devices_run(test, 'After the restart in use')


def collect(folder):
    """What a failure needs: the host's and setup's logs and what Windows says about the drivers. No pairing keys."""
    for path in (PROFILE / 'logs').glob('*.log*'):
        with contextlib.suppress(OSError):
            shutil.copy2(path, folder / f'profile-{path.name}')
    with contextlib.suppress(OSError):
        text = pathlib.Path(r'C:\Windows\INF\setupapi.dev.log').read_bytes()[-2_000_000:]
        (folder / 'setupapi.dev.log').write_bytes(text)
    for name, command in {
        'drivers.txt': ['pnputil', '/enum-drivers'],
        'devices.txt': ['pnputil', '/enum-devices', '/connected', '/ids', '/drivers'],
        'sessions.txt': ['query', 'session'],
        'driver-events.txt': ['wevtutil', 'qe', 'System', '/c:200', '/rd:true', '/f:text',
                              "/q:*[System[Provider[@Name='Microsoft-Windows-DriverFrameworks-UserMode' or "
                              "@Name='Microsoft-Windows-Kernel-PnP' or @Name='Service Control Manager']]]"],
    }.items():
        with contextlib.suppress(OSError, subprocess.TimeoutExpired):
            (folder / name).write_text(run(command, 60, ok=None).stdout, encoding='utf-8')


# Which commit needs it.

def api(path, pick, repository=None):
    repository = repository or os.environ.get('GITHUB_REPOSITORY', 'RamazanKara/Rubylight')
    done = run(['gh', 'api', '-X', 'GET', f'repos/{repository}/{path}', '--jq', pick, '-F', 'per_page=100'])
    return [json.loads(line) for line in done.stdout.splitlines() if line]


def changed_since(base, commit):
    """The files in WATCHED that differ between two commits, None if git cannot say."""
    changed = run(['git', 'diff', '--name-only', '--no-renames', base, commit], ok=None)
    return None if changed.returncode else watched(changed.stdout.splitlines())


def passing(query):
    """The commits of Rubylight Windows' newest runs that passed this test."""
    # A pull request brings its own workflow, whose jobs could have any name.
    runs = api(f'actions/workflows/rust-windows.yml/runs?status=success&{query}',
               '.workflow_runs[] | select(.event == "push" or .event == "workflow_dispatch") | {id, sha: .head_sha} | tojson')
    for found in runs[:20]:
        if tested(api(f"actions/runs/{found['id']}/jobs", '.jobs[] | {name, conclusion} | tojson')):
            yield found['sha']


def needed():
    """For the workflow: whether anything in WATCHED changed since the last commit of this branch that passed."""
    base = next(passing(f"event=push&branch={os.environ['GITHUB_REF_NAME']}"), None)
    files = base and changed_since(base, 'HEAD')
    if files is None:
        answer, why = True, 'no earlier commit of this branch passed it'
    else:
        answer, why = bool(files), f"{len(files)} setup, service or driver files changed since {base[:10]}: {', '.join(files[:8])}"
    print(f"::notice::driver update test {'runs' if answer else 'is skipped'}: {why}")
    with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as out:
        out.write(f'needed={str(answer).lower()}\n')


def passed(commit):
    """Before a release: whether this commit's setup, service and drivers went through every part."""
    commit = run(['git', 'rev-parse', '--verify', f'{commit}^{{commit}}']).stdout.strip()
    for base in dict.fromkeys([*passing(f'head_sha={commit}'), *passing('')]):
        files = changed_since(base, commit)
        if files == []:
            print(f'the driver update test passed for {base}' + ('' if base == commit else
                  f', and no setup, service or driver file differs in {commit}'))
            print("XInput is a step of its own on a real PC (release-prep skill): GitHub's Windows may lack it")
            return 0
        print(f"{base} passed, but {'git does not have it' if files is None else f'{len(files)} files differ: ' + ', '.join(files[:8])}")
    print(f'NOT PASSED: no run has tested the setup, service and drivers of {commit}. '
          f'Start one: gh workflow run rust-windows.yml --ref <branch at this commit>')
    return 1


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('what', choices=['update', 'fresh', 'input', 'needed', 'passed'])
    parser.add_argument('commit', nargs='?')
    parser.add_argument('--candidate', type=pathlib.Path)
    parser.add_argument('--old', type=pathlib.Path)
    parser.add_argument('--signed', action='store_true')
    parser.add_argument('--without-xinput', action='store_true')
    args = parser.parse_args()
    # A runner's pipe is not UTF-8, and a driver's or Windows' text must not end the run.
    sys.stdout.reconfigure(encoding='utf-8', errors='replace')
    if (args.what == 'passed') != bool(args.commit):
        parser.error('passed needs a commit, and nothing else takes one')
    if args.what == 'passed':
        return passed(args.commit)
    if args.what == 'needed':
        needed()
        return 0
    if args.what == 'input':
        if os.name != 'nt' or not args.candidate or args.old or args.signed or args.without_xinput:
            parser.error('input needs Windows and --candidate, and takes nothing else: XInput is what it is for')
    elif os.name != 'nt' or os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted':
        parser.error('it installs drivers, certificates and an account: only a GitHub-hosted Windows runner may run it')
    if not args.candidate or (args.what == 'update') != bool(args.old):
        parser.error('it needs --candidate, and --old for the update')
    if not ctypes.windll.shell32.IsUserAnAdmin():
        parser.error('it needs an administrator')
    # PowerShell 7's module path, which a step's shell passes on, hides Windows PowerShell's own modules from
    # setup's driver scripts. A PC where setup starts from Explorer or the service does not have it.
    os.environ.pop('PSModulePath', None)
    work = tempfile.mkdtemp(prefix='rubylight-input-') if args.what == 'input' else os.environ['RUNNER_TEMP']
    report = Report(pathlib.Path(work) / 'driver-update' / 'evidence')
    try:
        with report.step('This PC and the candidate', needed=True):
            print(run(['cmd', '/c', 'ver']).stdout, run(['query', 'session'], ok=None).stdout)
            test = Test(report, args.candidate.resolve(), args.signed, args.without_xinput)
            print(f'candidate {test.version} in {test.setup.name}, drivers {test.driver_versions}')
            if args.signed:
                catalogs = [(test.package / inf).with_suffix('.cat') for inf in INFS.values()]
                unsigned = signature_problems([test.setup, *catalogs])
                report.check('setup and both drivers of this release are signed', not unsigned, unsigned)
        if args.what == 'input':
            input_only(test)
        elif args.what == 'update':
            update(test, args.old.resolve())
        else:
            fresh(test)
    except Stop as stopped:
        report.check(f'the rest of the run after "{stopped}"', False, 'not run')
    finally:
        if args.what != 'input':
            collect(report.folder)
        code = report.finish()
        print('PASSED' if code == 0 else 'FAILED', report.folder, flush=True)
    return code


if __name__ == '__main__':
    sys.exit(main())
