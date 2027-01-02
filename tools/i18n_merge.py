#!/usr/bin/env python3
"""Key-level 3-way Git merge driver for Rubylight/Nightjar translation files.

Supports:
  - Console JSON maps (rust/web/i18n/locale/*.json): one `"key": value` entry per line
  - Desktop JSONL tables (client/protocol/desktop-config/src/strings/*.jsonl): `["en", "tr"]` per line
  - Android XML resources (client/app/src/main/res/values-*/*.xml): <string|plurals|string-array name="...">

Merges entries by key instead of neighbouring lines so two branches adding different keys
merge with zero conflicts. Only emits standard conflict markers (exit 1) when both sides
modify the exact same key to different values. Falls back to `git merge-file` for any
unexpected format.

Usage:
    python3 tools/i18n_merge.py %O %A %B %P
"""
import json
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


def _read_line_table(text):
    if '\r' in text:
        raise ValueError('CR line endings')
    if not text.strip():
        return '', {}
    lines = text.split('\n')
    if lines[-1] != '':
        raise ValueError('missing trailing newline')
    lines.pop()
    entries = {}
    if lines[0] == '{' and lines[-1] == '}':
        for line in lines[1:-1]:
            body = line[:-1] if line.endswith(',') else line
            one = json.loads('{' + body + '}')
            if len(one) != 1:
                raise ValueError('not one entry per line')
            key = next(iter(one))
            if key in entries:
                raise ValueError(f'duplicate key {key!r}')
            entries[key] = body
        return 'json', entries
    for line in lines:
        if not line.strip() or line.lstrip().startswith('#'):
            raise ValueError('comments/blank lines in jsonl')
        one = json.loads(line)
        if not (isinstance(one, list) and len(one) >= 2 and isinstance(one[0], str)):
            raise ValueError('not a [en, tr] pair')
        if one[0] in entries:
            raise ValueError(f'duplicate key {one[0]!r}')
        entries[one[0]] = line
    return 'jsonl', entries


def _merge_ordered_maps(base, ours, theirs):
    chosen = {}
    clashes = []
    for key in [*ours, *(k for k in theirs if k not in ours)]:
        o, t, b = ours.get(key), theirs.get(key), base.get(key)
        if o == t or t == b:
            pick = o
        elif o == b:
            pick = t
        else:
            clashes.append(key)
            pick = (o, t)
        if pick is not None:
            chosen[key] = pick

    order = [k for k in ours if k in chosen]
    placed = set(order)
    before = None
    after = {}
    for key in theirs:
        if key in placed:
            before = key
        elif key in chosen:
            after.setdefault(before, []).append(key)
    final = list(after.get(None, []))
    for key in order:
        final.append(key)
        final.extend(after.get(key, []))
    return final, chosen, clashes


def _merge_json_or_jsonl(base_t, ours_t, theirs_t):
    kb, base = _read_line_table(base_t)
    ko, ours = _read_line_table(ours_t)
    kt, theirs = _read_line_table(theirs_t)
    kinds = {k for k in (kb, ko, kt) if k}
    if len(kinds) != 1:
        raise ValueError('mismatched table formats')
    kind = next(iter(kinds))
    final, chosen, clashes = _merge_ordered_maps(base, ours, theirs)
    out = ['{'] if kind == 'json' else []
    for idx, key in enumerate(final):
        comma = ',' if kind == 'json' and idx + 1 < len(final) else ''
        pick = chosen[key]
        if isinstance(pick, tuple):
            o_val, t_val = pick
            out.append('<<<<<<< ours')
            if o_val is not None:
                out.append(o_val + comma)
            out.append('=======')
            if t_val is not None:
                out.append(t_val + comma)
            out.append('>>>>>>> theirs')
        else:
            out.append(pick + comma)
    if kind == 'json':
        out.append('}')
    return '\n'.join(out) + '\n', clashes


_XML_ENTRY_RE = re.compile(
    r'([ \t]*<(string|plurals|string-array)\b[^>]*\bname="([^"]+)"[^>]*>.*?</\2>)',
    re.S,
)
_XML_OPEN_RES_RE = re.compile(r'(<resources\b[^>]*>)', re.S)


