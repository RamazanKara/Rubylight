"""GitHub CI status and check lane: inspect main or watch a pushed wip/** branch, emit bounded digests.

python tools/ci.py [branch] [--dispatch host,android,macos,ios,webos,windows,tools,www,windows-arm64|all] [--anyway]
                    [--resume] [--expect-head SHA] [--timeout SECONDS] [--keep-going] [--no-wait] [--json | --events]

Pushes nothing: push the branch yourself (`git push origin HEAD:wip/<topic>`).
When `branch` is omitted, defaults to the currently checked-out git branch (`main` is read-only:
--dispatch is refused on `main`, while status and --json digests work for `main` as well as `wip/**`).
A push to wip/** runs the host (rust-windows.yml), Nightjar (nightjar-android.yml,
nightjar-webos.yml, nightjar-windows.yml), tools, Website and optional Windows ARM64 workflows whose
path filters match. Website checks Markdown too. Only main mirrors client/. Macs are scarce, so
nightjar-macos.yml and nightjar-ios.yml run by themselves on main only: start them once per finished
batch with `--dispatch macos,ios`. They start only once Linux has compiled the same commit
(Nightjar Android's desktop-lint job, which also checks the code for Macs): on 2026-12-22 six Mac jobs failed on one
compile error that job had found. --anyway skips that. Main takes over what passed on the same commit. GitHub
compares a push with the branch's previous head, so a later docs push can skip
the builds the branch as a whole needs. --dispatch
starts the named workflows on the branch anyway (workflow_dispatch ignores path
filters). On failures, fetches failed job log tails and emits a bounded <=40-line
structured failure digest (and machine-readable JSON with --json). It stops at the
first red job, while others still run, and names it; it cancels nothing
(`gh run cancel <id>` does), and --keep-going waits for all results. Exit codes:
0 passed or polling with --no-wait, 1 a run failed or was cancelled, 2 missing runs, 3 timed out.
Use JSON ready and readiness for the batch verdict. Polling still reports all observed runs, including
optional ones. A plain --dispatch watches only new runs, so cannot establish batch readiness.
Use --resume --dispatch macos,ios on wip/** to watch the entire batch including both Macs.
It starts only missing workflows for this branch and commit, never reruns a failure.
Pushes also count for non-Mac workflows. A resumed Mac batch requires the Intel test.
--resume alone watches without starting or retrying any workflow.
"""
import argparse, functools, hashlib, json, pathlib, re, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import build_lock, log_digest

ROOT = pathlib.Path(__file__).resolve().parents[1]
REPO = 'RamazanKara/Rubylight'
DIGEST_MAX_LINES = log_digest.DIGEST_MAX_LINES
WORKFLOWS = {
    'host': 'rust-windows.yml',
    'android': 'nightjar-android.yml',
    'macos': 'nightjar-macos.yml',
    'ios': 'nightjar-ios.yml',
    'webos': 'nightjar-webos.yml',
    'windows': 'nightjar-windows.yml',
    'tools': 'developer-tools.yml',
    'www': 'www.yml',
    'windows-arm64': 'nightjar-windows-arm64.yml',
    'mirror': 'nightjar-mirror.yml',
    'macos-host': 'macos-host.yml',
}
WORKFLOW_NAMES = {
    'host': 'Rubylight Windows',
    'android': 'Nightjar Android',
    'macos': 'Nightjar macOS',
    'ios': 'Nightjar iOS',
    'webos': 'Nightjar webOS',
    'windows': 'Nightjar Windows',
    'tools': 'Developer workflow checks',
    'www': 'Website',
    'windows-arm64': 'Nightjar Windows ARM64',
    'mirror': 'Nightjar mirror',
    'macos-host': 'macOS host',
}
# Keep --dispatch all's original scope. The mirror publishes to another repository.
DISPATCH = [k for k in WORKFLOWS if k not in ('mirror', 'macos-host')]
DISPATCH_ALL = [k for k in DISPATCH if k not in ('www', 'windows-arm64')]
# The Macs, and the quick job that must have compiled the commit before one is used.
SCARCE = ('macos', 'ios')
MAC_WORKFLOWS = frozenset(WORKFLOW_NAMES[k] for k in SCARCE)
OPTIONAL = (*SCARCE, 'windows-arm64')
COMPILES = ('android', 'desktop-lint')
SETTLE_SECONDS = 90
_ANSI_RE = log_digest.ANSI_RE
_ISO_TS_RE = log_digest.ISO_TS_RE


# GitHub or the network is away for a moment, as gh says it.
AWAY = re.compile(r'HTTP 5\d\d|timed? ?out|connection (?:reset|refused)|no such host|error connecting', re.I)


def run(*command, check=True, again=()):
    """The output of `command`, which runs once more after each wait in `again` while GitHub is away."""
    for wait in (*again, None):
        out = subprocess.run(command, capture_output=True, text=True, encoding='utf-8', cwd=ROOT)
        if not out.returncode or wait is None or not AWAY.search(out.stderr or ''):
            break
        time.sleep(wait)
    if check and out.returncode:
        raise SystemExit(f'{" ".join(command)} failed: {(out.stderr or out.stdout).strip()}')
    return out.stdout


