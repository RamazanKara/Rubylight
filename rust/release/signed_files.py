"""Which signed files a release takes. They are signed before the tag, by the Signing check with `keep`
(signing-check.yml), and go through the Driver update test (driver-update.yml, `signed_run`). The tag's
run signs nothing and logs in nowhere: it takes exactly those files, or stops and says what doesn't fit.
README.md in this folder has the order of a release.

  python rust/release/signed_files.py take --commit <sha> --version 8.2.0 --out <folder> [--build <run>]
  python rust/release/signed_files.py build --commit <sha>
  python rust/release/signed_files.py sums <folder> [--expect <sha256>]
  python rust/release/signed_files.py before-signing [--commit <sha>] [--keep]
  python rust/release/signed_files.py others
  python rust/release/signed_files.py before-signing --keep --beta <run> --commit <sha>
  python rust/release/signed_files.py take --beta <run> --version 8.2.1-beta.1 --out <folder>

`take` works on any PC with `gh`, so also before the tag. It only reads. All of this must fit:
  the build    main's green run of Rubylight Windows for exactly this commit, by a push or Run workflow
  the files    kept by a green Signing check of main for that build, whose number is in the artifact's name
  their bytes  the download has GitHub's own digest, and each file the checksum in SHA256SUMS
  the test     a green Driver update test of main, every part of it, on files with this SHA256SUMS; it
               leaves an artifact named after that file's SHA-256
The signatures themselves are checked on Windows afterwards (sign-artifacts.ps1 -Phase CheckSigned).

`build` prints the number of that build's run, of several the one whose files are signed. `sums` checks a folder of signed files against its
SHA256SUMS and prints that file's SHA-256. The other two are for the Signing check, before it logs in:
`before-signing` prints the build to sign, main's newest without --commit, and refuses while main's push run
of the commit is under way and to keep signed files of a commit twice; `others` refuses while a run that may log in to the same account is under way.

`--beta` names the run of beta.yml in place of the commit. It either pins the green main packages or builds them itself. The files, their bytes and their test must fit just the same.
"""
import argparse, itertools, json, os, pathlib, re, shutil, subprocess, sys, tempfile, zipfile
from driver_update import PARTS, api, sha256

KEPT = 'signed-files-before-release-'  # and the number of the build's run; signing-check.yml
TESTED = 'tested-signed-files-'  # and the SHA-256 of SHA256SUMS; driver-update.yml
PACKAGE = 'butterpollo-rust-windows-x64'
# A green run may have skipped a job: these say that the tests passed and the packages were made and installed.
# The release takes the unsigned Linux packages from the same run.
BUILT = {'checks', 'windows', 'installed', 'linux-package'}
# The same for the daily beta, whose run calls rust-windows.yml as its job `build`. That commit's tests passed on main (beta.py).
BETA, BETA_BUILT = 'beta.yml', {f'build / {job}' for job in BUILT - {'checks'}}
RED = {'failure', 'timed_out', 'startup_failure', 'action_required'}
# Nightjar's release run signs with the same account. The other two lead to one.
LOGINS = (('RamazanKara/nightjar', 'release.yml'), ('RamazanKara/nightjar', 'release-build.yml'), (None, 'nightjar-mirror.yml'))


class Refused(Exception):
    """Why files are not taken, for the person who reads the log."""


def sums(folder, version=None):
    """The SHA-256 of a folder's SHA256SUMS, once the folder holds one version's files and nothing else, all as it says."""
    there = {path.name for path in folder.iterdir()}
    found = [match[1] for name in there if (match := re.fullmatch(r'rubylight-setup-(.+)\.exe', name))]
    if len(found) != 1 or (version and found != [version]):
        raise Refused(f'expected one setup of {version or "one version"}, found {", ".join(sorted(there)) or "nothing"}')
    files = [f'rubylight-{found[0]}-windows-x64.zip', f'rubylight-setup-{found[0]}.exe']
    if there != {*files, 'SHA256SUMS'}:
        raise Refused(f'expected {", ".join(files)} and SHA256SUMS, found {", ".join(sorted(there))}')
    listed = (folder / 'SHA256SUMS').read_text(encoding='utf-8').splitlines()
    for name in files:
        if f'{sha256(folder / name)}  {name}' not in listed:
            raise Refused(f'{name} is not what SHA256SUMS says')
    if len(listed) != len(files):
        raise Refused('SHA256SUMS lists other files too')
    return sha256(folder / 'SHA256SUMS')


