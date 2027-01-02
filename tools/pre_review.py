"""Fast pre-review gate: catches certain repo faults and prints non-blocking hints.

usage: python3 tools/pre_review.py [--base REF] [--root DIR]

Runs in under 30 seconds and prints at most 10 lines. Only certain faults
(broken code maps, stale arch baselines, i18n/text mismatches, stale generated
docs, CRLF in LF-only files, or user-facing "experimental" wording) exit 1.
Hints (hot-path calls, iOS twin checks, Windows host tests, merge conflicts,
or large diffs) are listed for awareness and never fail the run.
"""
import argparse, concurrent.futures, pathlib, re, shutil, subprocess, sys, time

ROOT = pathlib.Path(__file__).resolve().parents[1]
MAX_LINES = 10
SUBPROCESS_TIMEOUT = 25

LF_EXTENSIONS = frozenset({
    '.rs', '.py', '.java', '.kt', '.svelte', '.ts', '.js', '.mjs', '.cjs',
    '.md', '.toml', '.yml', '.yaml', '.sh',
})
ARCH_EXTENSIONS = frozenset({'.rs', '.java', '.kt'})
I18N_PREFIXES = (
    'rust/assets/locale/',
    'client/protocol/desktop-config/src/strings/',
    'client/app/src/main/res/values',
    'tools/i18n',
)
HOST_TEXTS_PREFIXES = (
    'rust/web/',
    'rust/host/',
    'rust/core/',
    'rust/windows/',
    'rust/linux/',
)
GENERATED_DOC_MARKERS = (
    'settings.toml',
    'settings.d/',
    'tokens.json',
    'nightjar.svg',
    'gen_design_tokens.py',
    'generate-settings.py',
    'tools/generated_docs.py',
    'docs/settings.md',
    'docs/supported-devices.md',
)
USER_FACING_PREFIXES = (
    'rust/assets/locale/',
    'client/protocol/desktop-config/src/strings/',
    'client/app/src/main/res/values',
    'rust/web/src/',
    'rust/release/notes.d/',
    'client/notes.d/',
)
RELEASE_NOTES_FRAGMENTS = {
    'rust/RELEASE_NOTES.md': 'rust/release/notes.d/<topic>.md',
    'client/RELEASE_NOTES.md': 'client/notes.d/<topic>.md',
}
RELEASE_CUT_SUBJECT_RE = re.compile(r'^(?:release|beta)\(|fold.*release notes', re.IGNORECASE)
TEST_PATH_RE = re.compile(r'(^|/)tests?(/|\.)|_tests?\.|\.(?:test|spec)\.|Test\.(java|kt)$|(^|/)test_\w+\.py$')
EXPERIMENTAL_RE = re.compile(r'\bexperimental\b', re.IGNORECASE)
COMMENT_LINE_RE = re.compile(r'^\s*(?://|#|/\*|\*|<!--)')
HOT_PATH_RE = re.compile(r'(^|/)(?:stream|encoder|render)/.*\.rs$')
HOT_CALL_RE = re.compile(r'\b(?:std::fs::|Command::new|LoadLibrary[AW]?)\b')
IOS_SHARED_PREFIXES = ('client/protocol/desktop', 'client/protocol/client/')
WIN_HOST_PREFIXES = ('rust/host/', 'rust/core/', 'rust/windows/')


def _git(root, *args, timeout=10):
    try:
        return subprocess.run(
            ['git', '-C', str(root), *args],
            capture_output=True, text=True, encoding='utf-8', errors='replace', timeout=timeout,
        )
    except (OSError, subprocess.SubprocessError):
        return subprocess.CompletedProcess(['git', *args], 1, '', '')


def resolve_base(root=ROOT, explicit=None):
    """Pick the comparison base ref (explicit, origin/main, main, or HEAD~1)."""
    if explicit:
        return explicit
    for ref in ('origin/main', 'main', 'HEAD~1'):
        if _git(root, 'rev-parse', '--verify', '--quiet', ref).returncode == 0:
            return ref
    return 'HEAD'


def changed_files(root, base):
    """Return sorted repo-relative paths modified since base (committed + working tree)."""
    found = set()
    for args in (
        ('diff', '--name-only', f'{base}...HEAD'),
        ('diff', '--name-only', '--cached'),
        ('diff', '--name-only'),
        ('ls-files', '--others', '--exclude-standard'),
    ):
        res = _git(root, *args)
        if res.returncode == 0:
            for line in res.stdout.splitlines():
                line = line.strip()
                if line:
                    found.add(line)
    return sorted(found)


