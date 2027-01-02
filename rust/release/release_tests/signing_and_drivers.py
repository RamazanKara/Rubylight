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

class Signing(unittest.TestCase):
    """The workflow, rust/release/sign-artifacts.ps1 and .signpath/ agree."""

    def setUp(self):
        self.workflow = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        self.configurations = {path.stem: ET.parse(path).getroot() for path in (ROOT / '.signpath').glob('*.xml')}

    def requests(self):
        """Each SignPath step's inputs, by artifact configuration slug."""
        steps = re.findall(r'(?ms)^        uses: SignPath/github-action-submit-signing-request@\w+\n(.*?)(?=^      - )', self.workflow)
        self.assertTrue(steps)
        return {re.search(r'artifact-configuration-slug: (\S+)', step)[1]: step for step in steps}

    def test_the_nvidia_component_is_never_signed(self):
        # NVIDIA's proprietary NGX library and runtime DLLs stay out of every
        # signed file (docs/code-signing-policy.md): their job never calls
        # SignPath, and neither sign-artifacts.ps1 nor .signpath names them.
        job = re.search(r'(?ms)^  nvidia:\n(.*?)(?=^  \S)', self.workflow)[1]
        self.assertIn('.\\rust\\build.ps1 -FetchDependencies -Nvidia -TargetDirectory', job)
        for word in ('SignPath', 'sign-artifacts', 'SIGNPATH', '-Package'):
            self.assertNotIn(word, job)
        script = (ROOT / 'rust/release/sign-artifacts.ps1').read_text(encoding='utf-8')
        self.assertIn("$distribution = Join-Path $TargetDirectory 'butterpollo-rust-release'", script)
        for name in ('nvngx', 'truehdr', 'nvidia'):
            self.assertNotIn(name, script.lower())
            for slug, root in self.configurations.items():
                for include in root.iter(f'{NS}include'):
                    self.assertNotIn(name, include.get('path').lower(), slug)
        # The signed host and installer carry none of it: -Nvidia builds only
        # the component's archive, and the package has no NVIDIA flavour.
        build = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        self.assertNotIn('nvidia-proprietary', build)
        component = re.search(r'(?ms)^if \(\$Nvidia\) \{\n(.*?)^\}\n', build)[1]
        self.assertIn('rubylight-nvidia-component-$version.zip', component)
        self.assertIn('    return\n', component)
        host = build[build.index(component) + len(component):]
        for name in ('nvngx', 'truehdr', 'NVIDIA_RTX_Video_SDK_License'):
            self.assertNotIn(name, host)
        package = (ROOT / 'rust/release/package.ps1').read_text(encoding='utf-8')
        self.assertNotIn('nvidia', package.lower())
        # The archive holds NVIDIA's files exactly as the host pins them.
        self.assertIn("rust\\core\\media-policy\\src\\nvidia_component.rs", component)
        self.assertIn('is not the file nvidia_component.rs pins', component)

    def test_the_release_never_waits_on_the_nvidia_component(self):
        # An NGC outage or a failed NVIDIA job only delays its files: publish
        # neither needs nor downloads them, and nvidia-assets attaches them to
        # the release publish made, without signing anything.
        job = lambda name: re.search(rf'(?ms)^  {name}:\n(.*?)(?=^  \S)', self.workflow)[1]
        publish = job('publish')
        self.assertIn('    needs: [tag, checks, windows, linux-package, installed, certum]\n', publish)
        self.assertNotIn('nvidia', publish)
        self.assertNotIn('nvidia', job('certum').split('steps:')[0])
        assets = job('nvidia-assets')
        self.assertIn('    needs: [tag, nvidia, publish]\n', assets)
        self.assertIn("needs.publish.result == 'success'", assets)
        # Nothing of NVIDIA's is published until the repository variable says
        # so; the nvidia job still builds and keeps its artifact.
        step = re.search(r'(?ms)- name: Attach the NVIDIA component\n(.*?)(?=^      - |\Z)', assets)[1]
        self.assertIn("if: ${{ vars.PUBLISH_NVIDIA_BUILD == 'true' && ", step)
        self.assertIn('-n butterpollo-rust-windows-x64-nvidia', step)
        self.assertIn('rubylight-nvidia-component-$VERSION.zip', step)
        nvidia = job('nvidia')
        self.assertNotIn('PUBLISH_NVIDIA_BUILD', nvidia)
        self.assertIn('name: butterpollo-rust-windows-x64-nvidia', nvidia)
        self.assertIn('rubylight-nvidia-component-*.zip', nvidia)
        for word in ('SignPath', 'sign-artifacts', 'SIGNPATH', 'gh release create'):
            self.assertNotIn(word, assets)

    def test_the_former_nvidia_installer_alias_is_gone(self):
        # The legacy rubylight-nvidia-setup alias for 4.3.2-4.4.0 hosts is no
        # longer built or uploaded, and the updater still accepts only current names.
        self.assertNotIn('rubylight-nvidia-setup', self.workflow)
        script = (ROOT / 'rust/release/sign-local.ps1').read_text(encoding='utf-8')
        self.assertNotIn('rubylight-nvidia-setup', script)
        updater = (ROOT / 'rust/host/stream/src/updater/release.rs').read_text(encoding='utf-8')
        self.assertIn('const INSTALLERS: &[&str] = &["rubylight-setup", "butterpollo-setup"];', updater)

    def test_local_signing_holds_the_release_as_a_draft(self):
        # With LOCAL_SIGNING the maintainer signs on their PC (sign-local.ps1),
        # so publish must never make the unsigned files public; SignPath wins.
        publish = re.search(r'(?ms)^  publish:\n(.*?)(?=^  \S)', self.workflow)[1]
        self.assertIn("LOCAL_SIGNING: ${{ vars.LOCAL_SIGNING == 'true' && vars.CERTUM_SIGNING != 'true' && needs.tag.outputs.sign != 'true' }}", publish)
        self.assertRegex(publish, r'if \[\[ \$LOCAL_SIGNING == true \]\]; then\n\s+flags\+=\(--draft\)')
        script = (ROOT / 'rust/release/sign-local.ps1').read_text(encoding='utf-8')
        # The SignPath order through the same phases: binaries, the catalog made
        # from the signed driver DLL, then the installer rebuilt from them.
        order = ["'CheckMetadata'", "'StageBinaries'", "'ApplyBinaries'", "'StageDriver'", "'ApplyDriver'",
                 "'package.ps1') -Distribution", "'ApplyInstaller'", 'gh release upload', '--draft=false']
        positions = [script.index(step) for step in order]
        self.assertEqual(positions, sorted(positions))
        self.assertIn('if (!$release.isDraft -and !$NoUpload)', script)
        self.assertTrue(script.splitlines()[0].startswith('#Requires -Version 7'))

    def test_certum_signing_fails_closed_and_keeps_the_secrets_in_one_job(self):
        # CI signs with the Certum certificate in the Signing check only. A release's certum job takes
        # those files (signed_files.py) and never logs in; with CERTUM_SIGNING on, publish ships no others.
        def job(name):
            return re.search(rf'(?ms)^  {name}:\n(.*?)(?=^  \S)', self.workflow)[1]
        certum = job('certum')
        self.assertIn("vars.CERTUM_SIGNING == 'true'", certum)
        self.assertIn("needs.tag.outputs.sign != 'true'", certum)
        for word in ('secrets.CERTUM', 'certum-login', 'sign-local.ps1 -', 'environment: release-signing'):
            self.assertNotIn(word, self.workflow)
        steps = ['signed_files.py take --build $env:BUILD --commit $env:GITHUB_SHA --version $env:VERSION --out signed\n',
                 'sign-artifacts.ps1 -Phase CheckSigned ', 'upload-artifact@', 'name: rubylight-signed\n']
        self.assertEqual([certum.count(step) for step in steps], [1] * 4)
        self.assertEqual(sorted(steps, key=certum.index), steps)
        self.assertNotIn('if: always()', certum)
        self.assertIn('BUILD: ${{ needs.tag.outputs.run }}\n', certum)
        # The binaries, both catalogs with what they cover, and the installer.
        phase = (ROOT / 'rust/release/sign-artifacts.ps1').read_text(encoding='utf-8').split("($Phase -eq 'CheckSigned') {")[1].split('} elseif')[0]
        self.assertEqual((phase.count('Assert-Publisher '), phase.count('Assert-Covered ')), (3, 1))
        publish = job('publish')
        self.assertIn('needs: [tag, checks, windows, linux-package, installed, certum]', publish)
        self.assertIn("(vars.CERTUM_SIGNING != 'true' || needs.tag.outputs.sign == 'true' || needs.certum.result == 'success')", publish)
        self.assertIn("CERTUM_SIGNED: ${{ needs.certum.result == 'success' }}", publish)
        self.assertIn('gh run download "$GITHUB_RUN_ID" -n rubylight-signed -D out', publish)
        self.assertIn("vars.CERTUM_SIGNING != 'true'", publish.split('LOCAL_SIGNING:')[1].split('\n')[0])
        check = (ROOT / '.github/workflows/signing-check.yml').read_text(encoding='utf-8')
        # By hand only, and its files are kept only when asked, for a version not released
        # yet, after the signatures were checked, under a name nobody takes for a release.
        self.assertIn("on:\n  workflow_dispatch:\n    inputs:\n      keep:\n", check)
        self.assertIn('type: boolean\n        default: false\n', check)
        self.assertNotIn('gh release', check)
        policy = yaml.safe_load(check)
        self.assertEqual(policy['permissions'], {'contents': 'read', 'actions': 'read'})
        for job in policy['jobs'].values():
            self.assertNotIn('permissions', job)
        self.assertNotIn('PRETRIAGE', str(policy['jobs']['sign']))
        self.assertNotIn('contents: write', check.split('  sign:\n', 1)[1])
        turn = policy['jobs']['turn']
        self.assertEqual(turn['if'], "github.ref == 'refs/heads/main'")
        self.assertNotIn('environment', turn)
        app = turn['steps'][1]['with']
        self.assertEqual((app['repositories'], app['permission-contents']), ('nightjar', 'write'))
        self.assertEqual([k for k in app if k.startswith('permission-')], ['permission-contents'])
        # Everything that can refuse comes before the login, and right before it the looks at Nightjar's runs and at failed logins.
        order = ['signed_files.py before-signing @asked\n', 'is released already',
                 'run: python rust/release/signed_files.py others\n      # A beta',
                 "run: python client/scripts/signing_logins.py --turn @(if ($env:KEEP -ne 'true') { '--run', $env:GITHUB_RUN_ID })\n"
                 '      - name: Log in to SimplySign\n']
        self.assertEqual(sorted(order, key=check.index), order)
        self.assertIn("if ($env:KEEP -eq 'true') { '--keep' }", check)
        self.assertIn('concurrency:\n  group: signing-check\n  cancel-in-progress: false\n  queue: max\n', check)
        self.assertEqual(check.count('upload-artifact@'), 1)
        kept = check.split('- name: Check the signatures')[1].split('upload-artifact@')[1]
        self.assertIn('        if: inputs.keep\n', kept)
        self.assertIn('name: signed-files-before-release-${{ env.BUILD }}\n', kept)
        self.assertIn('path: ${{ runner.temp }}/certum/out/\n', kept)
        self.assertIn('retention-days: 7\n', kept)
        self.assertEqual(check.count('secrets.CERTUM_TOTP_SECRET'), 1)
        self.assertIn('    environment: release-signing\n', check)
        self.assertIn('.\\client\\scripts\\certum-login.ps1\n', check)
        self.assertIn('.\\rust\\release\\sign-local.ps1 -Tag "v$env:VERSION" -From unsigned -NoUpload', check)
        login = (ROOT / 'client/scripts/certum-login.ps1').read_text(encoding='utf-8')
        # Wrong codes lock the account: Enter is the only key ever pressed, once, outside any loop, right after
        # both fields read back right, and never on the way of -FillOnly. No caller can ask for more.
        self.assertEqual(re.findall(r'SendKeys\b.*', login), ["SendKeys('{ENTER}')"])
        self.assertIn("\ntry { Set-Login } catch { Write-Screen; throw }\nWrite-Host 'Sending the login'\n$shell.SendKeys('{ENTER}')\n", login)
        fill_only = re.search(r'(?ms)^if \(\$FillOnly\) \{\n    # Any other window.*?^\}\n', login)
        self.assertTrue(fill_only[0].endswith('    return\n}\n'))
        self.assertLess(fill_only.end(), login.index("SendKeys('{ENTER}')"))
        # Made-up values never meet SimplySign with a network, nor the account's secrets.
        self.assertLess(login.index('\nif ($FillOnly) { Block-Network }\n'), login.index('msiexec.exe'))
        self.assertIn("throw '-FillOnly takes made-up values only: run it without the account'", login)
        nightjar = (ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8')
        # The same from Nightjar's side: its own logins wait in line, none pushes another out, and Rubylight's stops them.
        signing = re.search(r'(?ms)^  sign-windows:\n(.*?)(?=^  \S)', nightjar)[1]
        self.assertIn('    concurrency:\n      group: simplysign-login\n      cancel-in-progress: false\n      queue: max\n', signing)
        self.assertRegex(signing, r"run: python scripts/signing_logins.py --legacy-host\n"
                                  r"      - name: The beta can still be published\n        if: github.ref_type == 'tag' && contains\(github.ref_name, '-beta.'\)\n        env:\n"
                                  r"          GH_TOKEN: .*\n        run: python scripts/beta_ready.py \$env:GITHUB_REF_NAME \$env:GITHUB_SHA\n"
                                  r"      - name: No failed login that nobody cleared\n        if: \$\{\{ env.SIGN == 'true' \}\}\n        env:\n"
                                  r"          GH_TOKEN: .*\n        run: python scripts/signing_logins.py --turn\n      - name: Log in to SimplySign\n")
        for text in (login, self.workflow, check, nightjar):
            self.assertNotRegex(text, r'\$?Attempts\b')
        # Both call it without a parameter: another time server or another installer is for the tests only.
        self.assertEqual(re.findall(r'certum-login\.ps1.*', check.split('\njobs:\n')[1]), ['certum-login.ps1'])
        self.assertEqual(re.findall(r'run: .*certum-login\.ps1.*', nightjar), ['run: ./scripts/certum-login.ps1'])
        self.assertLess(login.index("$PSBoundParameters.ContainsKey('TimeServer') -and $MsiSha256 -match"), login.index('Invoke-WebRequest $TimeServer'))
        self.assertLess(login.index("'(account)'"), login.index("'(number)'"))
        self.assertNotIn('Write-Host $env:CERTUM_TOTP_SECRET', login)

    def test_failed_login_recovery_can_discard_a_numbered_build(self):
        check = (ROOT / '.github/workflows/signing-check.yml').read_text(encoding='utf-8')
        guard = r"if (($env:BETA_RUN -or $env:KEEP -eq 'true') -and ([bool]$env:BETA_RUN -ne ($version -match '-beta\.\d+$'))) {"
        self.assertIn(guard + '\n            throw ', check)
        self.assertLess(check.index(guard), check.index('Log in to SimplySign'))

    def test_the_certum_login_is_tried_on_a_stand_in(self):
        # The stand-in takes SimplySign's place on a runner of its own: no secrets there, nor in the job of the checks.
        text = (ROOT / '.github/workflows/developer-tools.yml').read_text(encoding='utf-8')
        job = re.search(r'(?ms)^  login:\n(.*?)(?=^  \S)', text)[1]
        self.assertIn('run: ./client/scripts/test-certum-login.ps1\n', job)
        self.assertIn('os: [windows-2022, windows-latest]\n', job)
        self.assertNotIn('secrets.', text)
        self.assertNotIn('environment:', text)
        stand_in = (ROOT / 'client/scripts/test-certum-login.ps1').read_text(encoding='utf-8')
        for mode in ('longer once', 'longer', 'longer code', 'invisible', 'slow', 'clock ahead', 'clock behind', 'late answer', 'late and ahead', 'another clock',
                     'unreadable', 'other form', 'restless',
                     'covered', 'no stand-in', 'refused', 'fill zero', 'second window'):
            self.assertIn(f"@('{mode}', ", stand_in)
        # Without a SHA-256 the script can't fetch the real SimplySign, should the stand-in ever sit at another path.
        self.assertIn("'-MsiSha256', $(if ($mode -eq 'another clock') { '0' * 64 } else { 'none' }))", stand_in)
        login = (ROOT / 'client/scripts/certum-login.ps1').read_text(encoding='utf-8')
        self.assertLess(login.index("if ($MsiSha256 -notmatch '^[0-9a-f]{64}$') { throw"), login.index('SimplySignDesktop/Windows/'))

    def test_certum_totp_matches_rfc_6238(self):
        if shutil.which('pwsh') is None and shutil.which('powershell') is None:
            self.skipTest('PowerShell is not installed')
        shell = shutil.which('pwsh') or shutil.which('powershell')
        result = subprocess.run([shell, '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File',
                                 str(ROOT / 'client/scripts/certum-login.ps1'), '-SelfTest'],
                                capture_output=True, text=True, timeout=120)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('TOTP self-test passed', result.stdout)

    def test_only_release_runs_sign(self):
        # Every SignPath request waits for a manual approval, so only the tag
        # job's release decision turns signing on.
        self.assertIn("SIGNPATH_ENABLED: ${{ needs.tag.outputs.sign == 'true' }}", self.workflow)
        self.assertIn("timeout-minutes: ${{ needs.tag.outputs.sign == 'true' && 240 || 120 }}", self.workflow)

    def test_each_request_names_a_configuration_and_the_version(self):
        requests = self.requests()
        self.assertEqual(set(requests), {'binaries', 'driver', 'installer'})
        for slug, step in requests.items():
            with self.subTest(slug=slug):
                self.assertIn(slug, self.configurations)
                self.assertIn('version: ${{ toJSON(env.RELEASE_VERSION) }}', step)
                self.assertEqual('service_version: ${{ toJSON(env.SERVICE_VERSION) }}' in step, slug == 'binaries')
                self.assertIn('wait-for-completion: true', step)
                # Long enough for an approver to answer the e-mail.
                timeout = int(re.search(r'wait-for-completion-timeout-in-seconds: (\d+)', step)[1])
                self.assertGreaterEqual(timeout, 1800)

    def test_signed_files_name_rubylight_and_the_release(self):
        # The SignPath Foundation's metadata restriction.
        for slug, root in self.configurations.items():
            with self.subTest(slug=slug):
                parameter = root.find(f'{NS}parameters/{NS}parameter[@name="version"]')
                self.assertIsNotNone(parameter)
                self.assertEqual(parameter.get('required'), 'true')
                for element in root.iter():
                    if element.tag in (f'{NS}pe-file', f'{NS}pe-file-set'):
                        includes = [include.get('path') for include in element.iter(f'{NS}include')]
                        # Only the two private network libraries carry no version information.
                        if includes == ['rltsnet.dll', 'libzt-shared.dll']:
                            self.assertEqual((slug, element.get('product-name'), element.get('product-version')),
                                             ('binaries', None, None))
                            continue
                        self.assertEqual(element.get('product-name'), 'Rubylight')
                        # The service alone carries its own version (rust/service).
                        service = includes == ['butterpollo-service.exe']
                        self.assertEqual(element.get('product-version'),
                                         '${service_version}' if service else '${version}', includes)
        parameter = self.configurations['binaries'].find(f'{NS}parameters/{NS}parameter[@name="service_version"]')
        self.assertEqual(parameter.get('required'), 'true')
        # sign-artifacts.ps1 checks the service against its own version, the
        # one the workflow passes.
        script = (ROOT / 'rust/release/sign-artifacts.ps1').read_text(encoding='utf-8')
        self.assertIn("'butterpollo-service.exe') { $serviceVersion } else { $Version }", script)
        self.assertIn(r"Join-Path $PSScriptRoot '..\service\Cargo.toml'", script)
        self.assertIn(r"rust\service\Cargo.toml -Pattern '^version", self.workflow)

    def test_a_service_kept_from_the_previous_release_keeps_its_signature(self):
        # previous_service.py may ship the previous release's signed service:
        # it is neither sent nor replaced, and the request may go without it.
        script = (ROOT / 'rust/release/sign-artifacts.ps1').read_text(encoding='utf-8')
        kept = re.search(r'(?s)function Test-KeptSigned\(\[string\]\$Name\) \{(.*?)\n\}', script)[1]
        self.assertIn("if ($Name -ne 'butterpollo-service.exe') { return $false }", kept)
        self.assertIn('TimeStamperCertificate', kept)
        stage = script[script.index("'StageBinaries') {"):script.index("'ApplyBinaries') {")]
        self.assertIn('if (Test-KeptSigned $name) {', stage)
        apply = script[script.index("'ApplyBinaries') {"):script.index("'StageDriver') {")]
        self.assertIn('$names = @(Get-Release | Where-Object { !(Test-KeptSigned $_) })', apply)
        service, = [include for include in self.configurations['binaries'].iter(f'{NS}include')
                    if include.get('path') == 'butterpollo-service.exe']
        self.assertEqual((service.get('min-matches'), service.get('max-matches')), ('0', '1'))

    def test_binaries_configuration_lists_the_staged_binaries(self):
        script = (ROOT / 'rust/release/sign-artifacts.ps1').read_text(encoding='utf-8')
        staged = set(re.findall(r"'([^']+)'", re.search(r'(?s)\$binaries = @\((.*?)\)', script)[1]))
        includes = {element.get('path') for element in self.configurations['binaries'].iter(f'{NS}include')}
        networks = set(re.findall(r"'([^']+)'", re.search(r'\$networks = @\((.*?)\)', script)[1]))
        self.assertEqual(networks, {'rltsnet.dll', 'libzt-shared.dll'})
        self.assertEqual(includes - {'drivers/rubylight-display/*.dll', 'drivers/rubylight-gamepad/*.dll'}, staged | networks)

    def test_signed_network_libraries_match_their_notices(self):
        # Signing changes the digest the notice names, so the notice follows: checked before, bound after.
        script = (ROOT / 'rust/release/sign-artifacts.ps1').read_text(encoding='utf-8')
        phase = lambda name: script.split(f"($Phase -eq '{name}') {{")[1].split('} elseif')[0]
        self.assertIn('$names + @(Get-Networks)', script)
        apply = phase('ApplyBinaries')
        order = [apply.index(step) for step in ('{ Sync-NetworkNotice $name }\n', 'Copy-Item ', 'Sync-NetworkNotice $name -AfterSigning')]
        self.assertEqual(order, sorted(order))
        for name in ('CheckMetadata', 'CheckSigned'):
            self.assertIn('Sync-NetworkNotice $name }', phase(name))
            self.assertNotIn('-AfterSigning', phase(name))

    def test_the_ffmpeg_build_takes_the_checked_hash_instead_of_sha256sum(self):
        # MSYS sha256sum failed in the laptop gate's scheduled task (no
        # console), so build.ps1 hands the script the hash it already checked.
        build = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        pinned = re.search(r"\$ffmpegSha256 = '([0-9a-f]{64})'", build)
        self.assertIsNotNone(pinned)
        self.assertIn("ffmpeg-8.1.3.tar.xz' $tarball $ffmpegSha256", build)
        self.assertIn('$env:FFMPEG_SOURCE_SHA256 = $ffmpegSha256', build)
        script = (ROOT / 'rust/tools/build_ffmpeg.sh').read_text(encoding='utf-8')
        self.assertIn('SOURCE_SHA256=${FFMPEG_SOURCE_SHA256:-', script)

    def test_everything_that_names_the_linux_packages_names_the_same_files(self):
        # An installed host and install.sh look for these names, so a release with others reaches nobody.
        read = lambda path: (ROOT / path).read_text(encoding='utf-8')
        formats = ('deb', 'rpm', 'pkg.tar.zst')
        host = read('rust/host/stream/src/updater/package.rs')
        self.assertIn('format!("rubylight-{version}-linux-x86_64.{extension}")', host)
        package = read('packaging/linux/package.sh')
        self.assertIn('name=$out/rubylight-$version-linux-x86_64\n', package)
        install = read('packaging/linux/install.sh')
        self.assertIn('package=rubylight-${tag#v}-linux-x86_64.$format\n', install)
        body = read('rust/release/body.md')
        for name in formats:
            self.assertIn(f'=> "{name}",', host)
            self.assertIn(f'-t "$name.{name}"', package)
            self.assertIn(f'format={name} ', install)
            self.assertIn(f'/releases/download/{{tag}}/rubylight-{{version}}-linux-x86_64.{name})', body)
        jobs = dict(re.findall(r'(?ms)^  ([a-z-]+):\n(.*?)(?=^  [a-z-]+:\n|\Z)', self.workflow.split('\njobs:\n', 1)[1]))
        self.assertIn('name: rubylight-linux-x86_64\n', jobs['linux-package'])
        publish = jobs['publish']
        self.assertIn(f'for format in {" ".join(formats)}; do test -f "linux/rubylight-$VERSION-linux-x86_64.$format"; done', publish)
        # SHA256SUMS lists the Windows files alone: it is complete before the Linux ones join them.
        steps = [publish.index(step) for step in ('sha256sum * > SHA256SUMS)', '-n rubylight-linux-x86_64 -D linux',
                                                  'sha256sum * > SHA256SUMS-linux)', 'mv linux/* out/', 'gh release create')]
        self.assertEqual(steps, sorted(steps))
        self.assertIn('/releases/download/$tag/SHA256SUMS-linux"', install)
        # The virtual display driver's package has a version of its own, which the release and the beta keep.
        driver = 'rubylight-vdisplay-dkms_'
        self.assertIn(f'-t "$out/{driver}$version-${{release}}_all.deb"', read('packaging/dkms/package-deb.sh'))
        self.assertIn('packaging/dkms/package-deb.sh "$work/nfpm" "$out"\n', package)
        for text in (publish, read('.github/workflows/beta.yml')):
            self.assertLess(text.index(f'test -s linux/{driver}*_all.deb'), text.index('sha256sum * > SHA256SUMS-linux)'))

    def test_the_release_attaches_gamescope_packages_after_publishing(self):
        gamescope = (ROOT / '.github/workflows/linux-gamescope.yml').read_text(encoding='utf-8')
        self.assertIn('\n  workflow_call:\n', gamescope)
        self.assertIn('\n  workflow_dispatch:\n', gamescope)
        self.assertNotIn('\n  push:\n', gamescope)
        job = re.search(r'(?ms)^  gamescope:\n(.*?)(?=^  \S)', self.workflow)[1]
        self.assertIn('needs: [tag]\n', job)
        self.assertIn('uses: ./.github/workflows/linux-gamescope.yml\n', job)
        self.assertIn("needs.tag.result == 'success'", job)
        self.assertIn("!contains(needs.tag.outputs.version, '-')", job)
        publish = re.search(r'(?ms)^  publish:\n(.*?)(?=^  \S)', self.workflow)[1]
        self.assertIn('needs: [tag, checks, windows, linux-package, installed, certum]\n', publish)
        self.assertNotIn('gamescope', publish)
        assets = re.search(r'(?ms)^  gamescope-assets:\n(.*?)(?=^  \S)', self.workflow)[1]
        self.assertIn('needs: [tag, gamescope, publish]\n', assets)
        self.assertIn("needs.publish.result == 'success'", assets)
        self.assertIn("!contains(needs.tag.outputs.version, '-')", assets)
        self.assertNotIn("needs.gamescope.result == 'success'", assets)
        self.assertIn('contents: write\n      actions: read\n', assets)
        self.assertIn('for distro in ubuntu debian fedora opensuse arch; do', assets)
        self.assertIn('rubylight-gamescope-$distro-x86_64', assets)
        self.assertIn('sha256sum --strict --quiet -c', assets)
        self.assertIn('SHA256SUMS-gamescope', assets)
        self.assertIn('--clobber', assets)
        self.assertIn('::error::Optional Linux Gamescope packages missing or damaged', assets)
        self.assertLess(
            assets.index('gh release upload'),
            assets.index('::error::Optional Linux Gamescope packages missing or damaged'),
        )
        notes = (ROOT / 'rust/RELEASE_NOTES.md').read_text(encoding='utf-8')
        self.assertIn('The optional [Rubylight Gamescope package](../docs/linux.md#gamescope)', notes)
        self.assertIn('when its builds pass', notes)
        package = (ROOT / 'packaging/gamescope/README.md').read_text(encoding='utf-8')
        self.assertIn('gamescope-assets', package)
        self.assertIn('require all five builds to pass', package)
        release = (ROOT / 'rust/release/README.md').read_text(encoding='utf-8')
        self.assertIn(
            'Start **Optional Linux Gamescope** by hand on the release commit and require all five builds to pass',
            release,
        )

    @unittest.skipUnless(sys.platform == 'linux', 'a shell script for Linux')
    def test_the_installer_brings_the_gamescope_package_along_where_it_is_installed(self):
        built = {'deb': ('debian13', 'ubuntu24.04'), 'rpm': ('fedora45', 'opensuse-tumbleweed20261229'),
                 'pkg.tar.zst': ('arch20261227.0.654923',)}
        names = {system: f'rubylight-gamescope-9.1.0-{system}-x86_64.{kind}' for kind, systems in built.items() for system in systems}
        self.assertIn('name=rubylight-gamescope-$version-$ID${VERSION_ID:-}-x86_64.$ext\n',
                      (ROOT / 'packaging/gamescope/package.sh').read_text(encoding='utf-8'))
        with tempfile.TemporaryDirectory() as folder:
            folder = pathlib.Path(folder)
            release, commands, calls = folder / 'release', folder / 'bin', folder / 'calls'
            release.mkdir()
            commands.mkdir()
            script = (ROOT / 'packaging/linux/install.sh').read_text(encoding='utf-8')
            for path in ('/etc/os-release', '/run/ostree-booted', '/usr/lib/rubylight/package'):
                self.assertIn(path, script)
                script = script.replace(path, str(folder / path.rsplit('/', 1)[1]))
            stubs = {
                'getconf': 'echo glibc 2.39', 'uname': 'case $1 in -s) echo Linux ;; *) echo x86_64 ;; esac',
                'id': 'echo 0', 'systemctl': 'exit 1',
                'curl': f'for last; do :; done; case $last in */latest) printf %s https://github.com/x/releases/tag/v9.1.0 ;;'
                        f' *) cp "{release}/${{last##*/}}" . ;; esac',
                # They answer for the installed package and note what they are to install.
                'dpkg-query': '[ -n "$OLD" ] && printf %s "$OLD"', 'rpm': '[ -n "$OLD" ] && printf %s "$OLD"',
                'pacman': f'if [ "$1" = -Q ]; then [ -n "$OLD" ] && echo "$OLD"; exit; fi; echo "$@" >>"{calls}"; ! echo "$@" | grep -q "$REFUSE"',
            }
            for name in ('apt-get', 'dnf', 'zypper', 'rpm-ostree'):
                stubs[name] = f'[ "$1" = update ] || echo "$@" >>"{calls}"; ! echo "$@" | grep -q "$REFUSE"'
            for name, text in stubs.items():
                (commands / name).write_text(f'#!/bin/sh\n{text}\n')
                (commands / name).chmod(0o755)

            def listed(name, files):
                (release / name).write_text(''.join(f'{hashlib.sha256((release / file).read_bytes()).hexdigest()}  {file}\n' for file in files))

            def run(system, old, refuse='nothing at all'):
                (folder / 'os-release').write_text(system + '\n')
                calls.write_text('')
                done = subprocess.run(['sh'], input=script, capture_output=True, text=True,
                                      env={'PATH': f'{commands}:/usr/bin:/bin', 'HOME': str(folder), 'OLD': old, 'REFUSE': refuse})
                self.assertEqual(done.returncode, 0, done.stderr)
                # The names of the packages in each call, without their folder.
                return [[part.rsplit('/', 1)[1] for part in call.split() if part.startswith('/')] for call in calls.read_text().splitlines()], done.stdout

            for kind in built:
                (release / f'rubylight-9.1.0-linux-x86_64.{kind}').write_text(kind)
            listed('SHA256SUMS-linux', [f'rubylight-9.1.0-linux-x86_64.{kind}' for kind in built])
            for name in names.values():
                (release / name).write_text(name)
            systems = {
                'ID=debian\nVERSION_ID="13"': ('deb', 'debian13'),
                'ID=ubuntu\nID_LIKE=debian\nVERSION_ID="24.04"\nUBUNTU_CODENAME=noble': ('deb', 'ubuntu24.04'),
                'ID=linuxmint\nID_LIKE="ubuntu debian"\nVERSION_ID="22.1"\nUBUNTU_CODENAME=noble': ('deb', 'ubuntu24.04'),
                'ID=ubuntu\nID_LIKE=debian\nVERSION_ID="26.04"': ('deb', None),
                'ID=fedora\nVERSION_ID=45': ('rpm', 'fedora45'),
                'ID=nobara\nID_LIKE="rhel centos fedora"\nVERSION_ID="45"': ('rpm', 'fedora45'),
                'ID=fedora\nVERSION_ID=44': ('rpm', None),
                'ID="opensuse-tumbleweed"\nID_LIKE="opensuse suse"\nVERSION_ID="20270102"': ('rpm', 'opensuse-tumbleweed20261229'),
                'ID=arch': ('pkg.tar.zst', 'arch20261227.0.654923'),
                'ID=cachyos\nID_LIKE=arch': ('pkg.tar.zst', 'arch20261227.0.654923'),
            }
            for system, (kind, fits) in systems.items():
                with self.subTest(system):
                    host = f'rubylight-9.1.0-linux-x86_64.{kind}'
                    old = lambda version: f'rubylight-gamescope {version}-1' if kind == 'pkg.tar.zst' else f'installed {version}'
                    listed('SHA256SUMS-gamescope', names.values())
                    told = 'Rubylight Gamescope stays at 9.0.0'
                    calls_made, said = run(system, old('9.0.0'))
                    self.assertEqual(calls_made, [[host, names[fits]] if fits else [host]])
                    self.assertEqual(told in said, not fits)
                    # Not installed, removed but remembered, or already as new: nothing changes.
                    for other in ('', 'config-files 9.0.0', old('9.1.0'), old('9.2.0')):
                        self.assertEqual(run(system, other)[0], [[host]], other)
                        self.assertNotIn('Gamescope', run(system, other)[1])
                    if not fits:
                        self.assertIn('has no package of it for this distribution. See', said)
                        continue
                    # It doesn't go in: Rubylight does.
                    calls_made, said = run(system, old('9.0.0'), refuse=names[fits])
                    self.assertEqual(calls_made, [[host, names[fits]], [host]])
                    self.assertIn(told, said)
                    # Damaged, or not there yet.
                    sums = (release / 'SHA256SUMS-gamescope').read_text()
                    (release / 'SHA256SUMS-gamescope').write_text(re.sub('(?m)^.{64}', '0' * 64, sums))
                    self.assertEqual(run(system, old('9.0.0'))[0], [[host]])
                    (release / 'SHA256SUMS-gamescope').unlink()
                    calls_made, said = run(system, old('9.0.0'))
                    self.assertEqual(calls_made, [[host]])
                    self.assertIn('To get it, run this again later.', said)
            # An image-based system takes both in one step too, and names what they replace.
            (folder / 'ostree-booted').touch()
            listed('SHA256SUMS-gamescope', names.values())
            system, old = 'ID=bazzite\nID_LIKE=fedora\nVERSION_ID=45', 'installed 9.0.0'
            host, gamescope = 'rubylight-9.1.0-linux-x86_64.rpm', names['fedora45']
            calls_made, said = run(system, old)
            self.assertEqual(calls_made, [[host, gamescope]])
            self.assertIn('uninstall rubylight rubylight-gamescope --install ', calls.read_text())
            self.assertNotIn('Gamescope', said)
            self.assertIn('Restart the PC', said)
            calls_made, said = run(system, old, refuse=gamescope)
            self.assertEqual(calls_made, [[host, gamescope], [host]])
            self.assertIn(told, said)
            self.assertEqual(run(system, '')[0], [[host]])
            # NixOS gets pointed straight to the flake guide instead of "no package".
            (folder / 'ostree-booted').unlink()
            (folder / 'os-release').write_text('ID=nixos\nVERSION_ID="25.11"\n')
            nixos = subprocess.run(['sh'], input=script, capture_output=True, text=True,
                                   env={'PATH': f'{commands}:/usr/bin:/bin', 'HOME': str(folder), 'OLD': ''})
            self.assertNotEqual(nixos.returncode, 0)
            self.assertIn('docs/linux-nixos.md', nixos.stderr)
            # Fedora without mesa-va-drivers-freeworld prints the RPM Fusion hint.
            _, fedora_out = run('ID=fedora\nVERSION_ID=45', '')
            self.assertIn('mesa-va-drivers-freeworld', fedora_out)

    @unittest.skipUnless(sys.platform == 'linux', 'a shell script for Linux')
    def test_a_copy_in_the_home_folder_is_replaced_given_back_and_removed(self):
        linux = ROOT / 'packaging/linux'
        with tempfile.TemporaryDirectory() as folder:
            home = pathlib.Path(folder).resolve() / 'deck'
            base, commands = home / '.local/lib/rubylight', pathlib.Path(folder) / 'bin'
            commands.mkdir()
            (commands / 'systemctl').write_text('#!/bin/sh\n')
            (commands / 'systemctl').chmod(0o755)
            # GNU tar takes the same options, and a build machine has no other.
            (commands / 'bsdtar').symlink_to(shutil.which('tar'))
            env = {'HOME': str(home), 'PATH': f'{commands}:/usr/bin:/bin'}

            def run(script, *arguments, **more):
                return subprocess.run([script, *arguments], env=env | more, capture_output=True, text=True)

            def package(version):
                tree = pathlib.Path(folder) / version / 'usr'
                for source, target in (('rubylight-home.sh', 'lib/rubylight/rubylight-home'),
                                       ('rubylight.service', 'lib/systemd/user/rubylight.service'),
                                       ('rubylight-boot.target', 'lib/systemd/user/rubylight-boot.target'),
                                       ('rubylight.desktop', 'share/applications/rubylight.desktop'),
                                       ('rubylight-host.desktop', 'share/applications/rubylight-host.desktop'),
                                       ('../../www/public/favicon.svg', 'share/icons/hicolor/scalable/apps/rubylight.svg'),
                                       ('../../rust/linux/limiter/VkLayer_rubylight_limiter.json',
                                        'share/vulkan/implicit_layer.d/VkLayer_rubylight_limiter.json')):
                    (tree / target).parent.mkdir(parents=True, exist_ok=True)
                    shutil.copy(linux / source, tree / target)
                (tree / 'lib/rubylight/package').write_text(f'arch {version}\n')
                (tree / 'lib/rubylight/rubylight-home').chmod(0o755)
                with tarfile.open(tree.with_name('package.tar'), 'w') as archive:
                    archive.add(tree, 'usr')
                return tree.with_name('package.tar')

            home.mkdir()
            marker, command = base / 'app/lib/rubylight/package', home / '.local/bin/rubylight-home'
            first = run('sh', linux / 'rubylight-home.sh', 'update', package('9.1.0'))
            self.assertEqual((first.returncode, first.stderr), (0, ''))
            self.assertEqual(marker.read_text(), 'home 9.1.0\n')
            self.assertNotEqual(run(command, 'back').returncode, 0)
            # Every file in a fixed place names this copy: none is left with a path of the package.
            data = home / '.local/share'
            target = data / 'systemd/user/rubylight-boot.target'
            self.assertEqual(target.read_bytes(), (linux / 'rubylight-boot.target').read_bytes())
            for name in ('systemd/user/rubylight.service', 'applications/rubylight.desktop',
                         'applications/rubylight-host.desktop', 'vulkan/implicit_layer.d/VkLayer_rubylight_limiter.json'):
                text = (data / name).read_text()
                self.assertIn(f'{base}/app/', text)
                self.assertNotIn('/usr/', text)
            # The console and the installer at the same time: both finish, and 9.1.0 stays the one before.
            newer = package('9.2.0')
            both = [subprocess.Popen([command, 'update', newer], env=env) for _ in range(2)]
            self.assertEqual([one.wait() for one in both], [0, 0])
            self.assertEqual(marker.read_text(), 'home 9.2.0\n')
            self.assertEqual(len(list(base.glob('copy.*'))), 2)
            # A package that can't be unpacked, as on a full disk, changes nothing and leaves nothing.
            whole = newer.read_bytes()
            # Cut inside a file: between two, GNU tar takes it for the end.
            for size in (whole.index(b'[Desktop Entry]') + 20, 3000):
                newer.write_bytes(whole[:size])
                broken = run(command, 'update', newer)
                self.assertNotEqual(broken.returncode, 0)
                self.assertIn('Check the free space', broken.stderr)
                self.assertEqual(marker.read_text(), 'home 9.2.0\n')
                self.assertEqual(len(list(base.glob('copy.*'))), 2)
            # The host restarts into the version before if it runs or starts with the desktop, and
            # whether it does the latter stays as it was.
            calls = pathlib.Path(folder) / 'calls'
            (commands / 'systemctl').write_text(
                f'#!/bin/sh\necho "$*" >>{calls}\ncase "$*" in *is-*) case " $STATES " in *" ${{3#is-}} "*) ;; *) exit 1 ;; esac ;; esac\n')
            current, older = '9.2.0', '9.1.0'
            for states in ('enabled active', 'enabled', 'active', ''):
                calls.write_text('')
                self.assertEqual(run(command, 'back', STATES=states).returncode, 0)
                current, older = older, current
                self.assertEqual(marker.read_text(), f'home {current}\n')
                self.assertEqual('restart rubylight.service' in calls.read_text(), states != '', states)
                self.assertNotRegex(calls.read_text(), ' (enable|disable|start|stop) ')
            # An update that is interrupted after any of its steps costs no version to return to.
            for name in ('ln', 'mv', 'sync'):
                (commands / name).write_text(
                    f'#!/bin/sh\n{shutil.which(name)} "$@" || exit\n[ -n "$STOP_AFTER" ] || exit 0\n'
                    f'echo >>{calls}\n[ "$(wc -l <{calls})" != "$STOP_AFTER" ] || kill -9 "$PPID"\n')
                (commands / name).chmod(0o755)
            for step in range(1, 40):
                (commands / 'systemctl').write_text('#!/bin/sh\n')
                calls.write_text('')
                newest = f'9.3.{step}'
                finished = run(command, 'update', package(newest), STOP_AFTER=str(step)).returncode == 0
                switched = marker.read_text() == f'home {newest}\n'
                self.assertTrue(switched or marker.read_text() == f'home {current}\n', step)
                self.assertEqual(run(command, 'back').returncode, 0, step)
                current, older = (current, newest) if switched else (older, current)
                self.assertEqual(marker.read_text(), f'home {current}\n', step)
                if finished:
                    break
            self.assertTrue(finished and step > 5)
            (home / '.config/rubylight').mkdir(parents=True)
            self.assertEqual(run(command, 'remove').returncode, 0)
            left = [path.relative_to(home) for path in home.rglob('*') if not path.is_dir() or path.is_symlink()]
            self.assertEqual(left, [])
            self.assertTrue((home / '.config/rubylight').is_dir())

    def test_the_installed_drivers_are_checked_on_a_throw_away_machine_only(self):
        # It adds an account, trusts a certificate and installs drivers: not on the machine that
        # builds what is released, and never on a person's PC.
        workflow = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        jobs = dict(re.findall(r'(?ms)^  ([a-z-]+):\n(.*?)(?=^  [a-z-]+:\n|\Z)', workflow.split('\njobs:\n', 1)[1]))
        users = [name for name, job in jobs.items() if 'check-installed.ps1' in job]
        self.assertEqual(users, ['installed'])
        self.assertIn('needs: windows\n', jobs['installed'])
        self.assertIn('runs-on: windows-2025\n', jobs['installed'])
        self.assertIn('contents: read\n', jobs['installed'])
        self.assertIn('gh release download v8.0.1 ', jobs['installed'])
        # A release waits for it, in its own run or in the main run whose build it takes.
        self.assertIn("needs.windows.result == 'success' && needs.linux-package.result == 'success' && needs.installed.result == 'success'))", jobs['publish'])
        self.assertEqual(signed_files.BUILT, {'checks', 'windows', 'installed', 'linux-package'})
        script = (ROOT / 'rust/release/check-installed.ps1').read_text(encoding='utf-8')
        guard = script.index("$env:RUNNER_ENVIRONMENT -ne 'github-hosted'")
        self.assertIn("$env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT", script)
        for change in ('net user ', "@('--extract'", '\nInstall-Package $(', '\nInstall-UsbDriver\n',
                       '\nInstall-Package $Setup\n', '[DeviceAccess]::SetList(', 'Set-ItemProperty '):
            self.assertLess(guard, script.index(change), change)
        # Its last part starts the service alone: no setup runs that could limit the driver instead.
        alone = script[script.index("Assert-Access 'after a repair'"):]
        self.assertLess(alone.index('Grant-Standard $devices[1]'), alone.index('Start-Service '))
        self.assertLess(alone.index('Start-Service '), alone.index('Assert-Access '
                                                                   "'after a start of the service'"))
        self.assertNotIn('Invoke-Setup', alone)
        self.assertNotIn('Repair-Install', alone)
        # The devices, and the list its last part starts from, are the ones setup uses.
        gamepad = (ROOT / 'rust/setup/src/install/drivers.rs').read_text(encoding='utf-8')
        interface = re.search(r'RUBYLIGHT_GAMEPAD_INTERFACE: [\w:]+ =\s+[\w:]+\(0x([0-9a-f_]+)\)', gamepad)[1]
        self.assertIn(f"[guid]'{interface.replace('_', '-')}'", script)
        access = (ROOT / 'rust/windows/pnp/src/device_access.rs').read_text(encoding='utf-8')
        self.assertIn(re.search(r'ACCESS: &str = "([^"]+)"', access)[1], script)
        usb = (ROOT / 'rust/windows/pnp/src/usb_driver.rs').read_text(encoding='utf-8')
        interface = re.search(r'INTERFACE: GUID = GUID::from_u128\(0x([0-9a-f_]+)\)', usb)[1]
        self.assertIn(f"[guid]'{interface.replace('_', '-')}'", script)
        entry = re.search(r'\{[0-9a-f-]+\}_is1', usb)[0]
        self.assertIn(entry, script)
        self.assertIn(entry, (ROOT / 'rust/drivers/usbip/package.ps1').read_text(encoding='utf-8'))
        port = (ROOT / 'rust/core/session/src/private_files.rs').read_text(encoding='utf-8')
        self.assertIn('config\\' + re.search(r'PORT_FILE: &str = "([^"]+)"', port)[1] + "'", script)

    def test_scripts_ask_for_the_service_setup_recorded(self):
        # A side-by-side installation's service is not ApolloService, which may
        # be another host's there. The scripts read setup's record, whose
        # names live in one place; the service itself names nobody.
        names = (ROOT / 'rust/core/session/src/host_service.rs').read_text(encoding='utf-8')
        self.assertIn(r'KEY: &str = "SOFTWARE\\Rubylight"', names)
        self.assertIn('VALUE: &str = "ServiceName"', names)
        self.assertIn('DEFAULT: &str = "ApolloService"', names)
        self.assertIn('SIDE_BY_SIDE: &str = "RubylightService"', names)
        for script in ('rust/service.ps1', 'rust/release/elevated.ps1',
                       'rust/release/check-installed.ps1', 'rust/tests/collect_environment.ps1'):
            text = (ROOT / script).read_text(encoding='utf-8')
            self.assertIn(r"'HKLM:\SOFTWARE\Rubylight' -Name ServiceName", text, script)
            self.assertIn("-ne 'RubylightService')", text, script)
            # The default only as the fallback, assigned once.
            self.assertEqual(text.count('ApolloService'), 1, script)
        # The one that manages the service must not refuse over a lost record.
        script = (ROOT / 'rust/service.ps1').read_text(encoding='utf-8')
        self.assertIn(r"$own.PathName -like '*\butterpollo-service.exe*'", script)
        # The service stays as it is released: Windows ignores the name an
        # own-process service gives, so it runs under either.
        supervisor = (ROOT / 'rust/service/src/supervisor.rs').read_text(encoding='utf-8')
        self.assertEqual(supervisor.count('NAME'), 4)  # Its comment, the constant and these:
        self.assertIn('SERVICE_WIN32_OWN_PROCESS', supervisor)
        self.assertIn('StartServiceCtrlDispatcherW(table.as_ptr())', supervisor)
        self.assertIn('RegisterServiceCtrlHandlerExW(PCWSTR(service_name.as_ptr()),', supervisor)

    def test_the_display_driver_is_packaged_where_setup_and_signing_look(self):
        # rust/build.ps1 lays the package out; setup and the signing steps
        # each name the same folder.
        build = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        self.assertIn(r"$distribution 'drivers\rubylight-display'", build)
        self.assertIn("'install-local.ps1'", build)
        self.assertIn(r"'sunshine\nefconc.exe'", build)
        # Rubylight's own driver replaced libvirtualdisplay, which is no
        # longer packaged; setup removes it from earlier installations
        # itself, without a script.
        self.assertNotIn(r"'drivers\display'", build)
        self.assertNotIn('libvirtualdisplay v1.6.3', build)
        self.assertNotIn('remove-libvirtualdisplay', build)
        install = '\n'.join(
            (ROOT / path).read_text(encoding='utf-8')
            for path in ('rust/setup/src/install.rs', 'rust/setup/src/install/drivers.rs')
        )
        self.assertIn('crate::libvirtualdisplay::remove(', install)
        self.assertNotIn('remove-libvirtualdisplay', install)
        self.assertNotIn(r'"drivers\\display\\install.ps1"', install)
        # A default build number lost to an installed development build: the
        # packaged driver carries the release version.
        self.assertIn("'build-package.ps1') -Version $driverVersion", build)
        for folder, driver in (('displayDriver', 'vdisplay'), ('gamepadDriver', 'vgamepad')):
            self.assertIn(fr'Assert-DriverVersion "${folder}\rubylight_{driver}.inf" $driverVersion', build)
        script = r'drivers\\rubylight-display\\install-local.ps1'
        self.assertIn(f'"{script}"', install)
        # The service sets the driver up again only when it is missing
        # (--repair-drivers), never after a settings edit: an unattended
        # uninstall after one broke measurements on the development PC.
        service = '\n'.join(
            (ROOT / path).read_text(encoding='utf-8')
            for path in ('rust/service/src/supervisor.rs', 'rust/service/src/driver_watch.rs')
        )
        self.assertIn(r'"drivers\\rubylight-display\\install-local.ps1"', service)
        self.assertNotIn('--rubylight-display', service)
        self.assertNotIn('virtual_display_driver', service)
        # Its presence check runs as a host task (rust/host/src/service_tasks.rs).
        self.assertNotIn('virtual_display_driver', (ROOT / 'rust/host/src/service_tasks.rs').read_text(encoding='utf-8'))
        signing = (ROOT / 'rust/release/sign-artifacts.ps1').read_text(encoding='utf-8')
        self.assertIn(r"$distribution 'drivers\rubylight-display'", signing)
        workflow = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        self.assertIn(r'butterpollo-rust-release\drivers\rubylight-display', workflow)
        # install-local.ps1 finds the package and nefconc.exe beside itself.
        installer = (ROOT / 'rust/drivers/rubylight-vdisplay/install-local.ps1').read_text(encoding='utf-8')
        self.assertIn("Join-Path $PSScriptRoot 'rubylight_vdisplay.inf'", installer)
        self.assertIn("Join-Path $PSScriptRoot 'nefconc.exe'", installer)
        # Removing a device the host still drives returns 3010: done at the
        # next restart, not a failure (setup's first removal on the
        # development PC failed on it).
        self.assertIn("Invoke-Restartable @('/remove-device'", installer)
        self.assertIn("Invoke-Restartable @('/delete-driver'", installer)
        self.assertNotRegex(installer, r"Invoke-Checked pnputil @\('/(remove-device|delete-driver)'")
        # A newer package in the driver store kept the device while its
        # signer lost its trust: the device must end on the package just
        # added, found by its INF's hash.
        self.assertIn('(Get-CurrentPackage) -ne $ours', installer)
        # Smart App Control, S mode and App Control (WDAC) refuse a driver
        # signed on the PC: setup says so instead of a generic failure, before
        # any certificate is made.
        for check in ('VerifiedAndReputablePolicyState -eq 1', 'SkuPolicyRequired -eq 1',
                      'UsermodeCodeIntegrityPolicyEnforcementStatus -eq 2', 'DRIVER_UNSUPPORTED: '):
            self.assertIn(check, installer)
        self.assertLess(installer.index('$refusal = if'), installer.index('Protect-Catalog (Join-Path $work'))
        self.assertIn("Get-Packages | Where-Object { $_ -ne $ours }", installer)
        # No half-installed device: a refusing PC loses an earlier install,
        # and a failed fresh install takes back what it added; both record
        # why for the console.
        refusal = installer[installer.index('$refusal = if'):installer.index('Protect-Catalog (Join-Path $work')]
        self.assertLess(refusal.index('Remove-Install $recorded'), refusal.index('Set-Problem $refusal'))
        rollback = installer[installer.index('    } catch {\n        $failure = $_'):]
        for step in ("pnputil /remove-device", "Where-Object { $_ -notin $before }", "Remove-Trust $signer.Thumbprint", "Set-Problem"):
            self.assertIn(step, rollback)

    def test_a_driver_is_signed_on_the_pc_without_asking_every_key_provider(self):
        # A cloud signing service's provider may never answer, and setup would wait for it.
        for driver in ('vdisplay', 'vgamepad'):
            installer = (ROOT / f'rust/drivers/rubylight-{driver}/install-local.ps1').read_text(encoding='utf-8')
            [command] = re.findall(r'New-SelfSignedCertificate(?:.*`\n)*.*', installer)
            self.assertIn("-Provider 'Microsoft Software Key Storage Provider'", command, driver)

    def test_the_gamepad_driver_is_packaged_where_setup_and_signing_look(self):
        build = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        self.assertIn(r"$distribution 'drivers\rubylight-gamepad'", build)
        self.assertIn(r"'sunshine\nefconc.exe'", build)
        self.assertNotIn(r"'drivers\gamepad'", build)
        self.assertNotIn('VibeshineVhfGamepad.cat', build)
        self.assertNotIn('libvirtualgamepad v0.1.0-beta.10', build)
        install = '\n'.join(
            (ROOT / path).read_text(encoding='utf-8')
            for path in ('rust/setup/src/install.rs', 'rust/setup/src/install/drivers.rs')
        )
        self.assertIn('crate::libvirtualgamepad::remove(', install)
        self.assertIn(r'"drivers\\rubylight-gamepad\\install-local.ps1"', install)
        self.assertNotIn(r'"drivers\\gamepad\\install.ps1"', install)
        signing = (ROOT / 'rust/release/sign-artifacts.ps1').read_text(encoding='utf-8')
        self.assertIn(r"$distribution 'drivers\rubylight-gamepad'", signing)
        workflow = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        self.assertIn(r'butterpollo-rust-release\drivers\rubylight-gamepad', workflow)
        installer = (ROOT / 'rust/drivers/rubylight-vgamepad/install-local.ps1').read_text(encoding='utf-8')
        self.assertIn("Join-Path $PSScriptRoot 'rubylight_vgamepad.inf'", installer)
        self.assertIn("Join-Path $PSScriptRoot 'nefconc.exe'", installer)
        self.assertIn("Invoke-Restartable @('/remove-device'", installer)
        self.assertIn("Invoke-Restartable @('/delete-driver'", installer)
        self.assertIn("pnputil /restart-device $device.InstanceId", installer)
        self.assertIn("'CM_PROB_DISABLED', 'CM_PROB_DISABLED_SERVICE'", installer)
        self.assertIn('(Get-CurrentPackage) -ne $ours', installer)
        for check in ('VerifiedAndReputablePolicyState -eq 1', 'SkuPolicyRequired -eq 1',
                      'UsermodeCodeIntegrityPolicyEnforcementStatus -eq 2', 'DRIVER_UNSUPPORTED: '):
            self.assertIn(check, installer)
        refusal = installer[installer.index('$refusal = if'):installer.index('Protect-Catalog (Join-Path $work')]
        self.assertLess(refusal.index('Remove-Install $recorded'), refusal.index('Set-Problem $refusal'))
        rollback = installer[installer.index('    } catch {\n        $failure = $_'):]
        for step in ("pnputil /remove-device", "Where-Object { $_ -notin $before }", "Remove-Trust $signer.Thumbprint", "Set-Problem"):
            self.assertIn(step, rollback)
        # An update takes the pads' remembered devices off the old package before that package goes.
        done = installer[installer.index('Set-ItemProperty $state Installed'):]
        self.assertLess(done.index('if ($before | Where-Object { $_ -ne $ours }) { Remove-PadRecords }'),
                        done.index('pnputil /delete-driver $other'))
        inx = (ROOT / 'rust/drivers/rubylight-vgamepad/rubylight_vgamepad.inx').read_text(encoding='utf-8')
        self.assertIn('$UMDFVERSION$', inx)
        self.assertNotIn('$UMDFCOINSTALLERVERSION$', inx)
        get_device = re.search(r'(?s)function Get-Device \{(.*?)\n\}', installer)[1]
        self.assertNotIn('-Class System', get_device)


@unittest.skipUnless(shutil.which('pwsh'), 'PowerShell 7')
class DriverPackageVersion(unittest.TestCase):
    def test_driver_version_survives_a_cold_or_warm_header_cache(self):
        # Exercise the actual environment handoff, without downloading a kit,
        # loading a driver or entering a Visual Studio developer shell.
        env = (ROOT / 'rust/drivers/rubylight-vdisplay/driver-env.ps1').read_text(encoding='utf-8')
        handoff = env[env.index('Remove-Item Env:CARGO_TARGET_DIR'):]
        build = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        start = build.index('function Assert-DriverVersion')
        guard = build[start:build.index('\n}\n', start) + 3]
        with tempfile.TemporaryDirectory() as work:
            path = pathlib.Path(work)
            (path / 'driver-env.ps1').write_text(handoff, encoding='utf-8')
            (path / 'fetch-iddcx.ps1').write_text(r"""
                $iddcxRoot = Join-Path $PSScriptRoot 'headers'
                if (!(Test-Path $iddcxRoot)) {
                    $version = '10.0.28000.2526'
                    $package = 'kit'
                    New-Item -ItemType Directory -Path $iddcxRoot | Out-Null
                }
            """, encoding='utf-8')
            (path / 'verify.ps1').write_text(guard + r"""
                $ErrorActionPreference = 'Stop'
                foreach ($phase in 'cold', 'warm') {
                    $Version = '7.9.5.8405'
                    $package = 'display'
                    . ./driver-env.ps1
                    if ($Version -ne '7.9.5.8405' -or $package -ne 'display' -or
                        $env:RLVD_IDDCX_ROOT -ne (Join-Path $PSScriptRoot 'headers')) {
                        throw "driver version changed during $phase fetch"
                    }
                }
                $good = "DriverVer = 12/17/2026,$Version"
                $good | Set-Content driver.inf -Encoding Unicode
                Assert-DriverVersion ./driver.inf $Version
                foreach ($bad in 'DriverVer=12/17/2026,10.0.28000.2526', "$good.1", "$good`n$good", 'DriverVer=', '[Version]') {
                    $bad | Set-Content driver.inf
                    try { Assert-DriverVersion ./driver.inf $Version }
                    catch {
                        if ($_.Exception.Message -like 'Expected DriverVer *') { continue }
                        throw
                    }
                    throw 'wrong or ambiguous version accepted'
                }
            """, encoding='utf-8')
            subprocess.run(['pwsh', '-NoProfile', '-NonInteractive', '-File', 'verify.ps1'],
                           cwd=work, check=True, timeout=30)


_DRIVER_POLICY_CASES = (
    ('sac_on', 1, 0, 0),
    ('sac_evaluating', 2, 0, 0),
    ('s_mode', 0, 1, 0),
    ('umci_enforced', 0, 0, 2),
    ('hvci_only', 0, 0, 0),
)


def _driver_policy_script(driver):
    installer = (ROOT / 'rust/drivers' / driver / 'install-local.ps1').read_text(encoding='utf-8')
    start = installer.index('function Get-Refusal {')
    function = installer[start:installer.index('\n}\n', start) + 3]
    rows = ',\n            '.join(
        f"@{{ name = '{name}'; sac = {sac}; sku = {sku}; umci = {umci} }}"
        for name, sac, sku, umci in _DRIVER_POLICY_CASES
    )
    return textwrap.dedent("""\
        $ErrorActionPreference = 'Stop'
        $ProgressPreference = 'SilentlyContinue'
        $script:mockPolicy = $null
        $script:mockGuard = $null
        function Get-ItemProperty { $script:mockPolicy }
        function Get-CimInstance { $script:mockGuard }
        """) + function + textwrap.dedent(f"""
        $cases = @(
            {rows}
        )
        $results = @{{}}
        foreach ($case in $cases) {{
            $script:mockPolicy = [pscustomobject]@{{ VerifiedAndReputablePolicyState = $case.sac; SkuPolicyRequired = $case.sku }}
            $script:mockGuard = [pscustomobject]@{{ UsermodeCodeIntegrityPolicyEnforcementStatus = $case.umci; CodeIntegrityPolicyEnforcementStatus = 2 }}
            $r = Get-Refusal
            $results[$case.name] = if ($r) {{ [string]$r }} else {{ 'NONE' }}
        }}
        $results | ConvertTo-Json -Compress
        """)


def _run_driver_policy_cases(driver):
    script = _driver_policy_script(driver)
    encoded = base64.b64encode(script.encode('utf-16le')).decode('ascii')
    result = subprocess.run(['powershell.exe', '-NoProfile', '-NonInteractive', '-EncodedCommand', encoded],
                            capture_output=True, text=True, timeout=60)
    if result.returncode != 0:
        raise AssertionError(f'{driver} Get-Refusal policy check failed: {result.stderr or result.stdout}')
    return json.loads(result.stdout.strip())


class _DriverPolicyCases:
    """The two install-local.ps1 scripts share policy expectations but have different remediation text."""

    @classmethod
    def setUpClass(cls):
        cls.results = _run_driver_policy_cases(cls.driver)

    def test_smart_app_control_on_refuses_and_says_what_to_do(self):
        text = self.results['sac_on']
        self.assertTrue(text.startswith('Smart App Control is on'), text)
        self.assertIn('signed Rubylight release', text)
        self.assertIn(self.alternative, text)

    def test_smart_app_control_evaluating_does_not_refuse(self):
        self.assertEqual(self.results['sac_evaluating'], 'NONE')

    def test_s_mode_refuses(self):
        self.assertTrue(self.results['s_mode'].startswith('Windows runs in S mode'))

    def test_an_enforced_app_control_policy_refuses(self):
        self.assertTrue(self.results['umci_enforced'].startswith('An App Control policy'))

    def test_memory_integrity_alone_does_not_refuse(self):
        # Kernel-mode code integrity (HVCI) is on in the mock; the driver
        # installs there, as on the development PC.
        self.assertEqual(self.results['hvci_only'], 'NONE')


@unittest.skipUnless(os.name == 'nt', 'Windows PowerShell')
class DisplayDriverPolicy(_DriverPolicyCases, unittest.TestCase):
    driver = 'rubylight-vdisplay'
    alternative = 'physical display'


@unittest.skipUnless(os.name == 'nt', 'Windows PowerShell')
class GamepadDriverPolicy(_DriverPolicyCases, unittest.TestCase):
    driver = 'rubylight-vgamepad'
    alternative = 'controller input'


class OfflineDriver(unittest.TestCase):
    """A signed driver whose signer's root Windows cannot fetch without the internet."""

    def test_both_drivers_say_to_connect_and_run_the_installer_again(self):
        for driver in ('rubylight-vdisplay', 'rubylight-vgamepad'):
            installer = (ROOT / 'rust/drivers' / driver / 'install-local.ps1').read_text(encoding='utf-8')
            [offline] = re.findall(r"if \(\$status -eq 'UnknownError'\) \{ throw '([^']+)' \}", installer)
            self.assertIn('connect it to the internet', offline)
            self.assertIn('run the Rubylight installer again', offline)
            # Before the general refusal, which would hide it, and before anything changes.
            self.assertLess(installer.index(offline), installer.index('has a signature Windows rejects'))
            self.assertLess(installer.index(offline), installer.index('$refusal = if'))