def gh(*args, check=True):
    # Asking twice is harmless, starting a run twice is not: the first try may have arrived.
    starts = args[:2] in (('workflow', 'run'), ('run', 'rerun'))
    return run('gh', '-R', REPO, *args, check=check, again=() if starts else (5, 15, 30, 60, 120))


def glob_regex(pattern):
    """GitHub's filter pattern syntax: ** crosses folders (**/ also matches none), * and ? do not."""
    out, i = '', 0
    while i < len(pattern):
        if pattern.startswith('**/', i):
            out += '(?:.*/)?'
            i += 3
        elif pattern.startswith('**', i):
            out += '.*'
            i += 2
        elif pattern[i] == '*':
            out += '[^/]*'
            i += 1
        elif pattern[i] == '?':
            out += '[^/]'
            i += 1
        else:
            out += re.escape(pattern[i])
            i += 1
    return re.compile(out + r'\Z')


@functools.cache
def path_filter(workflow):
    """The push trigger's branch patterns and path patterns (None: every path)."""
    import yaml
    data = yaml.safe_load((ROOT / '.github/workflows' / workflow).read_text(encoding='utf-8'))
    on = data.get('on', data.get(True)) or {}
    push = on.get('push') or {}
    return push.get('branches') or [], push.get('paths')


def triggers(patterns, files):
    """Whether a push changing files runs a workflow with these path patterns (the last match wins)."""
    if patterns is None:
        return bool(files)
    compiled = [(p.startswith('!'), glob_regex(p.lstrip('!'))) for p in patterns]
    for name in files:
        included = False
        for negated, regex in compiled:
            if regex.match(name):
                included = not negated
        if included:
            return True
    return False


def branch_matches(patterns, branch):
    return any(glob_regex(p).match(branch) for p in patterns)


def expected(branch, files):
    """The workflows a push of these files to branch starts, by their push filters."""
    found = []
    for key, workflow in WORKFLOWS.items():
        branches, paths = path_filter(workflow)
        if branch_matches(branches, branch) and triggers(paths, files):
            found.append(key)
    return found


def current_branch():
    """Return the currently checked-out local branch name (or 'main' when detached)."""
    name = run('git', 'rev-parse', '--abbrev-ref', 'HEAD', check=False).strip()
    return name if name and name != 'HEAD' else 'main'


def remote_head(branch):
    line = run('git', 'ls-remote', 'origin', f'refs/heads/{branch}').strip()
    return line.split()[0] if line else None


def changed_files(base, sha):
    """Include both names on a rename so both paths can trigger workflows."""
    paths = run('git', 'diff', '--name-only', '-z', '--no-renames', base, sha)
    return [path for path in paths.split('\0') if path]


def branch_files(sha):
    """Files the branch changes against main (a hint: GitHub filters each push on its own diff)."""
    try:
        run('git', 'fetch', '-q', 'origin', 'main')
        base = run('git', 'merge-base', 'FETCH_HEAD', sha).strip()
        return changed_files(base, sha)
    except SystemExit:
        # A stale origin/main can hide required checks.
        return None


def api(path):
    """Read-only GitHub evidence. Unavailable evidence cannot prove a pass."""
    try:
        return json.loads(run('gh', 'api', f'repos/{REPO}/{path}', again=(5, 15)))
    except (SystemExit, ValueError):
        return None


def main_files(sha):
    """A fast-forward may push several commits. The last commit alone is not the push diff."""
    for event in api('events?per_page=100') or []:
        push = event.get('payload', {})
        if event['type'] == 'PushEvent' and push.get('ref') == 'refs/heads/main' and push.get('head') == sha:
            before = push.get('before')
            if not before:
                return None
            # A release often exceeds the compare API's 300-file cap. A local
            # checkout can prove the full push diff without a second request.
            if re.fullmatch('[a-f0-9]{40}', before):
                try:
                    run('git', 'merge-base', '--is-ancestor', before, sha)
                    return changed_files(before, sha)
                except SystemExit:
                    pass  # The checkout may not have these commits yet.
            diff = api(f'compare/{before}...{sha}') or {}
            files = diff.get('files')
            if diff.get('status') == 'ahead' and files is not None and len(files) < 300:
                return [f[k] for f in files for k in ('filename', 'previous_filename') if k in f]
            return None
    return None


