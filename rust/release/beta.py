"""The beta, vX.Y.Z-beta.N: what beta.yml decides, starts and clears away. README.md in this folder explains it.
Nightjar gets one with the same number from the same commit (nightjar_beta.py).

  python rust/release/beta.py prepare
  python rust/release/beta.py plan --cut <sha> --notes <file> [--rehearse] [--rebuild]
  python rust/release/beta.py verify <commit>
  python rust/release/beta.py ready <tag> <commit>
  python rust/release/beta.py quiet <tag> <commit>
  python rust/release/beta.py start <workflow.yml> [name=value ...]
  python rust/release/beta.py wait <run> [--minutes 120]
  python rust/release/beta.py clean <run of beta.yml> <tag> [--mac <run of macos-host.yml>]
  python rust/release/beta.py prune [--dry-run]

prepare  sets the shared beta number in a clean checkout of main. Review and commit locally.
plan     takes main's newest green commit and the next number, for both apps. Then it decides whether the host gets a beta
         today. If so it writes the release text, pushes that commit as the beta's tag. There is none
         while a release is under way or when the host didn't change. --rehearse plans one even without changes.
verify   ends with 0 only for a commit on main, or one on top of main that changes nothing but the version, to a beta of the
         next one, and takes its workflows from a newer commit of main.
ready    ends with 0 only while the beta's tag points at its commit and no full release is as new. Also asked right
         before the login (signing-check.yml) and before it is published.
quiet    asks what ready does, for someone may run failed jobs again after `clean`. It waits for legacy runs outside the shared
         signing queue. Then it refuses after a failed login
         that nobody cleared (client/scripts/signing_logins.py), and writes go=false if a release began meanwhile.
start    starts a workflow on main and writes its run. `wait` ends with 0 only if that run ends green.
clean    deletes the tag, the draft and the kept signed files of a beta that wasn't published.
prune    deletes the betas older than the newest full release, of the newer ones all but the newest seven, and the release
         candidates (8.3.1-rc.N) that a published beta contains: hosts up to 8.3.0 read only the newest 30 releases, and
         the weekly version has to stay among them. Only betas that this workflow published. Also what a beta left that
         stopped before `clean` could: its tag, its draft and its kept signed files.

X.Y.Z is the version in the file next-version, or the patch after the newest full release once that is as new. So
8.3.1 < 8.3.2-beta.1 < 8.3.2-beta.2 < 8.3.2, also when 8.3.1 comes out between the two betas. Only before the first numbering, the version commit is on
top of main's commit, outside any branch: its only ref is the beta's tag. GitHub never lets a workflow's token tag a
commit whose workflows differ from those at main's head, and main moves on while a beta is made. So the commit takes
main's newest workflows, which are also the ones that build it, and is tagged before anything is built or signed.
"""
import argparse, base64, functools, json, math, os, pathlib, re, subprocess, sys, tempfile, time
import fragments, signed_files
sys.path.append(str(pathlib.Path(__file__).resolve().parents[2] / 'client/scripts'))
import signing_logins
from signed_files import Refused, api

ROOT = pathlib.Path(__file__).resolve().parents[2]
REPOSITORY = os.environ.get('GITHUB_REPOSITORY', 'RamazanKara/Rubylight')
PAGE = f'https://github.com/{REPOSITORY}'
NIGHTJAR = 'RamazanKara/nightjar'
TAG = re.compile(r'v(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?')
CANDIDATE = re.compile(r'v\d+\.\d+\.\d+-rc\.\d+')
KEEP = 7  # Betas newer than the full release.
# The files that carry the workspace version.
VERSIONED = ('Cargo.toml', 'Cargo.lock', 'rust/web/package.json', 'rust/web/package-lock.json')
# What the host is made of: rust-windows.yml's paths and the Mac app, less what only tests or releases it.
SOURCES = ('rust/**', 'client/protocol/**', 'packaging/linux/**', 'packaging/debian/**', 'packaging/macos/**',
           'packaging/dkms/**', 'kernel/rubylight-vdisplay/**',
           'client/app/src/main/jni/pyrowave-renderer/prebuilt/include/**', 'Cargo.*', 'rust-toolchain.toml', '.cargo/**',
           'third-party/**')