def _parse_added_diff(diff_text):
    """Parse unified=0 diff output into (path, line_no, text) tuples for added lines."""
    out = []
    cur_path = None
    cur_line = 0
    for raw in diff_text.splitlines():
        if raw.startswith('+++ b/'):
            cur_path = raw[6:].strip()
        elif raw.startswith('@@ '):
            m = re.search(r'\+(\d+)', raw)
            cur_line = int(m.group(1)) if m else 0
        elif raw.startswith('+') and not raw.startswith('+++'):
            if cur_path is not None:
                out.append((cur_path, cur_line, raw[1:]))
            cur_line += 1
    return out


def added_lines(root, base):
    """Return added (path, line_no, text) lines across committed and working-tree diffs."""
    additions = []
    seen = set()
    for args in (
        ('diff', '--unified=0', '--no-color', f'{base}...HEAD'),
        ('diff', '--unified=0', '--no-color', '--cached'),
        ('diff', '--unified=0', '--no-color'),
    ):
        res = _git(root, *args)
        if res.returncode == 0 and res.stdout:
            for item in _parse_added_diff(res.stdout):
                if item not in seen:
                    seen.add(item)
                    additions.append(item)
    return additions


def select_commands(changed, root=ROOT, py=sys.executable):
    """Select fast, deterministic subprocess checks that cover the touched paths."""
    cmds = [('code-map', [py, str(root / 'tools/code_map.py'), 'check'], root)]

    needs_arch = any(
        pathlib.Path(p).suffix in ARCH_EXTENSIONS
        or p.endswith('Cargo.toml')
        or p.startswith('tools/arch_')
        for p in changed
    )
    if needs_arch and (root / 'tools/arch_check.py').is_file():
        cmds.append(('arch-check', [py, str(root / 'tools/arch_check.py'), '--check-stale'], root))

    if any(p.startswith(I18N_PREFIXES) for p in changed) and (root / 'tools/i18n.py').is_file():
        cmds.append(('i18n', [py, str(root / 'tools/i18n.py'), 'check'], root))

    if (
        any(p.startswith(HOST_TEXTS_PREFIXES) for p in changed)
        and (root / 'rust/web/i18n/texts.mjs').is_file()
        and shutil.which('node')
    ):
        cmds.append(('host-texts', ['node', 'i18n/texts.mjs', 'check'], root / 'rust/web'))

    if (
        any(any(m in p for m in GENERATED_DOC_MARKERS) for p in changed)
        and (root / 'tools/generated_docs.py').is_file()
    ):
        cmds.append(('generated-docs', [py, str(root / 'tools/generated_docs.py'), '--check'], root))

    return cmds


def _first_detail(stdout, stderr, fallback):
    for text in (stderr, stdout):
        for line in (text or '').splitlines():
            line = line.strip()
            if line:
                return line[:120]
    return fallback


def run_commands(cmds, timeout=SUBPROCESS_TIMEOUT):
    """Run selected subprocess checks in parallel and return a list of (tag, detail) faults."""
    if not cmds:
        return []

    def invoke(item):
        name, cmd, cwd = item
        try:
            res = subprocess.run(
                cmd, cwd=str(cwd), capture_output=True, text=True,
                encoding='utf-8', errors='replace', timeout=timeout,
            )
            if res.returncode != 0:
                return name, _first_detail(res.stdout, res.stderr, f'exited {res.returncode}')
            return None
        except subprocess.TimeoutExpired:
            return name, f'timed out after {timeout}s'
        except OSError as exc:
            return name, str(exc)[:120]

    faults = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=min(len(cmds), 4)) as pool:
        for result in pool.map(invoke, cmds):
            if result is not None:
                faults.append(result)
    return faults


def scan_diff_faults(root, changed, additions):
    """Check certain, unambiguous file/diff faults (CRLF in LF-only files, forbidden UI wording)."""
    faults = []
    crlf_files = []
    for rel in changed:
        if pathlib.Path(rel).suffix not in LF_EXTENSIONS:
            continue
        full = root / rel
        if not full.is_file():
            continue
        try:
            if b'\r\n' in full.read_bytes():
                crlf_files.append(rel)
        except OSError:
            continue
    if crlf_files:
        shown = ', '.join(crlf_files[:3])
        extra = f' (+{len(crlf_files) - 3})' if len(crlf_files) > 3 else ''
        faults.append(('crlf', f'CRLF line endings in {shown}{extra}'))

    for rel, line_no, text in additions:
        if not rel.startswith(USER_FACING_PREFIXES) or TEST_PATH_RE.search(rel):
            continue
        if COMMENT_LINE_RE.match(text):
            continue
        if EXPERIMENTAL_RE.search(text):
            faults.append(('no-experimental', f'{rel}:{line_no}: forbidden "experimental" wording'))
            break

    head_subject = _git(root, 'log', '-1', '--format=%s')
    is_release_cut = head_subject.returncode == 0 and bool(
        RELEASE_CUT_SUBJECT_RE.search(head_subject.stdout.strip())
    )
    if not is_release_cut:
        for rel in changed:
            if rel in RELEASE_NOTES_FRAGMENTS:
                faults.append((
                    'release-notes',
                    f'{rel}: add a fragment in {RELEASE_NOTES_FRAGMENTS[rel]} instead of editing {rel} on a branch',
                ))

    return faults