def runs_for(branch, sha, dispatches=()):
    fields = 'databaseId,workflowName,headBranch,headSha,status,conclusion,event,url,createdAt,updatedAt,startedAt,attempt'
    limit = 1000 if dispatches else 50
    query = ('run', 'list', '--branch', branch, '--commit', sha, '--limit', str(limit), '--json', fields)
    if branch == 'main':
        # Issues and cache maintenance also run on main's HEAD and can fill
        # the entire first page before a single build appears.
        def by_event(event):
            return json.loads(gh(*query, '--event', event) or '[]')

        with ThreadPoolExecutor(max_workers=3) as pool:
            data = [r for group in pool.map(by_event, ('push', 'workflow_dispatch', 'workflow_run')) for r in group]
    else:
        raw = gh(*query)
        data = json.loads(raw or '[]')
        if dispatches and (not raw or len(data) >= limit or any(not r.get('headBranch') for r in data)):
            raise SystemExit('Incomplete run list. Cannot safely resume dispatches.')
    # Only the Macs require a manual run on wip/**. Other pushes compete with
    # manual runs for the latest verdict, including a failure after a green run.
    manual = MAC_WORKFLOWS.intersection(dispatches)
    return [r for r in data if r['headSha'] == sha and r.get('headBranch', branch) == branch
            # A manual host release can check out a different commit via inputs.commit.
            and (branch != 'main' or r['workflowName'] != WORKFLOW_NAMES['macos-host'] or r['event'] == 'push')
            and (r['workflowName'] not in manual or r['event'] == 'workflow_dispatch') and (
        r['event'] in ('push', 'workflow_dispatch') or
        # A non-push upstream run triggers a skipped mirror. It says nothing
        # about the real mirror push for this commit.
        (r['event'] == 'workflow_run' and r['workflowName'] == WORKFLOW_NAMES['mirror']
         and r.get('conclusion') != 'skipped'))]


def run_order(r):
    # A rerun keeps its original creation time. IDs break ties between dispatches in the same second.
    return r.get('startedAt') or r['createdAt'], r['databaseId'], r.get('attempt', 1)


def latest_runs(runs):
    return {r['workflowName']: r for r in sorted(runs, key=run_order)}


def run_view(run_id, fields='jobs'):
    return json.loads(gh('run', 'view', str(run_id), '--json', fields, check=False) or '{}')


def compiled(branch, sha, earlier=(), *, dispatches=(), allow_logs=False):
    """What the COMPILES job says of this commit: its conclusion, 'pending', or None where no run has it. Runs in
    `earlier` don't count."""
    workflow, wanted = WORKFLOW_NAMES[COMPILES[0]], COMPILES[1]
    runs = [r for r in runs_for(branch, sha, dispatches) if r['workflowName'] == workflow and r['databaseId'] not in earlier]
    for run_info in sorted(runs, key=run_order, reverse=True):
        jobs = run_view(run_info['databaseId']).get('jobs', [])
        job = next((j for j in jobs if j.get('name') == wanted), None)
        if job and job.get('conclusion') not in ('skipped', 'cancelled'):
            return job.get('conclusion') or 'pending'
        if run_info['status'] != 'completed':
            return 'pending'
        # already-green can skip desktop-lint after a push of this SHA on another branch.
        # Apply the same source, attempt and job checks as the final verdict.
        if (allow_logs and run_info['event'] == 'push' and run_info['conclusion'] == 'success'
                and any(j.get('name') == 'gate' and j.get('conclusion') == 'success' for j in jobs)):
            payload = dict(database_id=run_info['databaseId'], attempt=run_info['attempt'])
            check_jobs(COMPILES[0], branch, run_info, payload, allow_logs)
            if 'reused_from' in payload:
                return 'success'
    return None


def wait_until_compiled(branch, sha, args, earlier=(), deadline=None, dispatches=()):
    """None once the commit compiles, else why the Macs stay off and the exit code for it."""
    started = time.monotonic()
    while True:
        state = compiled(branch, sha, earlier, dispatches=dispatches,
                         allow_logs=args.resume and args.digest_lines > 0)
        now = time.monotonic()
        waited = now - started
        if state == 'success':
            return None
        if state not in ('pending', None):
            return f'No Mac started: {COMPILES[1]} did not pass on {sha[:9]} ({state}). Fix that first.', 1
        if state is None and (args.no_wait or waited >= args.settle):
            return (f'No Mac started: nothing has compiled {sha[:9]} on Linux yet. '
                    f'Add {COMPILES[0]} to --dispatch.'), 2
        remaining = (deadline if deadline is not None else started + args.timeout) - now
        if args.no_wait or remaining <= 0:
            return f'No Mac started: {COMPILES[1]} is still running on {sha[:9]}.', 3
        time.sleep(min(args.poll, remaining))


def only_lacked_a_machine(run_info):
    """Whether a failed run of the Macs has no other fault than jobs GitHub found no machine for in half an hour."""
    if run_info['conclusion'] != 'failure' or run_info['workflowName'] not in MAC_WORKFLOWS:
        return False
    jobs = run_view(run_info['databaseId']).get('jobs', [])
    bad = [job for job in jobs if job.get('conclusion') not in ('success', 'skipped')]
    return bool(bad) and all(job.get('conclusion') == 'cancelled' and not job.get('steps') for job in bad)


def failed_jobs_detail(run_id):
    """Return failed jobs for a run with conclusion and failed step names."""
    out = []
    for job in run_view(run_id).get('jobs', []):
        conclusion = job.get('conclusion')
        if conclusion not in ('success', 'skipped', None):
            steps = [
                s['name']
                for s in job.get('steps', [])
                if s.get('conclusion') not in ('success', 'skipped', None) and s.get('name')
            ]
            out.append({
                'id': job.get('databaseId'),
                'name': job.get('name', ''),
                'conclusion': conclusion or '',
                'failed_steps': steps,
            })
    return out