NOT_SOURCES = ('rust/**/*.md', 'rust/release/**', 'rust/tests/**', 'client/protocol/**/*.md', 'client/protocol/build-android.sh',
               'client/protocol/desktop/**', 'client/protocol/desktop-config/**', 'client/protocol/desktop-media/**',
               'client/protocol/desktop-ui/**', 'client/protocol/android/**', 'client/protocol/cli/**', 'client/protocol/ffi/**',
               'client/protocol/vendor/sdl3-src/**', 'client/protocol/vendor/rav1d/**', 'client/protocol/vendor/egui_glow/**')
TAKEN = 'rubylight-signed'  # beta.yml's own copy, once it has taken them.
MAC, MAC_IMAGE = 'macos-host.yml', 'rubylight-macos-signed-'  # and the commit it was built from.
HOST = [f':(top,glob){path}' for path in SOURCES] + [f':(top,exclude,glob){path}' for path in NOT_SOURCES]
ONLY_VERSION = 'Rubylight {}: only the version'
WORKFLOWS = '.github/workflows'
BOT = {'NAME': 'github-actions[bot]', 'EMAIL': '41898282+github-actions[bot]@users.noreply.github.com'}


def git(*arguments, tree=None, ok=(0,)):
    who = {f'GIT_{role}_{what}': value for role in ('AUTHOR', 'COMMITTER') for what, value in BOT.items()}
    done = subprocess.run(['git', *arguments], cwd=tree or ROOT, env=os.environ | who, capture_output=True, text=True, encoding='utf-8')
    if done.returncode not in ok:
        raise Refused(f'git {arguments[0]}: {done.stderr.strip()}')
    return done.stdout.strip()


def contains(newer, older, tree=None):
    """Whether `newer` has the commit `older` in its history. Also false for a commit this clone doesn't have."""
    return subprocess.run(['git', 'merge-base', '--is-ancestor', older, newer], cwd=tree or ROOT, capture_output=True).returncode == 0


def send(method, path, body=None, repository=REPOSITORY):
    done = subprocess.run(['gh', 'api', '-X', method, f'repos/{repository}/{path}', *(['--input', '-'] if body else [])],
                          input=json.dumps(body) if body else None, capture_output=True, text=True, encoding='utf-8', timeout=120)
    if done.returncode:
        raise Refused(f'{method} {path}: {(done.stderr or done.stdout).strip()}')
    return json.loads(done.stdout) if done.stdout.strip() else None


def output(**values):
    for name, value in values.items():
        line = f'{name}={str(value).lower() if isinstance(value, bool) else value}'
        print(line)
        if file := os.environ.get('GITHUB_OUTPUT'):
            with open(file, 'a', encoding='utf-8') as out:
                out.write(line + '\n')


def key(tag):
    """A full release's or beta's version for comparing, None for any other tag."""
    found = TAG.fullmatch(tag)
    return found and (int(found[1]), int(found[2]), int(found[3]), int(found[4]) if found[4] else math.inf)


def releases(repository=REPOSITORY):
    # The newest 100. The full release is among them: prune keeps the others few.
    return api('releases', '.[] | {id, tag: .tag_name, draft, pre: .prerelease, bot: (.author.login == "github-actions[bot]")} | tojson', repository)


def newest(every, beta):
    """The highest published beta's tag, or the highest full release's."""
    fits = [made['tag'] for made in every if not made['draft'] and key(made['tag'])
            and made['pre'] == beta and ('-' in made['tag']) == beta]
    return max(fits, key=key, default=None)


def next_version(commit, host, app):
    """X.Y.Z of a beta from this commit of main, given the releases of Rubylight and of Nightjar: both get the same."""
    full = max(key(tag) for every in (host, app) if (tag := newest(every, beta=False)))
    named = key('v' + git('show', f'{commit}:rust/release/next-version', ok=(0, 128)))
    major, minor, patch, _ = named if named and named > full else (*full[:2], full[2] + 1, None)
    return f'{major}.{minor}.{patch}'


