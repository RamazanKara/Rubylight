#!/usr/bin/env python3
"""Conflict-free Git merge driver for append/prepend lists and Markdown tables.

Supports:
  - Markdown tables (`docs/code-map.md`, `client/docs/code-map.md`, `docs/configuration.md`):
    merges additions to the same table cleanly by row key (first column), only conflicting
    when both branches modify the exact same row differently.
  - Dated prepend logs (`NOTICE`, `rust/THIRD_PARTY.md`):
    merges top-prepended paragraphs (credits added above the shared base top) cleanly in
    deterministic order with zero conflicts.

Falls back to `git merge-file` whenever changes overlap outside these structured rules.

Usage:
    python3 tools/list_merge.py %O %A %B %P
"""
import pathlib
import re
import subprocess
import sys


def _fallback(base_p, ours_p, theirs_p):
    res = subprocess.run(
        ['git', 'merge-file', '-L', 'ours', '-L', 'base', '-L', 'theirs', ours_p, base_p, theirs_p],
        stdin=subprocess.DEVNULL,
    )
    return 0 if res.returncode == 0 else 1


def _try_prepend_merge(base_t, ours_t, theirs_t):
    """Merge two files that each prepended new top blocks before a common base body.

    Matches `NOTICE` (dated entries prepended at line 1) and `rust/THIRD_PARTY.md`
    (dated entries prepended right below `# Third-party code\n\n`).
    """
    if not base_t or '\r' in base_t or '\r' in ours_t or '\r' in theirs_t:
        return None

    # Optional fixed title prefix (e.g. `# Third-party code\n\n`).
    header = ''
    if base_t.startswith('# '):
        nl = base_t.find('\n\n')
        if nl != -1:
            cand = base_t[:nl + 2]
            if ours_t.startswith(cand) and theirs_t.startswith(cand):
                header = cand
                base_t = base_t[len(cand):]
                ours_t = ours_t[len(cand):]
                theirs_t = theirs_t[len(cand):]

    if not ours_t.endswith(base_t) or not theirs_t.endswith(base_t):
        return None

    ours_pre = ours_t[:-len(base_t)] if base_t else ours_t
    theirs_pre = theirs_t[:-len(base_t)] if base_t else theirs_t
    if ours_pre == theirs_pre:
        return header + ours_pre + base_t
    if not ours_pre:
        return header + theirs_pre + base_t
    if not theirs_pre:
        return header + ours_pre + base_t
    # Both sides prepended distinct blocks before the unchanged base: keep both cleanly.
    if not ours_pre.endswith('\n\n'):
        ours_pre = ours_pre.rstrip('\n') + '\n\n'
    if not theirs_pre.endswith('\n\n'):
        theirs_pre = theirs_pre.rstrip('\n') + '\n\n'
    return header + ours_pre + theirs_pre + base_t


_TABLE_ROW_RE = re.compile(r'^\s*\|.*\|\s*$')
_TABLE_SEP_RE = re.compile(r'^\s*\|[\s|:-]+\|\s*$')


def _row_key(line):
    cells = [c.strip() for c in line.strip().strip('|').split('|')]
    return cells[0] if cells else line.strip()


def _merge_table_conflict(ours_lines, base_lines, theirs_lines):
    """Merge a conflicted hunk when all non-empty lines in ours/base/theirs are Markdown table rows."""
    all_lines = [l for l in (*ours_lines, *base_lines, *theirs_lines) if l.strip()]
    if not all_lines or not all(_TABLE_ROW_RE.match(l) and not _TABLE_SEP_RE.match(l) for l in all_lines):
        return None

    def to_map(lines):
        m = {}
        for l in lines:
            if not l.strip():
                continue
            k = _row_key(l)
            if k in m:
                return None  # duplicate row key in one side -> fall back
            m[k] = l
        return m

    bm, om, tm = to_map(base_lines), to_map(ours_lines), to_map(theirs_lines)
    if bm is None or om is None or tm is None:
        return None

    chosen = {}
    for k in [*om, *(k for k in tm if k not in om)]:
        o, t, b = om.get(k), tm.get(k), bm.get(k)
        if o == t or t == b:
            pick = o
        elif o == b:
            pick = t
        else:
            return None  # both sides changed the same row differently -> real conflict
        if pick is not None:
            chosen[k] = pick

    order = [k for k in om if k in chosen]
    placed = set(order)
    before = None
    after = {}
    for k in tm:
        if k in placed:
            before = k
        elif k in chosen:
            after.setdefault(before, []).append(k)
    final = list(after.get(None, []))
    for k in order:
        final.append(k)
        final.extend(after.get(k, []))
    return [chosen[k] for k in final]