def parse_failed_log(raw_text):
    """Parse `gh run view <id> --log-failed` output into {job_name: [clean_line, ...]}."""
    if not raw_text or not raw_text.strip():
        return {}
    stripped_whole = raw_text.strip()
    if stripped_whole.startswith('{') and stripped_whole.endswith('}'):
        try:
            parsed = json.loads(stripped_whole)
            if isinstance(parsed, dict) and set(parsed.keys()) <= {'jobs'}:
                return {}
        except ValueError:
            pass
    by_job = {}
    for raw in raw_text.splitlines():
        line = _ANSI_RE.sub('', raw).rstrip('\r')
        parts = line.split('\t', 2)
        if len(parts) == 3:
            job_name, _step_name, body = parts
        elif len(parts) == 2:
            job_name, body = parts
        else:
            job_name, body = '', line
        body = _ISO_TS_RE.sub('', body)
        by_job.setdefault(job_name.strip(), []).append(body)
    return by_job


def red_jobs(run_info):
    """The jobs that already failed in a run still going. A cancelled one says nothing: GitHub may have had no Mac."""
    if run_info['status'] == 'completed':
        return []
    return [job for job in failed_jobs_detail(run_info['databaseId']) if job['conclusion'] in ('failure', 'timed_out')]


def job_log(job):
    """The log of one finished job, also while its run goes on: `gh run view` refuses that."""
    raw = ''
    # Newer versions of gh print colour codes only when told to, older ones don't know the option.
    for option in (['--allow-escape-sequences'], []):
        try:
            raw = run('gh', 'api', f'repos/{REPO}/actions/jobs/{job["id"]}/logs', *option, again=(5, 15))
            break
        except SystemExit:  # GitHub's answer to a refused question is no log
            pass
    return [line for lines in parse_failed_log(raw).values() for line in lines]


def fetch_failed_logs(run_id, jobs=()):
    """The failed jobs' logs by job; `jobs` names those of a run still going."""
    if not jobs:
        return parse_failed_log(gh('run', 'view', str(run_id), '--log-failed', check=False))
    return {job['name']: job_log(job) for job in jobs}


def extract_log_diagnostics(lines, tail_fallback=8):
    """Extract high-signal failure diagnostics (or a clean log tail) from CI job log lines."""
    return log_digest.extract_ci_diagnostics(lines, tail_fallback=tail_fallback)


def format_failure_digest(failed_entries, max_lines=DIGEST_MAX_LINES):
    """Build a bounded (<= max_lines) diagnostic digest across failed CI runs and jobs."""
    if not failed_entries or max_lines <= 0:
        return []
    blocks = []
    for workflow, url, jobs_detail, logs_by_job in failed_entries:
        if jobs_detail:
            for job in jobs_detail:
                jname = job['name']
                job_lines = logs_by_job.get(jname) or (logs_by_job.get('') if len(jobs_detail) == 1 else None) or []
                extracted = extract_log_diagnostics(job_lines)
                if not extracted and job.get('failed_steps'):
                    extracted = [f'failed step: {step}' for step in job['failed_steps']]
                header = f'FAIL {workflow} / {jname} ({url}):' if jname else f'FAIL {workflow} ({url}):'
                blocks.append((f'{workflow}/{jname}' if jname else workflow, header, extracted))
        elif logs_by_job:
            for jname, job_lines in logs_by_job.items():
                extracted = extract_log_diagnostics(job_lines)
                header = f'FAIL {workflow} / {jname} ({url}):' if jname else f'FAIL {workflow} ({url}):'
                blocks.append((f'{workflow}/{jname}' if jname else workflow, header, extracted))
        else:
            blocks.append((workflow, f'FAIL {workflow} ({url}):', []))
    return log_digest.format_bounded_digest(
        blocks,
        max_lines=max_lines,
        min_per_block=1,
        overflow_suffix='; see run URL',
    )


# The checks that must actually run (or be taken over together by already-green).
# Conditional package, publishing and cache jobs are not tests of every branch.
CHECKS = {
    'host': ('test', 'lint', 'web-lint', 'linux'),
    'tools': ('checks', 'login (windows-2022)', 'login (windows-latest)', 'linux', 'decky'),
    'android': ('docs', 'desktop', 'desktop-lint', 'build', 'lint', 'native',
                *(f'unit-tests ({i}/4)' for i in range(1, 5))),
    'windows': ('Clippy and tests', 'Package and installer'),
    'webos': ('Package for LG TVs',),
    'www': ('Pages',),
    'mirror': ('mirror',),
    'macos-host': ('package',),
    'windows-arm64': ('Compile',),
    'ios': ('iOS device on xcode-27', 'iOS simulator on xcode-27', 'Apple TV'),
    'macos': ('Desktop on macos-26', 'Universal DMG on macos-26'),
}


def passed_jobs(run_id, attempt):
    """Recheck the attempt when fetching jobs. A newer attempt may already be running."""
    data = run_view(run_id, 'attempt,status,conclusion,jobs')
    if data.get('attempt') != attempt or data.get('status') != 'completed' or data.get('conclusion') != 'success':
        return {}
    return {j['name']: j for j in data.get('jobs', [])}