def next_tag(commit, host, app):
    base = f'v{next_version(commit, host, app)}-beta.'
    # Also a tag whose beta was never published: no number is used twice.
    taken = [made['tag'] for made in (*host, *app)] + git('tag', '--list', f'{base}*').splitlines() + app_tags(base)
    return base + str(max((key(tag)[3] for tag in taken if tag.startswith(base) and key(tag)), default=0) + 1)


def app_tags(start):
    return api(f'git/matching-refs/tags/{start}', '.[].ref | ltrimstr("refs/tags/") | tojson', NIGHTJAR)


def cargo_version(text):
    return re.search(r'(?m)^version = "([^"]+)"', text)[1]


def unreleased(version, full):
    """The version if it is newer than the full release. A quick 8.3.1 from a branch of its own leaves main at 8.3.0."""
    found = key(f'v{version}')
    return None if found and (found <= key(full) or '-beta.' in version) else version


def under_way(full):
    """The version main already bears without a release: its signing and its tag come next."""
    [content] = api('contents/Cargo.toml?ref=main', '.content | tojson')
    return unreleased(cargo_version(base64.b64decode(content).decode('utf-8')), full)


def green(full):
    """Main's newest commit since the full release for which the tests, the packages and the checks of the tools passed.
    A push starts only the workflows whose files it changes, so the newest run up to a commit speaks for it."""
    ran = {workflow: {} for workflow in ('rust-windows.yml', 'developer-tools.yml')}
    for workflow, commits in ran.items():
        for made in signed_files.runs(workflow, 'push', green=False):
            commits.setdefault(made['sha'], made)

    @functools.cache
    def trouble(workflow, sha):
        made = ran[workflow][sha]
        if workflow == 'developer-tools.yml':
            # One that was cancelled or isn't done says nothing.
            return made['conclusion'] != 'success' and f'run {made["id"]} ended with {made["conclusion"] or "no result yet"}'
        try:
            signed_files.built(sha, ended=True)
        except Refused as reason:
            return str(reason)

    # The last is the full release's, or the one its branch left main at.
    line = [*git('rev-list', '--first-parent', f'{full}..HEAD').splitlines(), git('merge-base', full, 'HEAD')]
    for at, sha in enumerate(line):
        # Only one with a finished run of its own: right after a push GitHub may not list its other runs yet.
        if any(commits.get(sha, {}).get('conclusion') for commits in ran.values()):
            newest_runs = [(workflow, next((older for older in line[at:] if older in commits), None)) for workflow, commits in ran.items()]
            why = [f'{workflow}: {reason}' for workflow, tested in newest_runs if tested and (reason := trouble(workflow, tested))]
            if not why:
                return sha
            print(f'{sha}: {"; ".join(why)}')
    return None


def changes(since, commit, paths=HOST, tree=None):
    """What players may notice between two commits, from the commits' subjects."""
    subjects = git('log', '--no-merges', '--format=%s', f'{since}..{commit}', '--', *paths, tree=tree).splitlines()
    return [plain(subject) for subject in dict.fromkeys(subjects)
            if not re.fullmatch(r'beta-number: \d+\.\d+\.\d+-beta\.\d+', subject)]


def plain(subject):
    """A subject without its type, and without a name GitHub would notify."""
    text = re.sub(r'^[a-z]+(\([^)]*\))?!?:\s+', '', subject)
    if text.split(' ')[0].islower():
        text = text[0].upper() + text[1:]
    return re.sub(r'@(?=\w)', '@\u200b', text)


def fragments_at(commit, folder, tree):
    """The release-note fragments a commit holds, and their blobs."""
    lines = git('ls-tree', commit, '--', f'{folder}/', tree=tree).splitlines()
    return {line.split('\t')[1]: line.split()[2] for line in lines if line.endswith('.md') and not line.lower().endswith('/readme.md')}