def _parse_android_xml(text):
    """Extract opening wrapper, entries keyed by resource name (preserving preceding comments/gaps),
    trailing gap, and closing footer from an Android strings XML."""
    if '\r' in text:
        raise ValueError('CR line endings')
    if not text.strip():
        return '<?xml version="1.0" encoding="utf-8"?>\n<resources>', {}, '\n', '</resources>\n'
    m_open = _XML_OPEN_RES_RE.search(text)
    close_idx = text.rfind('</resources>')
    if not m_open or close_idx < m_open.end():
        raise ValueError('missing <resources> wrapper')
    header = text[:m_open.end()]
    body = text[m_open.end():close_idx]
    entries = {}
    pos = 0
    for m in _XML_ENTRY_RE.finditer(body):
        gap = body[pos:m.start()]
        # Reject files with non-comment/non-whitespace XML elements (e.g. <dimen>, <color>).
        cleaned = re.sub(r'<!--.*?-->', '', gap, flags=re.S).strip()
        if cleaned:
            raise ValueError('non-string elements present')
        name = m.group(3)
        if name in entries:
            raise ValueError(f'duplicate XML name {name!r}')
        # Attach the entry's preceding gap (whitespace + inline comments) so comments survive merges.
        entries[name] = gap + m.group(1)
        pos = m.end()
    tail = body[pos:]
    tail_cleaned = re.sub(r'<!--.*?-->', '', tail, flags=re.S).strip()
    if tail_cleaned:
        raise ValueError('trailing non-string elements present')
    footer = text[close_idx:]
    if not footer.endswith('\n'):
        footer += '\n'
    return header, entries, tail, footer


def _merge_scalar_3way(base, ours, theirs, label):
    if ours == theirs or theirs == base:
        return ours
    if ours == base:
        return theirs
    raise ValueError(f'conflicting {label}')


def _merge_android_xml(base_t, ours_t, theirs_t):
    hb, base, tb, _ = _parse_android_xml(base_t)
    ho, ours, to, footer = _parse_android_xml(ours_t)
    ht, theirs, tt, _ = _parse_android_xml(theirs_t)
    header = _merge_scalar_3way(hb, ho, ht, 'XML header')
    tail = _merge_scalar_3way(tb, to, tt, 'XML trailing comments')
    final, chosen, clashes = _merge_ordered_maps(base, ours, theirs)
    parts = [header]
    for key in final:
        pick = chosen[key]
        if isinstance(pick, tuple):
            o_val, t_val = pick
            parts.append('\n<<<<<<< ours')
            if o_val is not None:
                parts.append(o_val if o_val.startswith('\n') else '\n' + o_val)
            parts.append('\n=======')
            if t_val is not None:
                parts.append(t_val if t_val.startswith('\n') else '\n' + t_val)
            parts.append('\n>>>>>>> theirs')
        else:
            parts.append(pick if pick.startswith('\n') else '\n' + pick)
    parts.append(tail if tail.startswith('\n') or not tail else '\n' + tail)
    if not ''.join(parts).endswith('\n'):
        parts.append('\n')
    parts.append(footer)
    return ''.join(parts), clashes


def merge_files(base_p, ours_p, theirs_p, name=''):
    base_t = pathlib.Path(base_p).read_text(encoding='utf-8')
    ours_t = pathlib.Path(ours_p).read_text(encoding='utf-8')
    theirs_t = pathlib.Path(theirs_p).read_text(encoding='utf-8')
    lower = name.replace('\\', '/').lower()
    try:
        if lower.endswith('.xml'):
            merged, clashes = _merge_android_xml(base_t, ours_t, theirs_t)
        else:
            merged, clashes = _merge_json_or_jsonl(base_t, ours_t, theirs_t)
    except (ValueError, KeyError, json.JSONDecodeError) as exc:
        print(f'i18n_merge: {name or ours_p}: fallback to ordinary merge ({exc})', file=sys.stderr)
        return _fallback(base_p, ours_p, theirs_p)
    pathlib.Path(ours_p).write_text(merged, encoding='utf-8', newline='\n')
    if clashes:
        print(f'i18n_merge: {name or ours_p}: both sides changed {len(clashes)} key(s): {clashes[:5]}', file=sys.stderr)
        return 1
    return 0


def main(argv=None):
    args = list(sys.argv[1:] if argv is None else argv)
    if len(args) < 3:
        print('Usage: i18n_merge.py %O %A %B [%P]', file=sys.stderr)
        return 2
    name = args[3] if len(args) > 3 else args[1]
    return merge_files(args[0], args[1], args[2], name=name)


if __name__ == '__main__':
    sys.exit(main())
