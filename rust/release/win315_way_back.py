"""Test only, for the reporter of #315: 8.1.1, the test build over it, and 8.1.1 again, on a GitHub runner.

usage: win315_way_back.py --candidate DIR --published rubylight-setup-8.1.1.exe --sha256 SUM

It uses driver_update.py's helpers, and what that file says a runner cannot show holds here too: there is
no graphics card, so nothing is encoded and the change itself does not act. This shows only that both
setups go over each other and that drivers, certificates, settings and a pairing stay."""
import argparse, os, pathlib, sys
import driver_update as du

PUBLISHED = '8.1.1'
ENTRY = r'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Butterpollo'


def listed():
    """The version Windows shows under Apps."""
    return du.powershell(f"(Get-ItemProperty '{ENTRY}').DisplayVersion").strip()


def both():
    return du.wait_until('both drivers', lambda: (d := du.devices()).keys() == du.DEVICES.keys()
                         and all(one['status'] == 'OK' for one in d.values()) and d, 60, 2)


def same_pc(test, label, first):
    """Drivers, their publishers, certificates and everything else installers leave are as after `first`."""
    snapshot, devices, publishers = first
    test.check(f'{label}: both drivers are the ones before', both() == devices, f'{devices} to {du.devices()}')
    test.check(f'{label}: the drivers keep their publisher', du.publishers() == publishers, f'{publishers} to {du.publishers()}')
    now = du.snapshot()
    changed = {kind: [f'-{item}' for item in sorted(set(snapshot[kind]) - set(now[kind]))]
               + [f'+{item}' for item in sorted(set(now[kind]) - set(snapshot[kind]))] for kind in snapshot}
    changed = {kind: items for kind, items in changed.items() if items}
    test.check(f'{label}: certificates, driver packages, services and the rest stay as they were', not changed, changed)


def way_back(test, published, digest):
    check, step = test.check, test.step
    quiet = lambda setup: lambda: du.run([str(setup), '--quiet'], 420, ok=None).returncode
    with step('What is tested', needed=True):
        check('the published setup is the published file', du.sha256(published) == digest, du.sha256(published))
        check('the test build says that it is one', test.version == f'{PUBLISHED}+test.315', test.version)
        unsigned = du.signature_problems([test.setup, test.package / 'butterpollo.exe'])
        check('setup and host of the test build are unsigned', len(unsigned) == 2 and all(': NotSigned ' in line for line in unsigned), unsigned)
        wrong = du.signature_problems([(test.package / inf).with_suffix('.cat') for inf in du.INFS.values()])
        check('its two drivers are the signed ones', not wrong, wrong)
        du.stand_in_graphics_card()
    with step(f'Install {PUBLISHED}', needed=True):
        test.run_setup(f'Install {PUBLISHED}', quiet(published), clean=False, ok=(0, 3010))
        check(f'{PUBLISHED} answers', du.wait_until(PUBLISHED, du.host_version, 90) == PUBLISHED, du.host_version())
        first = (None, both(), du.publishers())
        saved = du.Saved(test, PUBLISHED)
        first = (du.snapshot(), *first[1:])
        files = du.tree(du.INSTALL)
        du.driver_signers(test.report.folder, 'published')
    with step('The test build over it', needed=True):
        test.run_setup('Test build', quiet(test.setup))
    test.installed('Test build')
    with step('The test build leaves the PC as it was'):
        check('Windows lists the test build', listed() == test.version, listed())
        same_pc(test, 'Test build', first)
        saved.kept('Test build')
    with step(f'{PUBLISHED} over the test build', needed=True):
        test.run_setup(f'Back to {PUBLISHED}', quiet(published))
        found = du.wait_until('an answer from the host', du.host_version, 90)
        check(f'Back: {PUBLISHED} answers', found == PUBLISHED, found)
        check(f'Back: the service runs', du.service() == 'Running', du.service())
        check(f'Back: Windows lists {PUBLISHED}', listed() == PUBLISHED, listed())
        now = du.tree(du.INSTALL)
        check('Back: every program file is the published one again', now == files, du.differences(files, now))
        same_pc(test, 'Back', first)
        saved.kept('Back')


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--candidate', type=pathlib.Path, required=True)
    parser.add_argument('--published', type=pathlib.Path, required=True)
    parser.add_argument('--sha256', required=True)
    args = parser.parse_args()
    sys.stdout.reconfigure(encoding='utf-8', errors='replace')
    if os.name != 'nt' or os.environ.get('GITHUB_ACTIONS') != 'true' or os.environ.get('RUNNER_ENVIRONMENT') != 'github-hosted':
        parser.error('it installs drivers: only a GitHub-hosted Windows runner may run it')
    os.environ.pop('PSModulePath', None)
    report = du.Report(pathlib.Path(os.environ['RUNNER_TEMP']) / 'driver-update' / 'evidence')
    try:
        with report.step('This PC and the test build', needed=True):
            test = du.Test(report, args.candidate.resolve())
            print(f'{test.version} in {test.setup.name}, drivers {test.driver_versions}')
        way_back(test, args.published.resolve(), args.sha256)
    except du.Stop as stopped:
        report.check(f'the rest of the run after "{stopped}"', False, 'not run')
    finally:
        du.collect(report.folder)
        code = report.finish()
        print('PASSED' if code == 0 else 'FAILED', report.folder, flush=True)
    return code


if __name__ == '__main__':
    sys.exit(main())