def news(previous, commit, folder=fragments.NOTES_D, parse=fragments.parse, tree=None):
    """What the fragments say to players: the headline if it is new, [(topic, bullet)] that are new since the previous
    beta or full release, and those that an earlier beta had already. A full release empties the folder."""
    before, now = fragments_at(previous, folder, tree), fragments_at(commit, folder, tree)
    headline, new, known = '', [], []
    for path, blob in sorted(now.items()):
        text = git('show', blob, tree=tree)
        fresh = before.get(path) != blob
        if path.endswith(f'/{fragments.HEADLINE}'):
            headline = re.sub(r'(?s)<!--.*?-->', '', text).strip() if fresh else ''
            continue
        topic, lines = parse(text, path)
        bullets = re.split(r'\n(?=- )', '\n'.join(lines))
        (new if fresh else known).extend((topic, bullet) for bullet in bullets)
    return headline, new, known


def grouped(bullets, level):
    """The bullets under their topics, those without one last. The topic with the most to tell comes first."""
    topics = {}
    for topic, bullet in bullets:
        topics.setdefault(topic, []).append(bullet)
    order = sorted(topics, key=lambda topic: (not topic, -len(topics[topic])))
    return '\n\n'.join(f'{level} {topic or "And more"}\n\n' * (len(topics) > 1 or bool(topic)) + '\n'.join(topics[topic]) for topic in order)


def thanked(bullets):
    """The bullets without their thanks, and the thanks, each with what it is for. A bullet without a headline keeps its own."""
    rest, thanks = [], []
    for topic, bullet in bullets:
        if found := re.fullmatch(r'(?s)(- (\*\*.+?\*\*).*?)\s(Thanks to .*)', bullet):
            bullet = found[1]
            thanks.append(f'- {found[2]} {found[3]}')
        rest.append((topic, bullet))
    return rest, thanks


def notes(tag, commit, previous, full, lines, told):
    version, files = tag[1:], f'{PAGE}/releases/download/{tag}'
    downloads = (
        f'**[Download for Windows]({files}/rubylight-setup-{version}.exe)** · [Portable ZIP]({files}/rubylight-{version}-windows-x64.zip) · '
        f'[Debian and Ubuntu]({files}/rubylight-{version}-linux-x86_64.deb) · [Fedora and openSUSE]({files}/rubylight-{version}-linux-x86_64.rpm) · '
        f'[Arch Linux]({files}/rubylight-{version}-linux-x86_64.pkg.tar.zst) · [Mac]({files}/rubylight-{version}-macos-arm64.dmg) (follows a little later)')
    return page('Rubylight', PAGE, downloads, 'Settings → This PC → Updates → Beta releases',
                'turn off **Beta releases**, uninstall Rubylight, keep your settings and install', tag, commit, previous, full, lines, told)


def page(app, repository, downloads, switch, back, tag, commit, previous, full, lines, told):
    """The release text of Rubylight's or Nightjar's beta."""
    run = f'{PAGE}/actions/runs/{os.environ["GITHUB_RUN_ID"]}' if 'GITHUB_RUN_ID' in os.environ else f'{PAGE}/actions/workflows/beta.yml'
    headline, new, known = told
    new, thanks = thanked(new)
    subjects = '\n'.join(f'- {line}' for line in lines) or f'- Nothing in {app} itself.'
    folded = '<details><summary>{}</summary>\n\n{}\n\n</details>'.format
    return '\n\n'.join(part for part in [
        headline or f'**The newest {app}, before everyone else gets it.**',
        downloads,
        f'**Already on {app}?** Turn on **{switch}**, and it offers you the newest beta.',
        '### Thank you!\n\n' + '\n'.join(thanks) if thanks else '',
        f'### New since {previous[1:]}',
        grouped(new, '####') or subjects,
        folded(f'Already in the betas since {full[1:]}', grouped(known, '####')) if known else '',
        folded('Every change, one by one', subjects) if new else '',
        '### Good to know',
        f'This is a beta release for experienced players: the newest features and fixes, with a rough edge now and then. To go back to '
        f'the weekly version, {back} [{full[1:]}]({repository}/releases/tag/{full}) '
        'again. Or stay on this one until the next weekly version is offered to you.',
        f'[Every change since {previous[1:]}]({repository}/compare/{previous}...{tag}) · [How it was built]({run}), from {commit[:10]} on main',
    ] if part) + '\n'


