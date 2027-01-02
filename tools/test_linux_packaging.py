#!/usr/bin/env python3
"""Linux package metadata and postinstall scriptlet invariants."""
import os
import pathlib
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent / 'packaging/linux'


def _posix_shell(name: str) -> str | None:
    if os.name != 'posix':
        return None
    return shutil.which(name)


class LinuxPackaging(unittest.TestCase):
    def test_postinstall_sets_sbin_path_before_admin_tools(self):
        script = ROOT / 'postinstall.sh'
        text = script.read_text(encoding='utf-8')
        if sh := _posix_shell('sh'):
            syntax = subprocess.run([sh, '-n', str(script)], capture_output=True, text=True)
            self.assertEqual(syntax.returncode, 0, syntax.stderr)

        path_match = re.search(
            r'^PATH="\$\{PATH:\+\$PATH:\}/usr/sbin:/sbin"$', text, re.MULTILINE
        )
        self.assertIsNotNone(
            path_match,
            'postinstall.sh must append /usr/sbin:/sbin to PATH for distros like openSUSE',
        )
        for tool in ('modprobe', 'udevadm', 'setcap'):
            tool_match = re.search(rf'\b{tool}\b', text)
            self.assertIsNotNone(tool_match, f'postinstall.sh missing {tool}')
            self.assertLess(
                path_match.start(),
                tool_match.start(),
                f'PATH must include /usr/sbin:/sbin before calling {tool}',
            )

    def test_the_group_for_early_controllers_comes_before_the_rules_that_name_it(self):
        # udev reads a group's number with its rules and doesn't read them again before they change,
        # so the group has to be there before the files are.
        create = "echo 'g rubylight-input -' | systemd-sysusers -"
        for script in (ROOT / 'preinstall.sh', ROOT.parent / 'debian/preinst', ROOT.parent / 'arch/rubylight.install'):
            self.assertIn(create, script.read_text(encoding='utf-8'), script)
            if sh := _posix_shell('sh'):
                syntax = subprocess.run([sh, '-n', str(script)], capture_output=True, text=True)
                self.assertEqual(syntax.returncode, 0, syntax.stderr)
        package = (ROOT / 'package.sh').read_text(encoding='utf-8')
        for hook in ('preinstall', 'preupgrade'):
            self.assertIn(f'{hook}: packaging/linux/preinstall.sh\n', package)
        stage = (ROOT / 'stage.sh').read_text(encoding='utf-8')
        self.assertIn('packaging/linux/sysusers.conf "$prefix/lib/sysusers.d/rubylight-input.conf"', stage)
        group = re.search(r'^g (\S+) -$', (ROOT / 'sysusers.conf').read_text(encoding='utf-8'), re.MULTILINE)
        self.assertIsNotNone(group)
        # Nobody is a member from the start, and the ordinary rule works without the group.
        self.assertNotRegex((ROOT / 'sysusers.conf').read_text(encoding='utf-8'), r'(?m)^m ')
        self.assertNotIn(group[1], (ROOT / '60-rubylight-input.rules').read_text(encoding='utf-8'))
        for name in ('45-rubylight-early-input', '71-rubylight-early-controllers'):
            self.assertIn(name, stage)
            rules = (ROOT / f'{name}.rules').read_text(encoding='utf-8')
            for line in rules.splitlines():
                if 'MODE=' in line:
                    self.assertIn(f'GROUP="{group[1]}", MODE="0660"', line)
                    # On a PC that doesn't use this, the devices stay as they are. Only the host
                    # makes the early ones. udev applies a static node's line without its conditions.
                    if 'RUBYLIGHT_EARLY' not in line:
                        members = f'PROGRAM=="/usr/bin/getent group {group[1]}", RESULT=="{group[1]}:*:*:?*", '
                        self.assertIn(members + 'GROUP=', line)
                    self.assertNotIn('static_node=', line)
            if udevadm := shutil.which('udevadm'):
                verify = subprocess.run([udevadm, 'verify', '--no-style', '--resolve-names=never', str(ROOT / f'{name}.rules')], capture_output=True, text=True)
                # Older systems have no such command.
                self.assertTrue(verify.returncode == 0 or 'verify' in verify.stderr.split('.rules')[0], verify.stderr)
        # Programs that open the devices for a group of their own come from 50 on.
        self.assertEqual([path.name for path in ROOT.glob('*early-input.rules')], ['45-rubylight-early-input.rules'])

    def test_removing_the_package_takes_the_devices_back_and_an_upgrade_never_does(self):
        self.assertIn('  postremove: packaging/linux/postremove.sh\n', (ROOT / 'package.sh').read_text(encoding='utf-8'))
        sh, bash = _posix_shell('sh'), _posix_shell('bash')
        if not sh or not bash or os.name == 'nt':
            self.skipTest('needs a POSIX shell')
        reset = [
            f'{command} /dev/{device}' if command.startswith('ch') else command.format(device)
            for device in ('uinput', 'uhid')
            for command in ('chown root:root', 'chmod 0600', 'udevadm control --reload', 'udevadm trigger --action=add --name-match={}', 'udevadm settle --timeout=10')
        ]
        with tempfile.TemporaryDirectory() as folder:
            folder = pathlib.Path(folder)
            log = folder / 'log'
            for name in ('chown', 'chmod', 'udevadm', 'modprobe', 'setcap', 'systemd-sysusers', 'groupadd', 'stat'):
                answer = 'echo "$GROUP_NOW"' if name == 'stat' else f'echo "{name} $*" >>"$LOG"'
                (folder / name).write_text(f'#!/bin/sh\n{answer}\n', encoding='utf-8')
                (folder / name).chmod(0o755)

            def ran(command, group='rubylight-input'):
                log.write_text('', encoding='utf-8')
                environment = os.environ | {'PATH': f'{folder}:{os.environ["PATH"]}', 'LOG': str(log), 'GROUP_NOW': group}
                subprocess.run(command, env=environment, check=True, capture_output=True, text=True)
                return log.read_text(encoding='utf-8').splitlines()

            script, debian = str(ROOT / 'postremove.sh'), str(ROOT.parent / 'debian/postrm')
            arch = lambda hook, version: [bash, '-c', f'. "$0"; {hook} {version}', str(ROOT.parent / 'arch/rubylight.install')]
            # dpkg, rpm's count of versions that stay, and pacman's version.
            removes = [[sh, script, how] for how in ('remove', 'purge', '0', '8.4.0-1', '8.4.0beta.1-1')]
            removes += [[sh, debian, how] for how in ('remove', 'purge')] + [arch('post_remove', '8.4.0-1')]
            for command in removes:
                self.assertEqual(ran(command), reset, command)
                for other in ('root', 'input', ''):
                    self.assertEqual(ran(command, other), [], (command, other))
            stays = ('upgrade 8.5.0', 'failed-upgrade 8.3.0', 'abort-install', 'abort-upgrade 8.3.0', 'disappear', '1', '2', '')
            for how in stays:
                self.assertEqual(ran([sh, script, *how.split()]), [], how)
                self.assertEqual(ran([sh, debian, *how.split()]), [], how)
            upgrades = [arch(hook, '8.5.0-1 8.4.0-1') for hook in ('pre_upgrade', 'post_upgrade')]
            upgrades += [[sh, str(ROOT / name)] for name in ('preinstall.sh', 'postinstall.sh')]
            for command in upgrades:
                self.assertFalse([line for line in ran(command) if line.startswith('ch')], command)

    def test_nix_builds_the_pinned_pyrowave(self):
        pinned = re.search(r'^PINNED_COMMIT=(\w+)$', (ROOT.parent.parent / 'rust/tools/build_pyrowave.sh').read_text(encoding='utf-8'), re.MULTILINE)
        nix = (ROOT.parent / 'nix/pyrowave.nix').read_text(encoding='utf-8')
        self.assertIn(f'commit = "{pinned[1]}";', nix, 'update the commit and the hashes in packaging/nix/pyrowave.nix')

    def test_nix_runs_its_own_getent_in_the_rules(self):
        package = (ROOT.parent / 'nix/package.nix').read_text(encoding='utf-8')
        self.assertIn('--replace-fail /usr/bin/getent ${getent}/bin/getent', package)

    def test_nix_finds_the_graphics_drivers_libraries(self):
        package = (ROOT.parent / 'nix/package.nix').read_text(encoding='utf-8')
        # autoPatchelfHook drops what another hook adds before it.
        self.assertIn('appendRunpaths = [ "/run/opengl-driver/lib" ];', package)

    def test_rpm_recommends_setcap_and_libpsx_across_fedora_and_opensuse(self):
        script = ROOT / 'package.sh'
        text = script.read_text(encoding='utf-8')
        if bash := _posix_shell('bash'):
            syntax = subprocess.run([bash, '-n', str(script)], capture_output=True, text=True)
            self.assertEqual(syntax.returncode, 0, syntax.stderr)

        rpm_block = re.search(
            r'^\s+rpm:\n(?P<body>(?:^\s{4,}.*\n)+)', text, re.MULTILINE
        )
        self.assertIsNotNone(rpm_block, 'package.sh missing overrides.rpm block')
        recommends = re.search(
            r'^\s+recommends:\s*\[(?P<items>[^\]]+)\]',
            rpm_block.group('body'),
            re.MULTILINE,
        )
        self.assertIsNotNone(recommends, 'package.sh missing overrides.rpm.recommends')
        items = [item.strip().strip('"\'') for item in recommends.group('items').split(',')]

        self.assertIn(
            '/usr/sbin/setcap',
            items,
            'RPM recommends must request /usr/sbin/setcap so openSUSE pulls libcap-progs and Fedora/RHEL pulls libcap',
        )
        self.assertIn(
            'libpsx.so.2()(64bit)',
            items,
            'RPM recommends must request libpsx.so.2()(64bit) so openSUSE pulls libpsx2 and Fedora/RHEL pulls libcap',
        )
        self.assertNotIn(
            'libcap',
            items,
            'bare libcap does not provide setcap on openSUSE (use /usr/sbin/setcap + libpsx.so.2()(64bit))',
        )

    def test_driver_package_never_stops_apt(self):
        # DKMS's own hook fails a kernel's installation if the driver doesn't compile for it.
        dkms = ROOT.parent / 'dkms'
        self.assertIn("sed -i '/^AUTOINSTALL=/d'", (dkms / 'package-deb.sh').read_text(encoding='utf-8'))
        for name in ('build', 'postinst', 'prerm', 'postrm'):
            script = dkms / 'deb' / name
            if sh := _posix_shell('sh'):
                syntax = subprocess.run([sh, '-n', str(script)], capture_output=True, text=True)
                self.assertEqual(syntax.returncode, 0, syntax.stderr)
            if name != 'postinst':
                self.assertTrue(script.read_text(encoding='utf-8').endswith('\nexit 0\n'), name)

    def test_arch_builds_a_beta_and_sorts_it_before_the_release(self):
        bash = _posix_shell('bash')
        if not bash:
            self.skipTest('needs bash')
        recipe = (ROOT.parent / 'arch/PKGBUILD').read_text(encoding='utf-8')
        # The programs name themselves by Cargo's version, so stage.sh reads that itself.
        self.assertIn('stage.sh" "$srcdir" "$pkgdir"\n', recipe)
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp)
            start = root / 'packaging/arch'
            start.mkdir(parents=True)
            (start / 'PKGBUILD').write_text(recipe, encoding='utf-8')
            for version, expected in (('8.3.2', '8.3.2'), ('8.3.2-beta.1', '8.3.2beta.1')):
                (root / 'Cargo.toml').write_text(f'[workspace.package]\nversion = "{version}"\n', encoding='utf-8')
                shown = subprocess.run(
                    [bash, '-c', 'startdir=$1; . "$1/PKGBUILD"; echo "$pkgver"', 'bash', str(start)],
                    capture_output=True, text=True, check=True,
                ).stdout.strip()
                self.assertEqual(shown, expected)
        if vercmp := _posix_shell('vercmp'):
            order = ['8.3.1', '8.3.2beta.9', '8.3.2beta.10', '8.3.2']
            for older, newer in zip(order, order[1:]):
                compared = subprocess.run([vercmp, older, newer], capture_output=True, text=True, check=True)
                self.assertEqual(compared.stdout.strip(), '-1', f'{older} {newer}')

    def test_every_package_makes_the_input_devices_usable_at_once(self):
        shell = _posix_shell('bash')
        if not shell:
            self.skipTest('needs bash')
        tools = 'modprobe() { echo modprobe "$@"; }; udevadm() { echo udevadm "$@"; }; setcap() { :; }; timeout() { shift; "$@"; }; '
        def run(script):
            shown = subprocess.run([shell, '-c', tools + script], capture_output=True, text=True, check=True).stdout
            return [line for line in shown.splitlines() if line.startswith(('modprobe', 'udevadm'))]
        expected = run((ROOT / 'postinstall.sh').read_text(encoding='utf-8'))
        self.assertIn('modprobe -a uinput uhid', expected)
        self.assertEqual(expected[-1], 'udevadm settle --timeout=10')
        install = (ROOT.parent / 'arch/rubylight.install').read_text(encoding='utf-8')
        for hook in ('post_install', 'post_upgrade'):
            self.assertEqual(run(f'{install}\n{hook}'), expected, hook)

    def test_nixos_module_gates_native_udp_port_on_single_constant(self):
        repo = ROOT.parent.parent
        module = (ROOT.parent / 'nix/module.nix').read_text(encoding='utf-8')
        gate = (repo / 'client/protocol/core/src/native_ports.rs').read_text(encoding='utf-8')
        # Nix must not parse Rust source text directly; it keeps a local boolean checked here.
        self.assertNotIn('builtins.readFile', module)
        self.assertNotIn('builtins.match', module)
        self.assertNotIn('native_ports.rs', module.split('nativePortsEnabled =', 1)[1])
        rust_pattern = r'(?m)^pub const ENABLED: bool = (true|false);$'
        nix_pattern = r'(?m)^\s*nativePortsEnabled = (true|false);$'
        rust_matches = re.findall(rust_pattern, gate)
        nix_matches = re.findall(nix_pattern, module)
        self.assertEqual(len(rust_matches), 1, rust_matches)
        self.assertEqual(len(nix_matches), 1, nix_matches)
        self.assertEqual(nix_matches[0], rust_matches[0])
        # Anchored regex ignores comments and catches any mismatch between Rust and Nix.
        self.assertEqual(
            re.findall(rust_pattern, f'// pub const ENABLED: bool = true;\n{gate}'),
            rust_matches,
        )
        flipped = gate.replace(
            f'pub const ENABLED: bool = {rust_matches[0]};',
            f'pub const ENABLED: bool = {"true" if rust_matches[0] == "false" else "false"};',
            1,
        )
        self.assertNotEqual(re.findall(rust_pattern, flipped)[0], nix_matches[0])
        # While off, allowedUDPPorts is omitted via mkIf rather than assigned [],
        # and the whole firewall block stays gated on cfg.openFirewall.
        self.assertNotIn('lib.optionals nativePortsEnabled', module)
        self.assertRegex(
            module,
            r'networking\.firewall = mkIf cfg\.openFirewall \([\s\S]*?'
            r'mkIf nativePortsEnabled\s*\{\s*allowedUDPPorts\s*=\s*\[\s*47984\s*\];\s*\}',
        )


    def test_no_package_script_waits_for_udev_without_an_end(self):
        # `udevadm trigger --settle` can wait for good, and then the update never ends (#595).
        scripts = [path for path in ROOT.parent.rglob('*') if path.is_file() and 'udevadm' in path.read_bytes().decode('utf-8', 'replace')]
        self.assertGreaterEqual(len(scripts), 5)
        for script in scripts:
            for line in script.read_text(encoding='utf-8').splitlines():
                if line.lstrip().startswith('#'):
                    continue
                self.assertNotRegex(line, r'udevadm trigger .*--settle', script)
                if 'udevadm settle' in line:
                    self.assertRegex(line, r'timeout \d+ udevadm settle --timeout=\d+', script)


if __name__ == '__main__':
    unittest.main()