def runs(workflow, *events, commit=None, green=True):
    """A workflow's runs on this repository's main, the newest first. Never a pull request's, whose branch may be called main too."""
    for made in api(f'actions/workflows/{workflow}/runs?branch=main' + (f'&head_sha={commit}' if commit else ''),
                    '.workflow_runs[] | {id, event, conclusion, attempt: .run_attempt, sha: .head_sha, branch: .head_branch, '
                    'own: (.repository.id == .head_repository.id)} | tojson'):
        if (made['own'] and made['branch'] == 'main' and made['event'] in events and commit in (None, made['sha'])
                and (made['conclusion'] == 'success' or not green)):
            yield made


def artifacts(run, *names):
    # Asked run by run: among all of the repository's artifacts, those of pull requests can have any name.
    found = api(f'actions/runs/{run}/artifacts', '.artifacts[] | {id, name, expired, digest} | tojson')
    return [{**artifact, 'run': run} for artifact in found if artifact['name'] in names]


def passed(run):
    jobs = api(f'actions/runs/{run}/jobs', '.jobs[] | {name, conclusion} | tojson')
    return {job['name'] for job in jobs if job['conclusion'] == 'success'}


def builds(commit=None):
    """Main's runs that built and tested this commit, or any, the newest first."""
    for made in runs('rust-windows.yml', 'push', 'workflow_dispatch', commit=commit):
        if any(not package['expired'] for package in artifacts(made['id'], PACKAGE)) and BUILT <= passed(made['id']):
            yield made


def built(commit, ended=False):
    """The one of them that a release of this commit takes. `ended`: not while main's push run may still turn red."""
    # The tag's run refuses such a commit (rust-windows.yml, "Check main CI"), so nothing is signed for it either.
    pushed = next(runs('rust-windows.yml', 'push', commit=commit, green=False), None)
    if pushed and pushed['conclusion'] in RED:
        raise Refused(f'main\'s run {pushed["id"]} of {commit} ended with {pushed["conclusion"]}: re-run its failed jobs')
    if ended and pushed and not pushed['conclusion']:
        raise Refused(f'main\'s run {pushed["id"]} of {commit} is still under way, and if it ends red the tag is refused: wait for its end')
    every = list(builds(commit))[::-1]
    if not every:
        again = (f'main\'s run {pushed["id"]} of it was cancelled, often by a later push: it can be re-run, once no other build of main is '
                 'under way, which that would cancel. ' if pushed and pushed['conclusion'] == 'cancelled' else '')
        raise Refused(f'{again}main has no finished green build of {commit} with its package. If a build of this commit is still running, wait for it; '
                      'starting another cancels it. A push that changes only documents or the website makes none: then, while the commit '
                      'is main\'s newest, start one with "gh workflow run rust-windows.yml --ref main" and wait until it is green')
    # Of several, the one whose files are signed, otherwise the first.
    signed = {files['build'] for files in kept(every) if not files['expired']} if len(every) > 1 else ()
    return next((made for made in every if made['id'] in signed), every[0])


SOURCE = 'beta-source'
LINUX, NVIDIA = 'rubylight-linux-x86_64', PACKAGE + '-nvidia'


def source(commit, nvidia):
    """Pin one full green push, including the immutable IDs of the files it tested."""
    made = next(runs('rust-windows.yml', 'push', commit=commit, green=False), None)
    if not made or made['conclusion'] != 'success':
        raise Refused(f'No green main push of {commit}. Wait for all checks or retry that push')
    run = made['id']
    if not (BUILT | ({'nvidia'} if nvidia else set())) <= passed(run):
        raise Refused(f'Incomplete package checks in main run {run}')
    names = [PACKAGE, LINUX] + ([NVIDIA] if nvidia else [])
    files = artifacts(run, *names)
    if (sorted(f['name'] for f in files) != sorted(names)
            or any(f['expired'] or not re.fullmatch('sha256:[0-9a-f]{64}', f['digest'] or '') for f in files)):
        raise Refused(f'Missing, duplicate, expired or unverified packages in main run {run}')
    return dict(commit=commit, run=run, attempt=made['attempt'], files={f['name']: f for f in files})


def receipt(run, commit):
    with tempfile.TemporaryDirectory() as work:
        folder = pathlib.Path(work) / 'source'
        manifests = artifacts(run, SOURCE)
        if len(manifests) != 1 or manifests[0]['expired']:
            raise Refused(f'No unique live source receipt for beta run {run}')
        [manifest] = manifests
        download(manifest, folder)
        pinned = json.loads((folder / 'source.json').read_text(encoding='utf-8'))
    if pinned != source(commit, NVIDIA in pinned['files']):
        raise Refused(f'Main build changed since beta run {run} selected its packages')
    return pinned