def version_tree(commit, version, workflows):
    """The tree of main's commit with this version, set by the commit's own bump.py, and these workflows."""
    with tempfile.TemporaryDirectory() as folder:
        tree = pathlib.Path(folder) / 'tree'
        git('worktree', 'add', '--quiet', '--detach', str(tree), commit)
        try:
            subprocess.run([sys.executable, str(tree / 'rust/release/bump.py'), version], check=True, cwd=tree, stdout=subprocess.DEVNULL)
            git('add', *VERSIONED, tree=tree)
            git('rm', '-rq', '--cached', WORKFLOWS, tree=tree)
            git('read-tree', f'--prefix={WORKFLOWS}/', workflows, tree=tree)
            return git('write-tree', tree=tree)
        finally:
            git('worktree', 'remove', '--force', str(tree))


def version_commit(commit, version):
    """A commit on top of main's that only sets the version, so that the programs, packages and drivers bear it and the
    beta's tag holds exactly what was built. Its workflows are main's newest."""
    git('fetch', '--quiet', 'origin', 'main')
    return git('commit-tree', version_tree(commit, version, f'origin/main:{WORKFLOWS}'), '-p', commit, '-m',
               f'{ONLY_VERSION.format(version)}, on top of {commit[:10]}')


def verify(commit):
    """The commit of main that this one is, or is on top of as version_commit makes it."""
    if not re.fullmatch('[0-9a-f]{40}', commit):
        raise Refused('the commit must be its whole SHA')
    # GitHub also hands out the commits of forks by their SHA, so only the history of main counts.
    if contains('origin/main', commit):
        return commit
    parents = git('log', '-1', '--format=%P', commit).split()
    if len(parents) != 1 or not contains('origin/main', parents[0]):
        raise Refused(f'{commit} is neither on main nor right on top of it')
    since = git('rev-list', f'{parents[0]}..origin/main').splitlines()
    workflows = git('rev-parse', f'{commit}:{WORKFLOWS}')
    if workflows not in git('rev-parse', *(f'{sha}:{WORKFLOWS}' for sha in (parents[0], *since))).splitlines():
        raise Refused(f'{commit} has workflows that main never had since {parents[0]}')
    version = cargo_version(git('show', f'{commit}:Cargo.toml'))
    following = next_version(parents[0], releases(), releases(NIGHTJAR))
    if (not re.fullmatch(rf'{re.escape(following)}-beta\.\d+', version)
            or git('rev-parse', f'{commit}^{{tree}}') != version_tree(parents[0], version, workflows)):
        raise Refused(f"{commit} is not main's {parents[0]} with nothing but the version of a beta of {following}")
    return parents[0]


def check_cut_ready():
    """Refuse to cut a beta while translations are incomplete or drop-in fragments remain unfolded."""
    checks = (
        ('tools/i18n.py', [sys.executable, str(ROOT / 'tools/i18n.py'), 'check', '--cut'], 'translations are incomplete'),
        ('tools/generated_docs.py', [sys.executable, str(ROOT / 'tools/generated_docs.py'), 'fold-fragments', '--check'], 'unfolded credit/code-map fragments remain'),
    )
    for rel, cmd, label in checks:
        if not (ROOT / rel).is_file():
            continue
        res = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, encoding='utf-8', errors='replace')
        if res.returncode != 0:
            detail = (res.stderr or res.stdout).strip().splitlines()
            tail = '; '.join(detail[-5:]) if detail else f'exit {res.returncode}'
            raise Refused(f'Beta cut blocked: {label} ({tail})')


def prepare():
    if git('status', '--porcelain'):
        raise Refused('Prepare the next beta in a clean checkout')
    git('fetch', '--tags', 'origin', 'main')
    if git('rev-parse', 'HEAD') != git('rev-parse', 'origin/main'):
        raise Refused('Prepare the next beta from current main')
    host, app = releases(), releases(NIGHTJAR)
    if not newest(host, beta=False) or under_way(newest(host, beta=False)):
        raise Refused('A stable release is being prepared')
    tag = next_tag('HEAD', host, app)
    if cargo_version(git('show', 'HEAD:Cargo.toml')) == tag[1:]:
        raise Refused(f'Main already has {tag[1:]}')
    check_cut_ready()
    subprocess.run([sys.executable, str(ROOT / 'rust/release/bump.py'), tag[1:], '--beta-number'], check=True)