def missing_jobs(jobs, required):
    return [name for name in required if jobs.get(name, {}).get('conclusion') != 'success']


def reused_from(key, run_info, gate):
    """Verify the exact run named by .github/actions/already-green, not just another green run."""
    sha = run_info['headSha']
    prefix = f'https://github.com/{REPO}/actions/runs/'
    notice = re.search(re.escape(f'{sha} already passed in {prefix}') + r'(\d+)\b', '\n'.join(job_log(gate)))
    if not notice:
        return None
    run_id = int(notice[1])
    source = api(f'actions/runs/{run_id}') or {}
    if (run_id == run_info['databaseId'] or source.get('id') != run_id or source.get('head_sha') != sha
            or source.get('path') != f'.github/workflows/{WORKFLOWS[key]}'
            or (source.get('head_repository') or {}).get('full_name') != REPO
            or not source.get('run_attempt') or not source.get('head_branch')
            or source.get('event') not in ('push', 'workflow_dispatch')
            or source.get('status') != 'completed' or source.get('conclusion') != 'success'):
        return None
    jobs = passed_jobs(run_id, source['run_attempt'])
    if not missing_jobs(jobs, CHECKS[key]):
        return {'database_id': run_id, 'attempt': source['run_attempt'], 'branch': source['head_branch'],
                'sha': sha, 'url': f'{prefix}{run_id}'}


def check_jobs(key, branch, run_info, payload, allow_logs, *, resume=False):
    jobs = passed_jobs(payload['database_id'], payload['attempt'])
    missing = missing_jobs(jobs, CHECKS[key])
    gate = jobs.get('gate', {})
    # GitHub evaluates the gate before expanding a matrix. Only the source run must
    # have all the individual shards. Never assemble a pass across partial runs.
    if (allow_logs and run_info['event'] == 'push' and gate.get('databaseId') and gate.get('conclusion') == 'success'
            and any(j.get('conclusion') == 'skipped' for j in jobs.values())
            and all(n not in jobs or jobs[n].get('conclusion') == 'skipped' for n in CHECKS[key])):
        earlier = reused_from(key, run_info, {'id': gate['databaseId']})
        if earlier:
            payload['reused_from'] = earlier
            missing = []
    if key == 'host':
        # main must still build its own packages, even after taking over the tests.
        local = ('checks', 'windows', 'linux-package', 'installed') if branch == 'main' else ('checks',)
        missing.extend(missing_jobs(jobs, local))
    if resume and key == 'macos' and branch.startswith('wip/'):
        # A previous dispatch could have opted out of the Intel runner.
        missing.extend(missing_jobs(jobs, ('Desktop on macos-15-intel',)))
    if key == 'mirror' and not missing:
        # A green gate can skip both the app token and the push step immediately after it.
        steps = jobs['mirror'].get('steps', [])
        if not any('actions/create-github-app-token@' in app['name'] and app['conclusion'] == push['conclusion'] == 'success'
                   for app, push in zip(steps, steps[1:])):
            missing.append('mirror push')
    if missing:
        payload['missing_jobs'] = missing


def batch_readiness(required, missing, *, moved, dispatch, known_scope):
    """Only verified required checks decide readiness. Polling still follows all observed runs."""
    if moved:
        return 'stale'
    if any(r['failed_jobs'] or (r['status'] == 'completed' and r['result'] != 'success') for r in required):
        return 'failed'
    if any(r['status'] != 'completed' for r in required):
        return 'in_progress'
    if missing or any(r.get('missing_jobs') for r in required):
        return 'missing'
    if dispatch:
        return 'dispatch_only'
    if not known_scope:
        return 'unknown_scope'
    return 'ready' if required else 'not_applicable'


def _emit_json(payload):
    print(json.dumps(payload, indent=2))