def _merge_conflict_count(root, base):
    """Return number of conflicting files against base using git merge-tree, or 0 if clean/unavailable."""
    res = _git(root, 'merge-tree', '--write-tree', '--name-only', base, 'HEAD', timeout=10)
    if res.returncode == 0:
        return 0
    lines = [l.strip() for l in res.stdout.splitlines() if l.strip()]
    # Output starts with tree OID, then conflicting paths, then blank line / messages.
    if len(lines) <= 1:
        return 0
    conflicts = [l for l in lines[1:] if not l.startswith('CONFLICT') and ' ' not in l]
    return len(conflicts) or 1


def collect_hints(root, base, changed, additions, *, check_merge=True):
    """Collect non-blocking review hints. Hints never cause a non-zero exit code."""
    hints = []

    hot_hits = [
        f'{rel}:{line_no}'
        for rel, line_no, text in additions
        if HOT_PATH_RE.search(rel) and not TEST_PATH_RE.search(rel)
        and not COMMENT_LINE_RE.match(text) and HOT_CALL_RE.search(text)
    ]
    if hot_hits:
        hints.append(('hot-path', f'check blocking/DLL call on hot path ({", ".join(hot_hits[:2])})'))

    if any(p.startswith(IOS_SHARED_PREFIXES) for p in changed):
        hints.append(('ios-twins', 'shared client Rust changed; run python3 tools/dev.py maccheck --ios'))

    if any(p.startswith(WIN_HOST_PREFIXES) for p in changed):
        hints.append(('win-host-tests', 'host Rust changed; run butterpollo-host-tests on Windows'))

    if check_merge and base and base != 'HEAD':
        conflicts = _merge_conflict_count(root, base)
        if conflicts:
            hints.append(('merge-conflict', f'conflicts with {base} ({conflicts} file(s)); rebase before merge'))

    if len(changed) > 20 or len(additions) > 800:
        hints.append(('scope', f'large diff ({len(changed)} files, +{len(additions)} lines); check for bloat'))

    return hints


def format_report(faults, hints, check_count, elapsed, max_lines=MAX_LINES):
    """Format at most max_lines concise summary lines, prioritizing faults before hints."""
    status = 'FAIL' if faults else 'PASS'
    header = (
        f'PRE-REVIEW {status} ({len(faults)} fault(s), {len(hints)} hint(s), '
        f'{check_count} check(s), {elapsed:.1f}s)'
    )
    items = [f'FAULT {tag}: {detail}' for tag, detail in faults]
    items.extend(f'HINT {tag}: {detail}' for tag, detail in hints)
    lines = [header]
    room = max(0, max_lines - 1)
    if len(items) <= room:
        lines.extend(items)
    elif room > 0:
        lines.extend(items[:room - 1])
        lines.append(f'... +{len(items) - (room - 1)} more')
    return lines[:max_lines]


def run_pre_review(root=ROOT, base=None):
    """Run all pre-review checks and return (exit_code, output_lines)."""
    started = time.monotonic()
    resolved = resolve_base(root, base)
    changed = changed_files(root, resolved)
    additions = added_lines(root, resolved)
    cmds = select_commands(changed, root)
    faults = run_commands(cmds)
    faults.extend(scan_diff_faults(root, changed, additions))
    hints = collect_hints(root, resolved, changed, additions)
    elapsed = time.monotonic() - started
    lines = format_report(faults, hints, len(cmds), elapsed)
    return (1 if faults else 0), lines


def main(argv=None):
    parser = argparse.ArgumentParser(description='Fast pre-review check (<=30s, <=10 lines).')
    parser.add_argument('--base', help='Base git ref to compare against (default: origin/main or main)')
    parser.add_argument('--root', type=pathlib.Path, default=ROOT, help='Repository root')
    args = parser.parse_args(argv)
    code, lines = run_pre_review(root=args.root.resolve(), base=args.base)
    for line in lines:
        print(line)
    return code


if __name__ == '__main__':
    raise SystemExit(main())