def plan(file, rehearse, cut=None, rebuild=False):
    def none(why):
        print(f'::notice::no beta today: {why}')
        output(go=False)

    every = releases()
    full, last = newest(every, beta=False), newest(every, beta=True)
    if not full:
        raise Refused('no full release among the newest 100')
    if version := under_way(full):
        return none(f'the release of {version} is under way')
    if not (commit := green(full)):
        if cut:
            raise Refused(f'No green main commit for {cut}. Wait for its checks and retry on main')
        return none(f'main has no green commit since {full}')
    if cut and (commit != cut or git('rev-parse', 'HEAD') != cut):
        raise Refused(f'The requested cut {cut} is not green. Wait for its checks and retry on main')
    # The jobs after the login run the beta's own commit's scripts, and Nightjar's its whole workflow.
    if not git('ls-tree', commit, '--', 'rust/release/next-version'):
        return none(f'{commit} is older than the daily beta itself')
    if why := patient(signing_logins.refusal):
        raise Refused(why)
    tag = next_tag(commit, every, releases(NIGHTJAR))
    current = cargo_version(git('show', f'{commit}:Cargo.toml'))
    numbered = '-beta.' in current
    if numbered and (current != tag[1:] or not re.search(
            rf'(?m)^\s*versionName "{re.escape(current)}"$', git('show', f'{commit}:client/app/build.gradle'))):
        raise Refused(f'Main must carry {tag[1:]} in both apps. Before the cut, run npm ci in rust/web and beta.py prepare in a clean checkout of main')
    if cut:
        tools = next(signed_files.runs('developer-tools.yml', 'push', commit=cut, green=False), None)
        if not tools or tools['conclusion'] != 'success':
            raise Refused(f'Developer workflow checks have not passed on {cut}')
        if numbered and not rebuild:
            # A client-only push can inherit host checks but has no packages of its own.
            # Refuse before either tag is possible. The reuse job checks again before signing.
            signed_files.source(cut, os.environ.get('NVIDIA') == 'true')
        output(reuse=numbered and not rebuild)
    output(tag=tag, main=commit)  # Nightjar's beta takes both, also on a day without a change to the host.
    previous = last if last and key(last) > key(full) else full
    lines = [] if contains(previous, commit) else changes(previous, commit)
    if not lines and not rehearse:
        return none(f"the host didn't change since {previous}")
    file.write_text(notes(tag, commit, previous, full, lines, news(previous, commit)), encoding='utf-8', newline='\n')
    print(f'::notice::{tag} from {commit}, {len(lines)} changes since {previous}')
    made = commit if numbered else version_commit(commit, tag[1:])
    git('-c', 'credential.helper=!gh auth git-credential', 'push', '--quiet', 'origin', f'{made}:refs/tags/{tag}')
    output(go=True, version=tag[1:], commit=made)


def tagged(tag):
    """What a tag points at, in a list that is empty without the tag."""
    return api(f'git/matching-refs/tags/{tag}', f'.[] | select(.ref == "refs/tags/{tag}") | .object.sha | tojson')


def ready(tag, commit):
    if (at := tagged(tag)) != [commit]:
        raise Refused(f'the tag {tag} is {f"at {at[0]}" if at else "gone"}, not at {commit}: start a new beta instead of running this one again')
    full = newest(releases(), beta=False)
    if not full or key(tag) <= key(full):
        raise Refused(f'{tag} is not newer than the full release {full}')


def patient(ask, tries=10):
    """What `ask` answers. One answer of GitHub's that didn't come must not cost the beta, only ten in a row. A Refused is an answer."""
    for left in reversed(range(tries)):
        try:
            return ask()
        except (RuntimeError, ValueError, subprocess.SubprocessError) as reason:
            if not left:
                raise
            print(f'asking again: {reason}', flush=True)
            time.sleep(30)