def seconds(run_info):
    from datetime import datetime
    try:
        start = datetime.fromisoformat(run_info['createdAt'].replace('Z', '+00:00'))
        end = datetime.fromisoformat(run_info['updatedAt'].replace('Z', '+00:00'))
        return int((end - start).total_seconds())
    except (KeyError, ValueError):
        return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    parser.add_argument('branch', nargs='?', default=None,
                        help='branch on origin to inspect (defaults to the current git branch)')
    parser.add_argument('--dispatch', default='', help='start these workflows: ' + ','.join(DISPATCH) +
                        ' or all (' + ','.join(DISPATCH_ALL) + ')')
    parser.add_argument('--resume', action='store_true',
                        help='watch the whole batch without retries. With --dispatch on wip/**, require the named '
                             'workflows and start only those missing for this branch and commit')
    parser.add_argument('--expect-head', type=str.lower, metavar='SHA',
                        help='require this full commit SHA on the remote branch before watching or starting CI')
    parser.add_argument('--anyway', action='store_true', help='start the Macs without waiting for Linux to compile the commit')
    parser.add_argument('--timeout', type=float, default=5400, help='give up watching after this many seconds')
    parser.add_argument('--settle', type=float, default=SETTLE_SECONDS, help='how long to wait for expected runs to appear')
    parser.add_argument('--poll', type=float, default=30)
    parser.add_argument('--keep-going', action='store_true', help='wait for every run, also after a job failed')
    parser.add_argument('--no-wait', action='store_true', help='print a snapshot. Exit 0 can mean checks are still pending')
    output = parser.add_mutually_exclusive_group()
    output.add_argument('--events', action='store_true',
                        help='one pinned --resume observer, with JSON lines on change and a final verdict')
    output.add_argument('--json', action='store_true', dest='json_output',
                        help='include the batch verdict (ready, readiness) separately from polling status and exit_code')
    parser.add_argument('--digest-lines', type=int, default=DIGEST_MAX_LINES,
                        help=f'maximum lines in failure digest (default {DIGEST_MAX_LINES}, 0 disables log fetch)')
    args = parser.parse_args(argv)
    if args.expect_head is not None and not re.fullmatch('[a-f0-9]{40}', args.expect_head):
        parser.error('--expect-head requires a full 40-character commit SHA')
    if args.events and not (args.resume and args.expect_head):
        parser.error('--events requires --resume and --expect-head SHA')
    if args.digest_lines < 0:
        parser.error('--digest-lines must be nonnegative')
    raw_branch = args.branch if args.branch is not None else current_branch()
    branch = raw_branch.removeprefix('refs/heads/').removeprefix('origin/')
    if branch == 'main' and args.dispatch:
        parser.error('main has its own CI; --dispatch is only for wip/** branches')
    if args.resume and args.dispatch and not branch.startswith('wip/'):
        parser.error('--resume --dispatch is only for wip/** branches')
    wanted = [w for w in (DISPATCH_ALL if args.dispatch == 'all' else args.dispatch.split(',')) if w]
    unknown = [w for w in wanted if w not in DISPATCH]
    if unknown:
        parser.error(f'unknown workflow {unknown[0]}; choose from {", ".join(DISPATCH)} or all')
    with ExitStack() as locks:
        if not args.events:
            return watch(branch, args, wanted, locks)
        import dev_watch
        owner = dev_watch.slot('ci', (REPO, branch, args.expect_head))
        if not owner.try_take(f'ci {args.expect_head}'):
            dev_watch.emit('busy', {}, output=True, action='CI already watched on this machine.', code=2)
            return 2
        locks.callback(owner.release)
        try:
            return watch(branch, args, wanted, locks)
        except (OSError, ValueError, SystemExit) as exc:
            dev_watch.emit('unavailable', {}, output=True, action=str(exc)[:320], code=2)
            return 2