def fetch(run, name, out):
    made = beta_build(run)
    if 'source' in made:
        file = made['source']['files'][name]
    else:
        [file] = artifacts(run, name)
    download(file, out)
    print(f"Verified {name} from run {file['run']}, artifact {file['id']}, {file['digest']}")


def beta_build(run):
    """A run of the daily beta on main, once its build is there. The run itself is still going: it waits for the signing."""
    [made] = api(f'actions/runs/{run}', '{id, path, event, sha: .head_sha, branch: .head_branch, '
                                        'own: (.repository.id == .head_repository.id)} | tojson')
    if not (made['own'] and made['branch'] == 'main' and made['path'] == f'.github/workflows/{BETA}'
            and made['event'] in ('schedule', 'workflow_dispatch')):
        raise Refused(f'run {run} is no daily beta of main')
    jobs = passed(run)
    if {'plan', 'reuse'} <= jobs:
        return made | {'source': receipt(run, made['sha'])}
    if not BETA_BUILT <= jobs or all(package['expired'] for package in artifacts(run, PACKAGE)):
        raise Refused(f'the daily beta {run} has no finished green build with its package')
    return made


def kept(every, green=True):
    """The signed files main's Signing checks have kept of these builds."""
    names = {KEPT + str(made['id']): made['id'] for made in every}
    checks = itertools.islice(runs('signing-check.yml', 'workflow_dispatch', green=green), 30)
    return [{**files, 'build': names[files['name']]} for made in checks for files in artifacts(made['id'], *names)]


def download(artifact, folder):
    """An artifact's files, once the download has the digest GitHub keeps for it."""
    repository = os.environ.get('GITHUB_REPOSITORY', 'RamazanKara/Rubylight')
    packed = folder.with_suffix('.zip')
    with open(packed, 'wb') as out:
        subprocess.run(['gh', 'api', f'repos/{repository}/actions/artifacts/{artifact["id"]}/zip'], stdout=out, check=True, timeout=600)
    if artifact['digest'] != f'sha256:{sha256(packed)}':
        raise Refused(f'the download is not what GitHub keeps: {sha256(packed)} instead of {artifact["digest"]}')
    folder.mkdir()
    with zipfile.ZipFile(packed) as files:
        names = set()
        for member in files.namelist():
            if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._+-]*', member) or member.casefold() in names:
                raise Refused(f'Unexpected artifact path: {member!r}')
            names.add(member.casefold())
        files.extractall(folder)
    packed.unlink()


def tested(digest, signed_run):
    """The green Driver update test of the files with this SHA256SUMS."""
    for made in itertools.islice(runs('driver-update.yml', 'workflow_dispatch'), 30):
        if artifacts(made['id'], TESTED + digest) and PARTS <= passed(made['id']):
            return made['id']
    raise Refused(f'no green Driver update test of exactly these files (SHA256SUMS {digest}). Run it on main with signed_run {signed_run}')


def take(commit, version, out, build=None, beta=None):
    made = beta_build(beta) if beta else built(commit)
    found = made['id']
    if build not in (None, found):
        raise Refused(f'the build of {commit} is run {found}, not {build}')
    fits, why = [], []
    with tempfile.TemporaryDirectory() as temporary:
        for files in kept([made]):
            folder = pathlib.Path(temporary) / str(files['id'])
            try:
                if files['expired']:
                    raise Refused('its files are no longer kept')
                download(files, folder)
                digest = sums(folder, version)
                fits.append((files['run'], tested(digest, files['run']), digest, folder))
            except Refused as reason:
                why.append(f'Signing check {files["run"]}: {reason}')
        for line in why:
            print(line)
        if not fits:
            raise Refused('; '.join(why) or f'no Signing check has kept signed files of build {found}. Run it on main with keep and '
                          f'{f"beta_run {beta} and the commit of its tag" if beta else f"commit {commit}"}, then the Driver update test with its number as signed_run')
        if len(fits) > 1:
            raise Refused(f'Signing checks {" and ".join(str(fit[0]) for fit in fits)} both kept tested files of build {found}: '
                          'delete the artifact that is not meant')
        signed_run, test_run, digest, folder = fits[0]
        shutil.copytree(folder, out)
    print(f'::notice::{version}: build {found}{"" if beta else f" of {commit}"}, signed by Signing check {signed_run}, '
          f'tested by Driver update test {test_run}, SHA256SUMS {digest}')