def quiet(tag, commit, minutes=180):
    patient(lambda: ready(tag, commit))
    end = time.monotonic() + minutes * 60
    while True:
        try:
            patient(signed_files.others)
            break
        except Refused as reason:
            if time.monotonic() > end:
                raise
            print(reason, flush=True)
            time.sleep(20)
    if why := patient(lambda: signing_logins.refusal()):
        raise Refused(why)
    if version := patient(lambda: under_way(newest(releases(), beta=False))):
        print(f'::notice::the release of {version} began meanwhile: the beta gives way')
        return output(go=False)
    output(go=True)


def start(workflow, values):
    answer = send('POST', f'actions/workflows/{workflow}/dispatches',
                  {'ref': 'main', 'inputs': dict(value.split('=', 1) for value in values), 'return_run_details': True})
    run = (answer or {}).get('workflow_run_id')
    if not run:
        raise Refused(f"GitHub started {workflow} but didn't name its run")
    print(f'::notice::{workflow}: {PAGE}/actions/runs/{run}')
    output(run=run)


def wait(run, minutes):
    end = time.monotonic() + minutes * 60
    while True:
        [now] = patient(lambda: api(f'actions/runs/{run}', '{status, conclusion} | tojson'))
        if now['status'] == 'completed':
            if now['conclusion'] != 'success':
                raise Refused(f'{PAGE}/actions/runs/{run} ended with {now["conclusion"]}')
            return
        if time.monotonic() > end:
            raise Refused(f'{PAGE}/actions/runs/{run} is still not done after {minutes} minutes')
        time.sleep(10)


def delete(tag, made, tagged, repository=REPOSITORY):
    """Deletes releases together with their tag. The tag goes first: one that a ruleset keeps, keeps its release too, and
    that is no reason to have no beta today."""
    if tagged:
        try:
            send('DELETE', f'git/refs/tags/{tag}', repository=repository)
        except Refused as reason:
            print(f'::warning::{tag} of {repository} stays, with its release: {reason}')
            return False
    for one in made:
        send('DELETE', f'releases/{one["id"]}', repository=repository)
    return True


def clean(run, tag, mac=None, minutes=60):
    """Also after a run that was stopped while the files were being signed: they come when the Signing check ends. Stops the Mac build."""
    if not (key(tag) and '-' in tag):
        raise Refused(f'{tag} is no beta')
    made = [made for made in patient(releases) if made['tag'] == tag]
    if any(not one['draft'] for one in made):
        raise Refused(f'{tag} is published, so nothing of it is deleted')
    if mac:
        try:
            send('POST', f'actions/runs/{mac}/cancel')
        except Refused as reason:
            print(reason)  # It had ended.
    if delete(tag, made, patient(lambda: tagged(tag))):
        print(f'::notice::deleted what {tag} left, a beta that was not published')
    end = time.monotonic() + minutes * 60
    going = 'select(.status != "completed") | .id | tojson'
    while busy := patient(lambda: api('actions/workflows/signing-check.yml/runs', f'.workflow_runs[] | {going}')
                          + (api(f'actions/runs/{mac}', going) if mac else [])):
        if time.monotonic() > end:
            raise Refused(f'run {busy[0]} is still not done. Delete the signed files it may leave by hand: {signed_files.KEPT}{run}, {MAC_IMAGE}*')
        time.sleep(30)
    patient(lambda: forget([{'id': run}], macs=[{'id': mac}] if mac else []))


def mac_images(run):
    """The signed images of this run of macos-host.yml that are a beta's. A full release's is built from a commit on main."""
    for files in api(f'actions/runs/{run}/artifacts', f'.artifacts[] | select(.name | startswith("{MAC_IMAGE}")) | {{id, name, expired}} | tojson'):
        sha = files['name'].removeprefix(MAC_IMAGE)
        if not contains('origin/main', sha) or '-beta.' in cargo_version(git('show', f'{sha}:Cargo.toml')):
            yield {**files, 'run': run}