def watch(branch, args, wanted, locks):
    as_json = args.json_output or args.events

    def emit_verdict(payload):
        if args.events:
            print(json.dumps(dict(event='finished', **payload)), flush=True)
        else:
            _emit_json(payload)
    dispatch_only = bool(wanted) and not args.resume
    dispatches = {WORKFLOW_NAMES[k] for k in wanted} if args.resume else set()
    deadline = time.monotonic() + args.timeout if args.resume else None

    def say(*a, **k):
        if not as_json:
            print(*a, **k)

    required_names = dispatches | {name for k, name in WORKFLOW_NAMES.items() if k not in OPTIONAL}

    def stop_dispatching(runs, key):
        names = required_names | MAC_WORKFLOWS if key in SCARCE else required_names
        return not args.keep_going and any(
            (r['status'] == 'completed' and r['conclusion'] != 'success') or red_jobs(r)
            for name, r in latest_runs(runs).items() if name in names)

    def cannot_start(reason, message, code):
        if as_json:
            emit_verdict({
                'branch': branch, 'sha': sha, 'status': reason, 'exit_code': code,
                'ready': False, 'readiness': reason, 'optional': {},
                'error': message, 'expected': [], 'missing': [], 'runs': [], 'failure_digest': [],
            })
        else:
            print(message)
        return code

    sha = remote_head(branch)
    if not sha:
        return cannot_start('no_branch', f'origin has no branch {branch}; push it first (this tool pushes nothing).', 2)
    if args.expect_head and args.expect_head != sha:
        return cannot_start('stale', f'Expected {args.expect_head} on {branch}, found {sha}.', 2)
    say(f'{branch} at {sha[:9]} on origin')
    before = set()
    files = None
    optional = set()
    if wanted:
        existing = runs_for(branch, sha, dispatches)
        before = {r['databaseId'] for r in existing}
        attached = {r['workflowName'] for r in existing} & dispatches
        for key in sorted(dict.fromkeys(wanted), key=lambda k: k in SCARCE):
            name = WORKFLOW_NAMES[key]
            if name in attached:
                say(f'watching existing {name} run')
                continue
            if args.resume:
                if stop_dispatching(existing, key):
                    break
                # Another local watcher may be waiting for Linux, or its dispatch may
                # not yet be visible on GitHub. Follow its run instead of racing it.
                candidate = hashlib.sha256(f'{branch}\n{sha}'.encode()).hexdigest()
                slot = build_lock.HandleSlot(build_lock.lock_directory() / 'ci' / f'{candidate}-{key}.lock')
                if not slot.try_take(f'{branch} {sha[:9]} {key}'):
                    say(f'another watcher is starting {name}')
                    continue
                locks.callback(slot.release)
                # The last watcher may have exited after sending the request but
                # before GitHub listed the run. A marker never proves a pass.
                pending = slot.path.with_suffix('.pending')
                if pending.exists() and time.time() - pending.stat().st_mtime < SETTLE_SECONDS:
                    say(f'waiting for the recent {name} dispatch')
                    continue
            gated = key in SCARCE and not args.anyway
            if gated:
                earlier = before if dispatch_only and COMPILES[0] in wanted else ()
                refused = wait_until_compiled(branch, sha, args, earlier, deadline, dispatches)
                if refused:
                    return cannot_start('not_compiled', *refused)
            if args.resume:
                # Linux may have taken minutes. Check both the runs and the ref again.
                existing = runs_for(branch, sha, dispatches)
                if stop_dispatching(existing, key):
                    break
                if any(r['workflowName'] == name for r in existing):
                    say(f'watching existing {name} run')
                    continue
            # GitHub dispatches on the branch, not on a commit.
            if gated or args.resume or args.expect_head:
                head = remote_head(branch)
                if head != sha:
                    why = 'stale' if args.resume or args.expect_head else 'not_compiled'
                    return cannot_start(why, f'{branch} moved from {sha[:9]} to {(head or "nothing")[:9]}. Run this again.', 2)
            if args.resume:
                pending.touch()
            gh('workflow', 'run', WORKFLOWS[key], '--ref', branch)
            say(f'started {WORKFLOWS[key]} on {branch}')
    if dispatch_only:
        hint = wanted
    else:
        files = main_files(sha) if branch == 'main' else branch_files(sha)
        matches = expected(branch, files) if files is not None else []
        hint = [k for k in matches if k not in OPTIONAL]
        optional = {WORKFLOW_NAMES[k] for k in matches if k in OPTIONAL} - dispatches
        if not branch_matches(path_filter(WORKFLOWS['host'])[0], branch):
            say(f'{branch} is not a wip/** branch: pushes to it start no CI here; use --dispatch.')
        say('required by the path filters: ' + (', '.join(WORKFLOWS[k] for k in hint)
                                               or ('unknown' if files is None else 'none')))
    want_names = {WORKFLOW_NAMES[k] for k in hint} | dispatches
    started = time.monotonic()
    if deadline is None:
        deadline = started + args.timeout
    last = set()
    restarted = {}
    red = {}  # workflow name: jobs that failed while their run goes on
    timed_out = False
    head = sha
    while True:
        found = runs_for(branch, sha, dispatches)
        if dispatch_only:
            found = [r for r in found if r['event'] == 'workflow_dispatch' and r['databaseId'] not in before
                     and r['workflowName'] in want_names]
        # The newest run per workflow (a re-run or a later dispatch replaces it).
        latest = latest_runs(found)
        state = {(n, r['status'], r['conclusion'], r['databaseId'], r.get('attempt', 1)) for n, r in latest.items()}
        if branch == 'main' and not last and any(r['status'] != 'completed' and r['event'] == 'push'
                                                 for r in latest.values()):
            print('Main checks are running. Batch follow-up changes to avoid cancelling them.', file=sys.stderr)
        if state != last:
            for n, status, conclusion, run_id, attempt in sorted(state - last if args.resume else state):
                if args.events:
                    print(json.dumps(dict(event='changed', sha=sha, workflow=n, run_id=run_id,
                                          attempt=attempt, status=conclusion or status)), flush=True)
                else:
                    say(f'  {n}: {conclusion or status}', flush=True)
            last = state
        missing = want_names - latest.keys()
        settled = time.monotonic() - started >= args.settle
        done = all(r['status'] == 'completed' for r in latest.values())
        # main restarts such jobs by itself (retry-apple-runner.yml), a working branch does not.
        if latest and done and not (args.no_wait or args.resume) and branch != 'main':
            lacking = [r for r in latest.values() if restarted.get(r['databaseId'], 0) < 3 and only_lacked_a_machine(r)]
            # A branch has one Mac run at a time: an old commit's jobs would stop those of a newer one.
            if lacking:
                head = remote_head(branch)
            if head != sha:
                lacking = []
            for r in lacking:
                # Refused, or already waiting because somebody else asked: the next look tells.
                gh('run', 'rerun', str(r['databaseId']), '--failed', check=False)
                restarted[r['databaseId']] = restarted.get(r['databaseId'], 0) + 1
                say(f'  {r["workflowName"]}: GitHub had no Mac for it; its jobs wait again', flush=True)
            if lacking and time.monotonic() - started < args.timeout:
                time.sleep(args.poll)
                continue
        if args.no_wait or (latest and done and (not missing or settled)) or (not latest and settled):
            break
        if not args.keep_going:
            red = {n: jobs for n, r in latest.items() if (jobs := red_jobs(r))}
            if red or any(r['status'] == 'completed' and r['conclusion'] in ('failure', 'timed_out')
                          and (args.resume or not only_lacked_a_machine(r)) for r in latest.values()):
                break
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            timed_out = True
            break
        time.sleep(min(args.poll, remaining))
    error = None
    if timed_out:
        error = f'timed out after {args.timeout:g} s'
    elif not latest:
        error = f'No workflow ran for {sha[:9]}.'
        start = [k for k in hint if k in DISPATCH]
        if start and branch != 'main':
            error += f' GitHub filters each push by what that push changed. Use --dispatch {",".join(start)}.'
    if error:
        say(error)
    going = [] if args.no_wait else sorted(n for n, r in latest.items() if r['status'] != 'completed')
    if going and not timed_out:
        say('Stopped at the first red job. Still running: ' + ', '.join(going) + ' (--keep-going waits for them).')
    if missing:
        say('Not started: ' + ', '.join(sorted(missing)))
    if latest:
        say()
        say(f'{"workflow":<28} {"result":<10} {"time":>6}  url')
    run_payloads = []
    failed_entries = []
    keys = {v: k for k, v in WORKFLOW_NAMES.items()}
    if not dispatch_only:
        optional.update(n for n in latest if keys.get(n) in OPTIONAL and n not in dispatches)
        # A later push may revert a file and still trigger its tests. The
        # merge-base diff alone would omit these observed runs.
        want_names.update(n for n in latest if n in keys and n not in optional)
    optional_results = {name: 'missing' for name in sorted(optional)}

    def inspect_run(name):
        r = latest[name]
        complete = r['status'] == 'completed'
        failed = name in red or (complete and r['conclusion'] not in ('success', 'skipped', 'neutral'))
        payload = dict(workflow=name, database_id=r['databaseId'], attempt=r.get('attempt', 1),
                       status=r['status'], conclusion=r['conclusion'] or '', result=r['conclusion'] or r['status'],
                       event=r.get('event') or '', seconds=seconds(r), url=r['url'], failed_jobs=[])
        logs = {}
        if failed and not timed_out:
            payload['failed_jobs'] = red.get(name) or failed_jobs_detail(r['databaseId'])
            if args.digest_lines > 0:
                logs = fetch_failed_logs(r['databaseId'], red.get(name, ()))
        if not dispatch_only and name in keys and complete and r['conclusion'] == 'success':
            check_jobs(keys[name], branch, r, payload, args.digest_lines > 0, resume=args.resume)
        return payload, failed, logs

    # Gate logs and the original jobs of each reused run are independent reads.
    # Keep the output deterministic even when those reads finish out of order.
    with ThreadPoolExecutor(max_workers=4) as pool:
        for payload, failed, logs in pool.map(inspect_run, sorted(latest)):
            name, url = payload['workflow'], payload['url']
            if name in optional:
                optional_results[name] = 'missing' if payload.get('missing_jobs') else payload['result']
            say(f'{name:<28} {payload["result"]:<10} {payload["seconds"]:>5}s  {url}')
            if failed and not timed_out:
                for job in payload['failed_jobs']:
                    say(f'    failed job: {job["name"]}')
                failed_entries.append((name, url, payload['failed_jobs'], logs))
            if 'reused_from' in payload:
                say(f'    passed in {payload["reused_from"]["url"]}')
            if 'missing_jobs' in payload:
                say('    missing evidence: ' + ', '.join(payload['missing_jobs']))
            run_payloads.append(payload)
    digest = format_failure_digest(failed_entries, max_lines=args.digest_lines)
    if digest and not as_json:
        print('', *digest, sep='\n')
    if head == sha:
        head = remote_head(branch)
    if head != sha:
        say(f'{branch} moved from {sha[:9]} to {(head or "nothing")[:9]}. Run this again.')
    required = [r for r in run_payloads if r['workflow'] in want_names]
    readiness = batch_readiness(required, missing, moved=head != sha, dispatch=dispatch_only, known_scope=files is not None)
    if optional:
        say('Optional: ' + ', '.join(f'{n} ({result})' for n, result in optional_results.items()))
    say('Readiness: ' + readiness)
    if timed_out:
        exit_code, overall = 3, 'timeout'
    elif not latest:
        exit_code, overall = 2, 'no_runs'
    elif args.no_wait and not done:
        exit_code, overall = 0, 'in_progress'
    elif failed_entries:
        exit_code, overall = 1, 'failed'
    elif readiness in ('missing', 'stale', 'failed', 'unknown_scope'):
        exit_code, overall = (0 if args.no_wait else 2), readiness
    else:
        exit_code, overall = 0, 'passed'
    if as_json:
        emit_verdict({
            'branch': branch,
            'sha': sha,
            'head_sha': head,
            'status': overall,
            'exit_code': exit_code,
            'readiness': readiness,
            'ready': readiness == 'ready',
            'expected': sorted(want_names),
            'optional': optional_results,
            'missing': sorted(missing),
            'runs': run_payloads,
            'failure_digest': digest,
            **({'error': error} if error else {}),
        })
    return exit_code


if __name__ == '__main__':
    sys.exit(main())