def _try_table_hunk_merge(base_p, ours_p, theirs_p, allow_insert_join=False):
    """Run git merge-file --diff3 and resolve any conflict whose sides are pure Markdown table rows
    (or, for append/prepend notice logs, two independent insertions where base is empty)."""
    res = subprocess.run(
        ['git', 'merge-file', '-p', '--diff3', '-L', 'ours', '-L', 'base', '-L', 'theirs',
         ours_p, base_p, theirs_p],
        stdin=subprocess.DEVNULL,
        capture_output=True,
    )
    if res.returncode == 0:
        return res.stdout.decode('utf-8'), 0
    if res.returncode < 0 or res.returncode > 127:
        return None, 1
    text = res.stdout.decode('utf-8', errors='replace')
    lines = text.splitlines(keepends=True)
    out = []
    unresolved = 0
    i = 0
    while i < len(lines):
        if not lines[i].startswith('<<<<<<< '):
            out.append(lines[i])
            i += 1
            continue
        start = i
        i += 1
        ours_h, base_h, theirs_h = [], [], []
        section = 'ours'
        while i < len(lines):
            ln = lines[i]
            if ln.startswith('||||||| '):
                section = 'base'
            elif ln.startswith('======='):
                section = 'theirs'
            elif ln.startswith('>>>>>>> '):
                i += 1
                break
            else:
                if section == 'ours':
                    ours_h.append(ln.rstrip('\n'))
                elif section == 'base':
                    base_h.append(ln.rstrip('\n'))
                else:
                    theirs_h.append(ln.rstrip('\n'))
            i += 1
        merged_rows = _merge_table_conflict(ours_h, base_h, theirs_h)
        if merged_rows is not None:
            out.extend(r + '\n' for r in merged_rows)
        elif allow_insert_join and not any(l.strip() for l in base_h) and ours_h and theirs_h:
            # Both branches independently inserted new entries at the same anchor (e.g. top of THIRD_PARTY.md).
            joined = list(ours_h)
            if joined and joined[-1].strip() and theirs_h[0].strip():
                joined.append('')
            joined.extend(theirs_h)
            out.extend(r + '\n' for r in joined)
        else:
            unresolved += 1
            out.extend(lines[start:i])
    return ''.join(out), (1 if unresolved else 0)


def merge_files(base_p, ours_p, theirs_p, name=''):
    base_t = pathlib.Path(base_p).read_text(encoding='utf-8')
    ours_t = pathlib.Path(ours_p).read_text(encoding='utf-8')
    theirs_t = pathlib.Path(theirs_p).read_text(encoding='utf-8')

    # 1. Try top-prepend merge first (NOTICE / rust/THIRD_PARTY.md).
    prepended = _try_prepend_merge(base_t, ours_t, theirs_t)
    if prepended is not None:
        pathlib.Path(ours_p).write_text(prepended, encoding='utf-8', newline='\n')
        return 0

    # 2. Try standard 3-way merge with automatic Markdown-table row resolution
    #    (and independent-insertion joining for NOTICE / THIRD_PARTY.md).
    lower = name.replace('\\', '/').lower()
    is_notice = lower.endswith(('notice', 'third_party.md'))
    merged, rc = _try_table_hunk_merge(base_p, ours_p, theirs_p, allow_insert_join=is_notice)
    if merged is None:
        return _fallback(base_p, ours_p, theirs_p)
    pathlib.Path(ours_p).write_text(merged, encoding='utf-8', newline='\n')
    if rc:
        print(f'list_merge: {name or ours_p}: unresolved conflict outside table/prepend rules', file=sys.stderr)
    return rc


def main(argv=None):
    args = list(sys.argv[1:] if argv is None else argv)
    if len(args) < 3:
        print('Usage: list_merge.py %O %A %B [%P]', file=sys.stderr)
        return 2
    name = args[3] if len(args) > 3 else args[1]
    return merge_files(args[0], args[1], args[2], name=name)


if __name__ == '__main__':
    sys.exit(main())