def forget(betas, dry_run=False, macs=()):
    """Deletes the signed files kept of these runs of beta.yml and macos-host.yml. A published beta's are in its release."""
    for files in [*signed_files.kept(betas, green=False), *(files for made in betas for files in signed_files.artifacts(made['id'], TAKEN)),
                  *(files for made in macs for files in mac_images(made['id']))]:
        if not files['expired']:
            if not dry_run:
                send('DELETE', f'actions/artifacts/{files["id"]}')
            print(f'{"would delete" if dry_run else "deleted"} the signed files {files["id"]}, kept by run {files["run"]}')


def outdated(every):
    full, last = newest(every, beta=False), newest(every, beta=True)
    published = [made for made in every if made['pre'] and not made['draft']]
    betas = sorted((made for made in published if key(made['tag']) and '-' in made['tag']), key=lambda made: key(made['tag']), reverse=True)
    for at, made in enumerate(betas):
        if full and made['bot'] and (key(made['tag']) < key(full) or at >= KEEP):
            yield made
    for made in published:
        if CANDIDATE.fullmatch(made['tag']) and last and contains(last, made['tag']):
            yield made


def left(every, tags):
    """What beta.yml's token made for betas that were never published: drafts, and tags without even a draft."""
    betas = {tag for tag in tags if key(tag) and '-' in tag}
    ours = {tag for tag in betas if git('log', '-1', '--format=%s', tag).startswith(ONLY_VERSION.format(tag[1:]))}
    for made in every:
        if made['draft'] and made['bot'] and key(made['tag']) and '-' in made['tag'] and made['tag'] not in betas - ours:
            yield made
    for tag in ours - {made['tag'] for made in every}:
        yield {'id': None, 'tag': tag}


def prune(dry_run):
    """Only beta.yml runs this, one run at a time, so no other beta is under way."""
    every, tags = releases(), set(git('tag', '--list').splitlines())
    for made in [*outdated(every), *left(every, tags)]:
        if dry_run or delete(made['tag'], [made] if made['id'] else [], made['tag'] in tags):
            tags.discard(made['tag'])
            print(f'{"would delete" if dry_run else "deleted"} {made["tag"]}')
    # Kept files expire after seven days, and there is one run a day.
    runs = api(f'actions/workflows/{signed_files.BETA}/runs', '.workflow_runs[] | select(.status == "completed") | {id} | tojson')
    macs = [made for made in signed_files.runs(MAC, 'workflow_dispatch', green=False) if made['conclusion']]
    forget(runs[:15], dry_run, macs[:15])


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='what', required=True)
    commands.add_parser('prepare')
    command = commands.add_parser('plan')
    command.add_argument('--notes', type=pathlib.Path, required=True)
    command.add_argument('--rehearse', action='store_true')
    command.add_argument('--cut')
    command.add_argument('--rebuild', action='store_true')
    commands.add_parser('verify').add_argument('commit')
    for name in ('ready', 'quiet'):
        command = commands.add_parser(name)
        command.add_argument('tag')
        command.add_argument('commit')
    command = commands.add_parser('start')
    command.add_argument('workflow')
    command.add_argument('values', nargs='*')
    command = commands.add_parser('wait')
    command.add_argument('run', type=int)
    command.add_argument('--minutes', type=int, default=120)
    command = commands.add_parser('clean')
    command.add_argument('run', type=int)
    command.add_argument('tag')
    command.add_argument('--mac', type=int)
    commands.add_parser('prune').add_argument('--dry-run', action='store_true')
    args = parser.parse_args(arguments)
    try:
        if args.what == 'plan':
            plan(args.notes, args.rehearse, args.cut, args.rebuild)
        elif args.what == 'prepare':
            prepare()
        elif args.what == 'verify':
            print(f'{args.commit}: {verify(args.commit)} of main')
        elif args.what == 'ready':
            ready(args.tag, args.commit)
        elif args.what == 'quiet':
            quiet(args.tag, args.commit)
        elif args.what == 'start':
            start(args.workflow, args.values)
        elif args.what == 'wait':
            wait(args.run, args.minutes)
        elif args.what == 'clean':
            clean(args.run, args.tag, args.mac)
        else:
            prune(args.dry_run)
    except Refused as reason:
        print(f'::error::{reason}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