def before_signing(commit, keep, beta=None):
    """The build a Signing check signs."""
    if beta and not (commit and keep):
        raise Refused('a beta is signed to be kept, and needs the commit its tag points at')
    if keep and not commit:
        raise Refused('keep needs the commit that is going to be tagged')
    if commit and not re.fullmatch('[0-9a-f]{40}', commit):
        raise Refused('the commit must be its whole SHA')
    if beta:
        made = beta_build(beta)
        if 'source' in made and made['sha'] != commit:
            raise Refused('The beta tag and source run must have the same commit')
    elif commit:
        made = built(commit, ended=True)
    elif not (made := next(builds(), None)):
        raise Refused('main has no finished green build with its package')
    # Of every run of the commit, also one that was re-run and isn't green any more, and by a check that failed after
    # keeping them: two different signed files of one commit must never be about.
    every = [made] if beta else runs('rust-windows.yml', 'push', 'workflow_dispatch', commit=commit, green=False) if keep else ()
    there = [f'{files["id"]} (build {files["build"]})' for files in kept(every, green=False) if not files['expired']]
    if there:
        raise Refused(f'signed files of {commit} are kept already: artifact {", ".join(there)}. Take them, or if they are no good, '
                      'delete them first: gh api -X DELETE repos/RamazanKara/Rubylight/actions/artifacts/<number>')
    print(f'::notice::signing the build of {commit or made["sha"]}, run {made["id"]}', file=sys.stderr)
    return made['id']


def others():
    """Refuses while a run is under way that may log in to the same account."""
    sys.path.append(str(pathlib.Path(__file__).resolve().parents[2] / 'client/scripts'))
    import signing_logins
    busy = []
    for repository, workflow in LOGINS:
        try:
            made = list(signing_logins.active(repository or signing_logins.SIGNING_CHECK[0], workflow))
        except RuntimeError as reason:
            # Nightjar has no such workflow, and so no run of it, until the mirror brought it over. No other missing answer is a no.
            if workflow != 'release-build.yml' or 'HTTP 404' not in str(reason):
                raise
            made = []
        for run in made:
            # The mirror and dispatcher can only start a release on Nightjar main.
            sha = run.get('head_sha') if workflow == 'release.yml' else 'main' if run.get('head_sha') else None
            if sha and signing_logins.coordinated(*signing_logins.WORKFLOWS[1], sha):
                continue
            busy.append(f'{workflow} run {run["id"]} is {run["status"]}')
    if busy:
        raise Refused(f'never two logins at once: {"; ".join(busy)}. Nothing was sent, no login was used. Wait for the end, then run this again')


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='what', required=True)
    command = commands.add_parser('take')
    command.add_argument('--version', required=True)
    command.add_argument('--out', type=pathlib.Path, required=True)
    command.add_argument('--build', type=int)
    which = command.add_mutually_exclusive_group(required=True)
    which.add_argument('--commit')
    which.add_argument('--beta', type=int)
    commands.add_parser('build').add_argument('--commit', required=True)
    command = commands.add_parser('sums')
    command.add_argument('folder', type=pathlib.Path)
    command.add_argument('--expect')
    command = commands.add_parser('before-signing')
    command.add_argument('--commit')
    command.add_argument('--keep', action='store_true')
    command.add_argument('--beta', type=int)
    command = commands.add_parser('source')
    command.add_argument('commit')
    command = commands.add_parser('fetch')
    command.add_argument('run', type=int)
    command.add_argument('name', choices=(PACKAGE, LINUX, NVIDIA))
    command.add_argument('out', type=pathlib.Path)
    commands.add_parser('others')
    args = parser.parse_args(arguments)
    try:
        if args.what == 'take':
            take(args.commit, args.version, args.out, args.build, args.beta)
        elif args.what == 'build':
            print(built(args.commit)['id'])
        elif args.what == 'before-signing':
            print(before_signing(args.commit, args.keep, args.beta))
        elif args.what == 'source':
            pinned = source(args.commit, os.environ.get('NVIDIA') == 'true')
            pathlib.Path('source.json').write_text(json.dumps(pinned), encoding='utf-8')
            print(json.dumps(pinned))
        elif args.what == 'fetch':
            fetch(args.run, args.name, args.out)
        elif args.what == 'others':
            others()
        else:
            digest = sums(args.folder)
            if args.expect not in (None, digest):
                raise Refused(f'other signed files than expected: SHA256SUMS {digest} instead of {args.expect}')
            print(digest)
    except Refused as reason:
        print(f'::error::{reason}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
