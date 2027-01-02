"""Batch translation CLI and verifier across Host JSON, Desktop Rust, and Android XML locales.

Spans all three localization surfaces in Rubylight / Nightjar:
  - Host JSONs:    rust/assets/locale/*.json (22 locales)
  - Desktop JSONL: client/protocol/desktop-config/src/strings/*.jsonl (14 tables, merge=union;
                   one ["english", "translated"] JSON array per line)
  - Android XML:   client/app/src/main/res/values*/ (base + TV + all resource qualifiers)

Usage:
  python tools/i18n.py check [--surface all|host|desktop|android|console] [--cut] [--strict-host] [--json]
  python tools/i18n.py pending [--surface all|host|android|console] [--json] [--out FILE]
  python tools/i18n.py fold --branch REF [--base REF] [--out PACK.json] [--apply-to-worktree]
  python tools/i18n.py apply-pack PACK.json [PACK2.json ...] [--dry-run]
  python tools/i18n.py install-merge-driver
  python tools/i18n.py apply SPEC.json|- [--dry-run] [--no-cross-fill] [--update-glossary]
  python tools/i18n.py rename {host,desktop,android,android-tv} OLD_KEY NEW_KEY [--dry-run]
  python tools/i18n.py prune  {host,desktop,android,android-tv} [KEY ...] [--stale] [--dry-run]
"""

import argparse
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tomllib
import unicodedata
import xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parents[1]
DEFAULT_GLOSSARY = pathlib.Path(__file__).resolve().parent / 'i18n_glossary.json'

HOST_REL = pathlib.PurePosixPath('rust/assets/locale')
CONSOLE_REL = pathlib.PurePosixPath('rust/web/i18n/locale')
DESKTOP_REL = pathlib.PurePosixPath('client/protocol/desktop-config/src/strings')
DESKTOP_TESTS_RS = DESKTOP_REL / 'tests.rs'
ANDROID_REL = pathlib.PurePosixPath('client/app/src/main/res')
ANDROID_TESTS_JAVA = pathlib.PurePosixPath('client/app/src/test/java/com/limelight/TranslationResourcesTest.java')

CONSOLE_LOCALES = (
    'de', 'es', 'fr', 'it', 'ja', 'ko', 'pl', 'pt-BR', 'ru', 'tr', 'uk', 'vi',
    'zh-Hans', 'zh-Hant',
)
CANON_TO_CONSOLE = {
    'de': 'de', 'es': 'es', 'fr': 'fr', 'it': 'it', 'ja': 'ja', 'ko': 'ko',
    'pl': 'pl', 'pt_BR': 'pt-BR', 'ru': 'ru', 'tr': 'tr', 'uk': 'uk', 'vi': 'vi',
    'zh': 'zh-Hans', 'zh_TW': 'zh-Hant',
}
CONSOLE_TO_CANON = {v: k for k, v in CANON_TO_CONSOLE.items()}

HOST_LOCALES = (
    'bg', 'cs', 'de', 'en', 'en_GB', 'en_US', 'es', 'fr', 'hu', 'it', 'ja',
    'ko', 'pl', 'pt', 'pt_BR', 'ru', 'sv', 'tr', 'uk', 'vi', 'zh', 'zh_TW',
)
DESKTOP_LOCALES = (
    'de', 'es', 'fr', 'it', 'ja', 'ko', 'pl', 'pt_br', 'ru', 'tr', 'uk', 'vi',
    'zh_hans', 'zh_hant',
)
ANDROID_LOCALES = (
    'de', 'es', 'fr', 'it', 'ja', 'ko', 'pl', 'pt-rBR', 'ru', 'tr', 'uk', 'vi',
    'zh-rCN', 'zh-rTW',
)

CANON_TO_DESKTOP = {
    'de': 'de', 'es': 'es', 'fr': 'fr', 'it': 'it', 'ja': 'ja', 'ko': 'ko',
    'pl': 'pl', 'pt_BR': 'pt_br', 'ru': 'ru', 'tr': 'tr', 'uk': 'uk', 'vi': 'vi',
    'zh': 'zh_hans', 'zh_TW': 'zh_hant',
}
DESKTOP_TO_CANON = {v: k for k, v in CANON_TO_DESKTOP.items()}

CANON_TO_ANDROID = {
    'de': 'de', 'es': 'es', 'fr': 'fr', 'it': 'it', 'ja': 'ja', 'ko': 'ko',
    'pl': 'pl', 'pt_BR': 'pt-rBR', 'ru': 'ru', 'tr': 'tr', 'uk': 'uk', 'vi': 'vi',
    'zh': 'zh-rCN', 'zh_TW': 'zh-rTW',
}
ANDROID_TO_CANON = {v: k for k, v in CANON_TO_ANDROID.items()}

LOCALE_ALIASES = {
    'en': 'en', 'en-gb': 'en_GB', 'en_gb': 'en_GB', 'en-us': 'en_US', 'en_us': 'en_US',
    'bg': 'bg', 'cs': 'cs', 'de': 'de', 'es': 'es', 'fr': 'fr', 'hu': 'hu',
    'it': 'it', 'ja': 'ja', 'ko': 'ko', 'pl': 'pl', 'pt': 'pt',
    'pt-br': 'pt_BR', 'pt_br': 'pt_BR', 'pt-rbr': 'pt_BR',
    'ru': 'ru', 'sv': 'sv', 'tr': 'tr', 'uk': 'uk', 'vi': 'vi',
    'zh': 'zh', 'zh-cn': 'zh', 'zh_cn': 'zh', 'zh-rcn': 'zh', 'zh-hans': 'zh', 'zh_hans': 'zh',
    'zh-tw': 'zh_TW', 'zh_tw': 'zh_TW', 'zh-rtw': 'zh_TW', 'zh-hant': 'zh_TW', 'zh_hant': 'zh_TW',
}

HOST_PH_RE = re.compile(r'\{[A-Za-z0-9_]+\}')
ANDROID_PH_RE = re.compile(r'%(\d+\$)?[-#+0,(]*\d*(\.\d+)?[sdfxXc%]')
ANDROID_BARE_APOS_RE = re.compile(r"(?<!\\)'")
ANDROID_BARE_QUOTE_RE = re.compile(r'(?<!\\)"')
ANDROID_BASE_DIR_RE = re.compile(r'^values-([a-z]{2}(?:-r[A-Z]{2})?)$')
ANDROID_TV_DIR_RE = re.compile(r'^values-([a-z]{2}(?:-r[A-Z]{2})?)-television$')
TOOLS_IGNORE_ATTR = '{http://schemas.android.com/tools}ignore'

EXPERIMENTAL_WORDS = (
    'experiment', 'expérimental', 'sperimental', 'eksperyment', 'эксперимент',
    'експеримент', 'deneysel', '実験', '실험', '实验', '實驗',
)
HOTKEY_CAPS = (('ctrl', 'Ctrl'), ('shift', 'Shift'), ('enter', 'Enter'), ('del', 'Del'))
DEFAULT_SAME_IN_ENGLISH = frozenset({
    'Xbox', 'PlayStation', 'Nintendo', 'HDR', 'CPU', 'GPU', 'Guide', 'Start',
    'Ctrl', 'Shift', 'Enter', 'Del', 'OK', 'PIN', 'Co-op', 'Stereo', 'Codec',
    'Software', 'Video', 'Audio', 'PC', 'PCs', 'App', 'USB', 'PyroWave',
    'RTX HDR', 'RTX Video', 'V-Sync', 'Bitrate', 'Debug', 'Overlay', 'Mouse',
})
DEFAULT_ANDROID_SAME_IN_ENGLISH = frozenset({
    'Xbox', 'PlayStation', 'Nintendo', 'HDR', 'CPU', 'GPU', 'Guide', 'Start',
    'Radeon Anti-Lag', 'Radeon Chill', 'Radeon Boost', 'Radeon Image Sharpening',
    'Enhanced Sync', 'Frame Rate Target Control', 'AMD Fluid Motion Frames',
    'Radeon Super Resolution', 'NVIDIA GameStream', 'Ctrl', 'Shift', 'Ctrl+F',
    'V-Sync', 'OK', 'Share / Misc', 'PIN', 'Co-op', 'Enter', 'Del', 'Stereo',
    'Codec', 'Back / Select', 'Software', 'Video', 'Audio', 'Jitter', 'Offline',
    'PCs', 'Streaming', 'App', 'Relay (DERP)', 'Store', 'Bitrate', 'Debug',
    'Headset', 'Overlay', 'Frame pacing', 'Mouse', 'X / West',
    'Paddle 1', 'Paddle 2', 'Paddle 3', 'Paddle 4', 'Type', 'Options', 'Axes',
    'Compact', 'Micro', 'Direct', 'Passphrase', 'Home', 'Upscaling', 'Folder',
    'Layout', 'Logs', 'Link', '5.1 surround', '7.1 surround', '7.1.4 surround',
    'Game Bar', 'Collection', 'Online', 'Desktop', 'Renderer', 'PC',
    'Low Latency Mode', 'Smooth Motion', 'PyroWave', 'USB', 'Decoder', 'Image',
    'System', 'Frame Warp', 'RTX HDR', 'RTX Video', 'Internet (IPv6)',
    'Controller', 'Details', 'Standard', 'Normal', 'Genre', 'Genres', 'Vibration',
    'Installation', 'Wake-on-LAN', 'Trackpad', 'Touchpad', 'Multi-touch',
    'Steam Controller', 'Xbox One', 'Xbox 360 (ViGEmBus)', 'DualShock 4',
    'DualSense (USB/IP)', 'Switch 2 Pro (USB/IP)', 'DualShock 4 (ViGEmBus)',
    'Beacon · ES-DE · Daijisho · Pegasus',
})
DEFAULT_TIGHT_LABELS = frozenset({
    'addpc_button', 'applist_menu_cancel', 'crash_report_not_now',
    'keyboard_shortcuts_save', 'keyboard_shortcuts_delete', 'keyboard_shortcuts_replace_button',
    'host_profile_save', 'host_menu_rename', 'host_rename_save',
    'latency_benchmark_start', 'latency_benchmark_share', 'library_retry',
    'remote_next', 'remote_previous', 'remote_test', 'report_problem_share',
    'help', 'settings', 'library_search', 'library_options',
    'help_connect_link', 'help_pairing_link', 'help_controls_link',
    'help_profiles_link', 'help_problems_link', 'help_report_link',
})


# ---- Common helpers ----

def normalize_locale(code):
    """Normalize any surface locale code (e.g. pt-rBR, zh_hans, values-de) to canonical form."""
    raw = str(code).strip()
    if raw.startswith('values-'):
        raw = raw[len('values-'):]
    if raw.endswith('-television'):
        raw = raw[:-len('-television')]
    key = raw.lower()
    if key in LOCALE_ALIASES:
        return LOCALE_ALIASES[key]
    raise ValueError(f'unknown locale code: {code!r}')


def normalize_translations_map(raw_map):
    """Return {canonical_locale: value} from a user-provided translations dict."""
    out = {}
    for code, text in (raw_map or {}).items():
        canon = normalize_locale(code)
        if not isinstance(text, str):
            raise ValueError(f'translation for {code!r} must be a string')
        out[canon] = text
    return out


def load_glossary(path=None):
    """Load the shared glossary JSON file."""
    target = pathlib.Path(path) if path else DEFAULT_GLOSSARY
    if not target.is_file():
        return {'schema_version': 1, 'locales': {}, 'host_legacy_missing': {}, 'entries': {}}
    return json.loads(target.read_text(encoding='utf-8'))


def save_glossary(glossary, path=None):
    target = pathlib.Path(path) if path else DEFAULT_GLOSSARY
    target.write_text(json.dumps(glossary, indent=2, ensure_ascii=False) + '\n', encoding='utf-8', newline='\n')


def write_lf(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text.replace('\r\n', '\n'), encoding='utf-8', newline='\n')


def check_lf(path):
    return b'\r\n' not in path.read_bytes()


# ---- Host JSON surface ----

def flatten_json(obj, prefix=''):
    out = {}
    for k, v in obj.items():
        key = f'{prefix}.{k}' if prefix else k
        if isinstance(v, dict):
            out.update(flatten_json(v, key))
        else:
            out[key] = v
    return out


def set_nested(obj, dotted_key, value):
    parts = dotted_key.split('.')
    cur = obj
    for part in parts[:-1]:
        nxt = cur.get(part)
        if nxt is None:
            nxt = {}
            cur[part] = nxt
        elif not isinstance(nxt, dict):
            raise ValueError(f'key conflict at {part!r} in {dotted_key!r}: existing scalar')
        cur = nxt
    cur[parts[-1]] = value


def get_nested(obj, dotted_key):
    cur = obj
    for part in dotted_key.split('.'):
        if not isinstance(cur, dict) or part not in cur:
            return None, False
        cur = cur[part]
    return cur, True


def delete_nested(obj, dotted_key):
    parts = dotted_key.split('.')
    stack = []
    cur = obj
    for part in parts[:-1]:
        if not isinstance(cur, dict) or part not in cur:
            return False
        stack.append((cur, part))
        cur = cur[part]
    if not isinstance(cur, dict) or parts[-1] not in cur:
        return False
    del cur[parts[-1]]
    for parent, part in reversed(stack):
        if isinstance(parent[part], dict) and not parent[part]:
            del parent[part]
    return True


def host_legacy_allowed(glossary, locale):
    """Frozen legacy missing keys permitted in a host locale unless --strict-host."""
    cfg = glossary.get('host_legacy_missing') or {}
    if not cfg or locale == 'en':
        return set()
    allowed = set(cfg.get('common') or [])
    if locale != 'de':
        allowed.update(cfg.get('couch_menu_en_de_only') or [])
        allowed.update(cfg.get('non_de_extra') or [])
    override = (cfg.get('overrides') or {}).get(locale) or {}
    allowed.update(override.get('extra_missing') or [])
    allowed.difference_update(override.get('present_from_common') or [])
    return allowed


def check_host(root, glossary, strict_host=False, cut=False):
    issues = []
    host_dir = root / HOST_REL
    if not host_dir.is_dir():
        return {'locales': 0, 'keys': 0, 'issues': [f'host: missing directory {HOST_REL}']}
    actual_files = {p.stem: p for p in sorted(host_dir.glob('*.json'))}
    for loc in HOST_LOCALES:
        if loc not in actual_files:
            issues.append(f'host/{loc}.json: missing locale file')
    if 'en' not in actual_files:
        return {'locales': len(actual_files), 'keys': 0, 'issues': issues or ['host/en.json: missing']}

    parsed = {}
    for loc, path in actual_files.items():
        if not check_lf(path):
            issues.append(f'host/{loc}.json: contains CRLF line endings')
        try:
            data = json.loads(path.read_text(encoding='utf-8'))
        except json.JSONDecodeError as exc:
            issues.append(f'host/{loc}.json: invalid JSON ({exc})')
            continue
        if not isinstance(data, dict):
            issues.append(f'host/{loc}.json: root must be a JSON object')
            continue
        parsed[loc] = flatten_json(data)

    en_flat = parsed.get('en', {})
    for key, val in en_flat.items():
        if isinstance(val, str) and not val.strip():
            issues.append(f'host/en.json/{key}: empty string')

    enforce_complete = bool(cut or strict_host)
    legacy_skipped = 0
    pending_missing = 0
    pending_stale = 0
    for loc, flat in parsed.items():
        if loc == 'en':
            continue
        allowed_miss = set() if strict_host else host_legacy_allowed(glossary, loc)
        for key in sorted(set(flat) - set(en_flat)):
            if enforce_complete:
                issues.append(f'host/{loc}.json/{key}: stale key not in en.json')
            else:
                pending_stale += 1
        for key in sorted(set(en_flat) - set(flat)):
            if key in allowed_miss:
                legacy_skipped += 1
            elif enforce_complete:
                issues.append(f'host/{loc}.json/{key}: missing translation')
            else:
                pending_missing += 1
        for key, val in flat.items():
            if isinstance(val, str) and not val.strip():
                issues.append(f'host/{loc}.json/{key}: empty string')
            if key in en_flat and isinstance(val, str) and isinstance(en_flat[key], str):
                ep = sorted(HOST_PH_RE.findall(en_flat[key]))
                vp = sorted(HOST_PH_RE.findall(val))
                if ep != vp:
                    issues.append(f'host/{loc}.json/{key}: placeholders {vp} differ from en {ep}')

    return {
        'locales': len(actual_files),
        'keys': len(en_flat),
        'legacy_baselined': legacy_skipped,
        'pending': pending_missing,
        'stale': pending_stale,
        'issues': issues,
    }


# ---- Desktop Rust string table surface ----

def parse_rust_literal(text, pos):
    """Parse a Rust double-quoted string literal starting at text[pos] == '\"'.

    Returns (decoded_value, end_pos) where text[end_pos - 1] == '\"'.
    Matches client/protocol/desktop-config/src/strings/tests.rs::literal.
    """
    if pos >= len(text) or text[pos] != '"':
        raise ValueError(f'expected opening quote at offset {pos}')
    out = []
    i = pos + 1
    n = len(text)
    while i < n:
        ch = text[i]
        if ch == '"':
            return ''.join(out), i + 1
        if ch == '\\':
            if i + 1 >= n:
                raise ValueError('unterminated escape in Rust string literal')
            nxt = text[i + 1]
            if nxt == 'n':
                out.append('\n'); i += 2
            elif nxt == 't':
                out.append('\t'); i += 2
            elif nxt == 'r':
                out.append('\r'); i += 2
            elif nxt == '"':
                out.append('"'); i += 2
            elif nxt == '\\':
                out.append('\\'); i += 2
            elif nxt == "'":
                out.append("'"); i += 2
            elif nxt == 'u' and i + 2 < n and text[i + 2] == '{':
                end = text.find('}', i + 3)
                if end == -1:
                    raise ValueError('unterminated \\u{...} escape')
                out.append(chr(int(text[i + 3:end], 16)))
                i = end + 1
            elif nxt in ('\n', '\r'):
                i += 2
                while i < n and text[i] in ' \t\r\n':
                    i += 1
            else:
                raise ValueError(f'unsupported Rust escape \\{nxt} at offset {i}')
        else:
            out.append(ch)
            i += 1
    raise ValueError(f'unterminated Rust string literal starting at offset {pos}')


def parse_jsonl_table(text):
    """Parse a Desktop JSONL string table (`["en", "tr"]` per line, `#` comments allowed).

    Returns dict with keys: lines (list of raw lines without trailing newline) and
    entries (list of dicts with en, tr, line_index).
    """
    lines = text.split('\n')
    if lines and lines[-1] == '':
        lines = lines[:-1]
    entries = []
    for idx, line in enumerate(lines):
        stripped = line.strip()
        if not stripped or stripped.startswith('#'):
            continue
        try:
            pair = json.loads(stripped)
        except json.JSONDecodeError as exc:
            raise ValueError(f'line {idx + 1}: invalid JSON ({exc.msg})') from exc
        if not isinstance(pair, list) or len(pair) != 2 or not all(isinstance(x, str) for x in pair):
            raise ValueError(f'line {idx + 1}: expected a 2-string JSON array ["en", "tr"]')
        entries.append({'en': pair[0], 'tr': pair[1], 'line_index': idx})
    return {'lines': lines, 'entries': entries}


def desktop_placeholders(template):
    """Return [(arg_index, is_explicit)] matching strings.rs::placeholders."""
    found = []
    nxt = 0
    i = 0
    n = len(template)
    while i < n:
        if template[i] in '{}':
            if i + 1 < n and template[i + 1] == template[i]:
                i += 2
                continue
            if template[i] == '{':
                end = template.find('}', i + 1)
                if end == -1:
                    break
                inner = template[i + 1:end]
                if inner.isdigit():
                    found.append((int(inner), True))
                else:
                    found.append((nxt, False))
                    nxt += 1
                i = end + 1
                continue
        i += 1
    return found


def load_same_in_english(root):
    """Read SAME_IN_ENGLISH from strings/tests.rs when present."""
    tests_rs = root / DESKTOP_TESTS_RS
    if not tests_rs.is_file():
        return set(DEFAULT_SAME_IN_ENGLISH)
    text = tests_rs.read_text(encoding='utf-8')
    m = re.search(r'const\s+SAME_IN_ENGLISH\s*:\s*&\[&str\]\s*=\s*&\[(.*?)\];', text, re.S)
    if not m:
        return set(DEFAULT_SAME_IN_ENGLISH)
    items = set()
    body = m.group(1)
    i = 0
    while i < len(body):
        if body[i] == '"':
            val, i = parse_rust_literal(body, i)
            items.add(val)
        else:
            i += 1
    return items


def validate_desktop_pair(lang, english, translated, same_in_english):
    """Validate a single Desktop (english, translated) pair per strings/tests.rs rules."""
    errs = []
    if not english.strip() or not translated.strip():
        errs.append(f'desktop/{lang}: empty side for {english!r}')
        return errs
    ep = desktop_placeholders(english)
    tp = desktop_placeholders(translated)
    if sorted(p[0] for p in ep) != sorted(p[0] for p in tp):
        errs.append(f'desktop/{lang}: placeholders differ for {english!r}')
    elif len(ep) > 1 and not all(p[1] for p in tp):
        errs.append(f'desktop/{lang}: multiple placeholders must be indexed ({{0}}, {{1}}) for {english!r}')
    if english.startswith(' ') != translated.startswith(' '):
        errs.append(f'desktop/{lang}: leading space differs for {english!r}')
    if english.endswith('\n') != translated.endswith('\n'):
        errs.append(f'desktop/{lang}: trailing newline differs for {english!r}')
    if english.count('\n') != translated.count('\n'):
        errs.append(f'desktop/{lang}: line breaks differ for {english!r}')
    if english == translated and english not in same_in_english:
        errs.append(f'desktop/{lang}: untranslated label left in English: {english!r}')
    if 'experiment' in english.lower():
        errs.append(f'desktop/{lang}: English text says experimental: {english!r}')
    low_tr = translated.lower()
    if any(w in low_tr for w in EXPERIMENTAL_WORDS):
        errs.append(f'desktop/{lang}: translated text says experimental for {english!r}')
    return errs


_DESKTOP_SCAN_CRATES = (
    'desktop-ui',
    'desktop',
    'desktop-media',
    'desktop-config',
    'webos',
    'policy',
    'traverse',
)

_DESKTOP_HELPERS = (
    ('plain_button(', 1),
    ('quiet_button(', 1),
    ('danger_button(', 1),
    ('rows.section(', 1),
    ('rows.group(', 1),
    ('primary_button(', 1),
    ('text_button(', 1),
    ('header_button(', 1),
    ('chip(', 1),
    ('state_chip(', 1),
    ('link_button(', 1),
    ('section(', 1),
    ('section_at(', 1),
    ('row(', 2),
    ('setting_row(', 2),
)


def _is_desktop_test_path(rel):
    if rel.endswith('/network_test.rs'):
        return False
    return (
        rel.endswith('/tests.rs')
        or rel.endswith('_tests.rs')
        or rel.endswith('_test.rs')
        or '/tests/' in rel
        or '_tests/' in rel
        or '/strings/' in rel
        or rel == 'desktop/src/app/control_center/journey.rs'
        or rel.endswith('/defaults_gen.rs')
        or rel.endswith('/settings_catalog_gen.rs')
    )


def _rust_production(source):
    pos = 0
    while True:
        at = source.find('#[cfg(test)]', pos)
        if at == -1:
            return source
        pos = at + len('#[cfg(test)]')
        rest = source[pos:].lstrip()
        while rest.startswith('#['):
            end = rest.find(']')
            if end == -1:
                break
            rest = rest[end + 1:].lstrip()
        if rest.startswith(('mod ', 'pub mod ', 'pub(crate) mod ')):
            return source[:at]


def _rust_literal(text, start=0):
    """Parse a Rust string literal starting at text[start] == '"'. Returns (value, end_idx) or None."""
    n = len(text)
    if start >= n or text[start] != '"':
        return None
    out = []
    i = start + 1
    while i < n:
        c = text[i]
        if c == '"':
            return ''.join(out), i + 1
        if c == '\r' and i + 1 < n and text[i + 1] == '\n':
            i += 1
            continue
        if c == '\\':
            i += 1
            if i >= n:
                return None
            esc = text[i]
            if esc == 'n':
                out.append('\n')
                i += 1
            elif esc == 't':
                out.append('\t')
                i += 1
            elif esc == '"':
                out.append('"')
                i += 1
            elif esc == '\\':
                out.append('\\')
                i += 1
            elif esc == "'":
                out.append("'")
                i += 1
            elif esc == 'u' and i + 1 < n and text[i + 1] == '{':
                end = text.find('}', i + 2)
                if end == -1:
                    return None
                try:
                    out.append(chr(int(text[i + 2:end], 16)))
                except ValueError:
                    return None
                i = end + 1
            elif esc in ('\n', '\r'):
                i += 1
                while i < n and text[i].isspace():
                    i += 1
            else:
                return None
        else:
            out.append(c)
            i += 1
    return None


def _rust_char_literal_end(text, start):
    n = len(text)
    if start + 2 >= n or text[start] != "'":
        return None
    if text[start + 1] == '\\':
        end = text.find("'", start + 3)
        return end + 1 if end != -1 else None
    if text[start + 2] == "'":
        return start + 3
    return None


def _rust_strip_comments(source):
    text = _rust_production(source)
    out = []
    i = 0
    n = len(text)
    while i < n:
        c = text[i]
        if c == '/' and i + 1 < n and text[i + 1] == '/':
            end = text.find('\n', i)
            if end == -1:
                end = n
            out.append(' ' * (end - i))
            i = end
        elif c == '/' and i + 1 < n and text[i + 1] == '*':
            end = text.find('*/', i + 2)
            end = n if end == -1 else end + 2
            out.append(''.join('\n' if ch == '\n' else ' ' for ch in text[i:end]))
            i = end
        elif c == '"':
            parsed = _rust_literal(text, i)
            end = parsed[1] if parsed is not None else i + 1
            out.append(text[i:end])
            i = end
        elif c == "'":
            end = _rust_char_literal_end(text, i) or (i + 1)
            out.append(text[i:end])
            i = end
        else:
            out.append(c)
            i += 1
    return ''.join(out)


def _rust_split_args(code, start):
    args = []
    depth = 0
    seg = start
    i = start
    n = len(code)
    while i < n:
        c = code[i]
        if c == '"':
            parsed = _rust_literal(code, i)
            i = parsed[1] if parsed is not None else i + 1
            continue
        if c == "'":
            i = _rust_char_literal_end(code, i) or (i + 1)
            continue
        if c in '([{':
            depth += 1
        elif c in ')]}':
            if depth == 0:
                break
            depth -= 1
        elif c == ',' and depth == 0:
            args.append(code[seg:i])
            seg = i + 1
        i += 1
    tail = code[seg:i]
    if tail.strip():
        args.append(tail)
    return args


def _rust_starts_call(code, start):
    if start == 0:
        return True
    prev = code[start - 1]
    return not (prev.isalnum() or prev in ('_', '.'))


def _scan_desktop_sources(root):
    """Scan Desktop Rust sources, the Samsung app and package-ios.py for marked translation literals.

    Returns (marked_map, ios_keys) where marked_map maps literal -> first 'file:line' location.
    Returns (None, set()) if client/protocol sources are not present in `root`.
    """
    proto = root / 'client/protocol'
    if not (proto / 'desktop-ui/src').is_dir() and not (proto / 'desktop/src').is_dir():
        return None, set()
    marked = {}
    for crate in _DESKTOP_SCAN_CRATES:
        src_dir = proto / crate / 'src'
        if not src_dir.is_dir():
            continue
        for path in sorted(src_dir.rglob('*.rs')):
            rel = path.relative_to(proto).as_posix()
            if _is_desktop_test_path(rel):
                continue
            code = _rust_strip_comments(path.read_text(encoding='utf-8'))
            for call in ('tr(', 'trf(', 'en('):
                pos = 0
                while True:
                    at = code.find(call, pos)
                    if at == -1:
                        break
                    pos = at + len(call)
                    if not _rust_starts_call(code, at):
                        continue
                    j = pos
                    while j < len(code) and code[j].isspace():
                        j += 1
                    parsed = _rust_literal(code, j)
                    if parsed is not None:
                        line = code.count('\n', 0, at) + 1
                        marked.setdefault(parsed[0], f'{rel}:{line}')
            for prefix, count in _DESKTOP_HELPERS:
                pos = 0
                while True:
                    at = code.find(prefix, pos)
                    if at == -1:
                        break
                    pos = at + len(prefix)
                    if not _rust_starts_call(code, at):
                        continue
                    args = _rust_split_args(code, pos)
                    if not args or args[0].strip() != 'ui':
                        continue
                    skip = 4 if prefix == 'setting_row(' else 1
                    for arg in args[skip:skip + count]:
                        stripped = arg.strip()
                        parsed = _rust_literal(stripped, 0)
                        if parsed is not None and parsed[0]:
                            line = code.count('\n', 0, at) + 1
                            marked.setdefault(parsed[0], f'{rel}:{line}')
    # The Samsung app takes its texts from the same tables (client/tizen/tools/build.mjs).
    tizen = root / 'client/tizen/app/tv-app.js'
    if tizen.is_file():
        code = tizen.read_text(encoding='utf-8')
        for found in re.finditer(r'''\bt\(\s*(['"])((?:\\.|(?!\1).)+)\1''', code):
            line = code.count('\n', 0, found.start()) + 1
            marked.setdefault(re.sub(r'\\(.)', r'\1', found[2]), f'tizen/app/tv-app.js:{line}')
    ios_keys = set()
    ios_pkg = proto / 'desktop/package-ios.py'
    if ios_pkg.is_file():
        for line in ios_pkg.read_text(encoding='utf-8').splitlines():
            if line.startswith(('SHORTCUT_TITLES = ', 'SHORTCUT_PHRASES = ')):
                parts = line.split('"')
                for val in parts[1::2]:
                    ios_keys.add(val)
    return marked, ios_keys


def check_desktop(root, cut=False):
    issues = []
    desk_dir = root / DESKTOP_REL
    if not desk_dir.is_dir():
        return {'locales': 0, 'keys': 0, 'issues': [f'desktop: missing directory {DESKTOP_REL}']}

    same_in_english = load_same_in_english(root)
    tables = {}
    for lang in DESKTOP_LOCALES:
        seen = {}
        where = f'desktop/{lang}.jsonl'
        path = desk_dir / f'{lang}.jsonl'
        if not path.is_file():
            issues.append(f'{where}: missing table file')
            tables[lang] = seen
            continue
        if not check_lf(path):
            issues.append(f'{where}: contains CRLF line endings')
        try:
            parsed = parse_jsonl_table(path.read_text(encoding='utf-8'))
        except ValueError as exc:
            issues.append(f'{where}: {exc}')
            tables[lang] = seen
            continue
        for row in parsed['entries']:
            en, tr = row['en'], row['tr']
            if en in seen:
                issues.append(f'{where}: duplicate key {en!r}')
                continue
            seen[en] = tr
            issues.extend(validate_desktop_pair(lang, en, tr, same_in_english))
        tables[lang] = seen

    if tables:
        all_keys = set().union(*tables.values())
        for lang, entries in tables.items():
            for key in sorted(all_keys - set(entries)):
                issues.append(f'desktop/{lang}.jsonl: missing key {key!r}')
    else:
        all_keys = set()

    pending_count = 0
    stale_count = 0
    if cut and tables:
        marked, ios_keys = _scan_desktop_sources(root)
        if marked is not None:
            used_keys = set(marked) | ios_keys
            for lang, entries in sorted(tables.items()):
                missing = sorted(set(marked) - set(entries))
                for key in missing[:25]:
                    issues.append(f'desktop/{lang}.jsonl: missing marked text {key!r} ({marked[key]})')
                if len(missing) > 25:
                    issues.append(f'desktop/{lang}.jsonl: ... and {len(missing) - 25} more missing marked text(s)')
                pending_count += len(missing)
                unused = sorted(set(entries) - used_keys)
                for key in unused[:25]:
                    issues.append(f'desktop/{lang}.jsonl: stale unused key {key!r}')
                if len(unused) > 25:
                    issues.append(f'desktop/{lang}.jsonl: ... and {len(unused) - 25} more stale key(s)')
                stale_count += len(unused)

    # Hotkey key-cap parity against Android strings_stream_hotkeys.xml (matches strings/tests.rs)
    res_dir = root / ANDROID_REL
    if tables and (res_dir / 'values/strings_stream_hotkeys.xml').is_file():
        for lang, entries in tables.items():
            and_loc = CANON_TO_ANDROID[DESKTOP_TO_CANON[lang]]
            hotkeys_xml = res_dir / f'values-{and_loc}/strings_stream_hotkeys.xml'
            if not hotkeys_xml.is_file():
                continue
            try:
                xml_root = ET.parse(hotkeys_xml).getroot()
            except ET.ParseError:
                continue
            by_name = {el.get('name'): ''.join(el.itertext()) for el in xml_root if el.tag == 'string'}
            for suffix, key in HOTKEY_CAPS:
                xml_key = f'key_cap_{suffix}'
                if xml_key in by_name and key in entries and by_name[xml_key] != entries[key]:
                    issues.append(
                        f'desktop/{lang}.jsonl vs android/values-{and_loc}: '
                        f'{key!r}={entries[key]!r} != {xml_key}={by_name[xml_key]!r}'
                    )

    return {
        'locales': len(tables),
        'keys': len(all_keys),
        'pending': pending_count,
        'stale': stale_count,
        'issues': issues,
    }


def desktop_table_path(root, lang):
    return root / DESKTOP_REL / f'{lang}.jsonl'


def desktop_keys(text):
    return {row['en'] for row in parse_jsonl_table(text)['entries']}


def _format_jsonl_entry(en, tr):
    return json.dumps([en, tr], ensure_ascii=False)


def apply_desktop_edit(text, updates):
    """Apply (english, translated) edits to a Desktop JSONL table preserving comments & merge=union."""
    parsed = parse_jsonl_table(text)
    lines = list(parsed['lines'])
    by_key = {row['en']: row['line_index'] for row in parsed['entries']}
    for en, tr in updates:
        formatted = _format_jsonl_entry(en, tr)
        if en in by_key:
            lines[by_key[en]] = formatted
        else:
            by_key[en] = len(lines)
            lines.append(formatted)
    return '\n'.join(lines) + ('\n' if lines else '')


def rename_desktop_key(text, old_key, new_key):
    parsed = parse_jsonl_table(text)
    lines = list(parsed['lines'])
    by_key = {row['en']: row for row in parsed['entries']}
    if old_key not in by_key:
        raise KeyError(old_key)
    if new_key in by_key:
        raise ValueError(f'target key already exists: {new_key!r}')
    row = by_key[old_key]
    lines[row['line_index']] = _format_jsonl_entry(new_key, row['tr'])
    return '\n'.join(lines) + ('\n' if lines else '')


def prune_desktop_keys(text, keys_to_remove):
    parsed = parse_jsonl_table(text)
    remove_set = set(keys_to_remove)
    drop_indices = set()
    removed = []
    for row in parsed['entries']:
        if row['en'] in remove_set:
            drop_indices.add(row['line_index'])
            removed.append(row['en'])
    kept = [line for idx, line in enumerate(parsed['lines']) if idx not in drop_indices]
    return ('\n'.join(kept) + ('\n' if kept else '')), removed


# ---- Android XML surface ----

def display_width(text):
    """Display columns matching TranslationResourcesTest.java::width (CJK = 2)."""
    cols = 0
    for ch in text:
        cp = ord(ch)
        if 0x3000 <= cp <= 0x303F or 0xFF00 <= cp <= 0xFF60:
            cols += 2
            continue
        eaw = unicodedata.east_asian_width(ch)
        if eaw in ('W', 'F'):
            cols += 2
        else:
            cols += 1
    return cols


def fits_tight_label(english, translated):
    en_w = display_width(english)
    return display_width(translated) <= max(2 * en_w, en_w + 10)


def load_tight_labels(root):
    java = root / ANDROID_TESTS_JAVA
    if not java.is_file():
        return set(DEFAULT_TIGHT_LABELS)
    text = java.read_text(encoding='utf-8')
    m = re.search(r'TIGHT_LABELS\s*=\s*Set\.of\((.*?)\);', text, re.S)
    if not m:
        return set(DEFAULT_TIGHT_LABELS)
    return set(re.findall(r'"([^"]+)"', m.group(1)))


def load_android_same_in_english(root):
    """Read SAME_IN_ENGLISH from TranslationResourcesTest.java (mirrors the desktop list)."""
    java = root / ANDROID_TESTS_JAVA
    if not java.is_file():
        return set(DEFAULT_ANDROID_SAME_IN_ENGLISH)
    text = java.read_text(encoding='utf-8')
    m = re.search(r'SAME_IN_ENGLISH\s*=\s*Set\.of\((.*?)\);', text, re.S)
    if not m:
        return set(DEFAULT_ANDROID_SAME_IN_ENGLISH)
    return set(re.findall(r'"([^"]+)"', m.group(1)))


def android_is_long_prose(english):
    """Long prose a translation may not leave in English (mirrors TranslationResourcesTest).

    At least 20 characters and four words outside placeholders (so format-only strings and
    unit labels never count), spanning at least two sentences or 90 characters. Single-sentence
    hints under 90 characters are not flagged; German is exempt at the call sites.
    """
    text = english.strip()
    if len(text) < 20:
        return False
    words = re.findall(r'[^\W\d_]+', ANDROID_PH_RE.sub(' ', text), flags=re.UNICODE)
    if len(words) < 4:
        return False
    sentences = len(re.findall(r'[.!?]+(?=\s|$)', text))
    return sentences >= 2 or len(text) >= 90


def android_same_normalize(text):
    """Fold Android escapes and the typographic apostrophe so copies compare equal."""
    return android_unescape(text).replace('\u2019', "'")


def android_placeholders(text):
    return sorted(m.group(0) for m in ANDROID_PH_RE.finditer(text))


def android_unescape(text):
    return text.replace("\\'", "'").replace('\\"', '"').replace('\\n', '\n')


def android_escape_value(text, raw_xml=False):
    """Format a string for Android XML <string> body (matching TranslationResourcesTest rules)."""
    def _escape_quotes(segment):
        segment = segment.replace('\n', '\\n')
        segment = ANDROID_BARE_APOS_RE.sub(r"\\'", segment)
        segment = ANDROID_BARE_QUOTE_RE.sub(r'\\"', segment)
        return segment

    if not raw_xml:
        out = re.sub(r'&(?!amp;|lt;|gt;|quot;|apos;|#\d+;|#x[0-9a-fA-F]+;)', '&amp;', text)
        out = out.replace('<', '&lt;').replace('>', '&gt;')
        return _escape_quotes(out)
    # Preserve inline XML tags/attributes while escaping quotes only in text segments
    parts = re.split(r'(<[^>]+>)', text)
    return ''.join(p if p.startswith('<') and p.endswith('>') else _escape_quotes(p) for p in parts)


def load_android_dir(directory, require_translatable_only=False):
    """Load Android string/plurals/string-array resources from all *.xml files in a values* dir.

    Returns ({name: {type, formatted, values, file, only_refs, ignore_missing}}, issues).
    """
    entries = {}
    issues = []
    for path in sorted(directory.glob('*.xml')):
        if not check_lf(path):
            issues.append(f'android/{directory.name}/{path.name}: contains CRLF line endings')
        try:
            root_el = ET.parse(path).getroot()
        except ET.ParseError as exc:
            issues.append(f'android/{directory.name}/{path.name}: invalid XML ({exc})')
            continue
        file_ignore = 'MissingTranslation' in root_el.attrib.get(TOOLS_IGNORE_ATTR, '')
        for el in root_el:
            if el.tag not in ('string', 'plurals', 'string-array'):
                continue
            if el.get('translatable') == 'false':
                continue
            name = el.get('name')
            if not name:
                continue
            el_ignore = file_ignore or ('MissingTranslation' in el.attrib.get(TOOLS_IGNORE_ATTR, ''))
            formatted = el.get('formatted') != 'false'
            vals = {}
            only_refs = False
            if el.tag == 'string':
                vals[''] = ''.join(el.itertext())
            else:
                items = el.findall('item')
                only_refs = bool(items) and all((''.join(i.itertext())).strip().startswith('@') for i in items)
                for idx, item in enumerate(items):
                    k = item.get('quantity') if el.tag == 'plurals' else str(idx)
                    vals[k] = ''.join(item.itertext())
            if require_translatable_only and (el_ignore or (el.tag != 'string' and only_refs)):
                continue
            entries[name] = {
                'type': el.tag,
                'formatted': formatted,
                'values': vals,
                'file': path.name,
                'only_refs': only_refs,
                'ignore_missing': el_ignore,
            }
    return entries, issues


def android_xml_text(escaped_xml):
    """Return decoded XML text content (matching Android DOM getTextContent / itertext)."""
    return ''.join(ET.fromstring(f'<string>{escaped_xml}</string>').itertext())


def validate_android_text(where, decoded_text):
    """Validate already-decoded XML text content (matching TranslationResourcesTest.java)."""
    errs = []
    if ANDROID_BARE_APOS_RE.search(decoded_text):
        errs.append(f'{where}: unescaped apostrophe (use \\\' or ’)')
    if ANDROID_BARE_QUOTE_RE.search(decoded_text):
        errs.append(f'{where}: unescaped double quote (use \\" or typographic quotes)')
    return errs


def check_android(root, cut=False):
    issues = []
    pending_missing = 0
    pending_stale = 0
    res_dir = root / ANDROID_REL
    if not res_dir.is_dir():
        return {'folders': 0, 'base_locales': 0, 'tv_locales': 0, 'keys': 0, 'issues': [f'android: missing {ANDROID_REL}']}

    tight_labels = load_tight_labels(root)
    same_in_english = load_android_same_in_english(root)
    all_values_dirs = sorted(d for d in res_dir.iterdir() if d.is_dir() and d.name.startswith('values'))
    base_dirs = {}
    tv_dirs = {}
    other_dirs = []
    for d in all_values_dirs:
        if d.name in ('values', 'values-television'):
            continue
        m_base = ANDROID_BASE_DIR_RE.match(d.name)
        m_tv = ANDROID_TV_DIR_RE.match(d.name)
        if m_base:
            base_dirs[m_base.group(1)] = d
        elif m_tv:
            tv_dirs[m_tv.group(1)] = d
        else:
            other_dirs.append(d)

    # Validate XML well-formedness and LF even in size- or version-specific folders.
    for d in other_dirs:
        _, dir_issues = load_android_dir(d)
        issues.extend(dir_issues)

    # Check base values/ vs 14 values-<lang>/
    base_default_dir = res_dir / 'values'
    if not base_default_dir.is_dir():
        issues.append('android/values: missing default directory')
        return {'folders': len(all_values_dirs), 'base_locales': 0, 'tv_locales': 0, 'keys': 0, 'issues': issues}

    defaults_all, def_issues = load_android_dir(base_default_dir)
    issues.extend(def_issues)
    defaults_req, _ = load_android_dir(base_default_dir, require_translatable_only=True)
    for name, entry in defaults_all.items():
        for val in entry['values'].values():
            issues.extend(validate_android_text(f'android/values/{name}', val))

    for loc in ANDROID_LOCALES:
        if loc not in base_dirs:
            issues.append(f'android/values-{loc}: missing locale directory')
    for loc, d in sorted(base_dirs.items()):
        loaded, dir_issues = load_android_dir(d)
        issues.extend(dir_issues)
        for name in sorted(set(defaults_req) - set(loaded)):
            if cut:
                issues.append(f'android/{d.name}/{name}: missing translation')
            else:
                pending_missing += 1
        for name, entry in loaded.items():
            where = f'android/{d.name}/{name}'
            source = defaults_all.get(name)
            if source is None:
                if cut:
                    issues.append(f'{where}: stale key not in values/')
                else:
                    pending_stale += 1
                continue
            for item_key, val in entry['values'].items():
                issues.extend(validate_android_text(where, val))
                if not source['formatted']:
                    continue
                eng = source['values'].get('other') if source['type'] == 'plurals' else source['values'].get(item_key)
                if eng is None:
                    issues.append(f'{where}: item {item_key!r} not in values/')
                    continue
                if android_placeholders(eng) != android_placeholders(val):
                    issues.append(
                        f'{where}: placeholders {android_placeholders(val)} differ from {android_placeholders(eng)}'
                    )
                if name in tight_labels and not fits_tight_label(eng, val):
                    issues.append(f'{where}: "{val}" is too long for tight label "{eng}"')
                if (loc != 'de' and eng not in same_in_english
                        and android_same_normalize(val) == android_same_normalize(eng)
                        and android_is_long_prose(eng)):
                    issues.append(f'{where}: long prose left in English: {eng!r}')

    # Check values-television/ vs 14 values-<lang>-television/
    tv_default_dir = res_dir / 'values-television'
    if tv_default_dir.is_dir():
        tv_defaults, tv_def_issues = load_android_dir(tv_default_dir, require_translatable_only=True)
        issues.extend(tv_def_issues)
        for name, entry in tv_defaults.items():
            for val in entry['values'].values():
                issues.extend(validate_android_text(f'android/values-television/{name}', val))
        for loc in ANDROID_LOCALES:
            if loc not in tv_dirs:
                issues.append(f'android/values-{loc}-television: missing TV locale directory')
        for loc, d in sorted(tv_dirs.items()):
            loaded, dir_issues = load_android_dir(d)
            issues.extend(dir_issues)
            for name in sorted(set(tv_defaults) - set(loaded)):
                if cut:
                    issues.append(f'android/{d.name}/{name}: missing TV translation')
                else:
                    pending_missing += 1
            for name, entry in loaded.items():
                where = f'android/{d.name}/{name}'
                source = tv_defaults.get(name)
                if source is None:
                    if cut:
                        issues.append(f'{where}: stale key not in values-television/')
                    else:
                        pending_stale += 1
                    continue
                for item_key, val in entry['values'].items():
                    issues.extend(validate_android_text(where, val))
                    if not source['formatted']:
                        continue
                    eng = source['values'].get('other') if source['type'] == 'plurals' else source['values'].get(item_key)
                    if eng is not None and android_placeholders(eng) != android_placeholders(val):
                        issues.append(
                            f'{where}: placeholders {android_placeholders(val)} differ from {android_placeholders(eng)}'
                        )
                    if (eng is not None and loc != 'de' and eng not in same_in_english
                            and android_same_normalize(val) == android_same_normalize(eng)
                            and android_is_long_prose(eng)):
                        issues.append(f'{where}: long prose left in English: {eng!r}')

    return {
        'folders': len(all_values_dirs),
        'base_locales': len(base_dirs),
        'tv_locales': len(tv_dirs),
        'keys': len(defaults_req),
        'pending': pending_missing,
        'stale': pending_stale,
        'issues': issues,
    }


def check_console(root, cut=False):
    issues = []
    console_dir = root / CONSOLE_REL
    if not console_dir.is_dir():
        return {'locales': 0, 'keys': 0, 'issues': []}
    tables = {}
    for loc in CONSOLE_LOCALES:
        path = console_dir / f'{loc}.json'
        where = f'console/{loc}.json'
        if not path.is_file():
            issues.append(f'{where}: missing locale file')
            continue
        if not check_lf(path):
            issues.append(f'{where}: contains CRLF line endings')
        try:
            data = json.loads(path.read_text(encoding='utf-8'))
        except json.JSONDecodeError as exc:
            issues.append(f'{where}: invalid JSON ({exc})')
            continue
        if not isinstance(data, dict):
            issues.append(f'{where}: root must be a JSON object')
            continue
        tables[loc] = data
    all_keys = set().union(*(d.keys() for d in tables.values())) if tables else set()
    if cut and tables:
        for loc, data in sorted(tables.items()):
            missing = sorted(all_keys - set(data))
            if missing:
                issues.append(f'console/{loc}.json: missing {len(missing)} key(s) present in other locales (e.g. {missing[0]!r})')
    # At beta/release cut, console completeness MUST run rust/web/i18n/texts.mjs check --cut; fail loudly if unavailable.
    texts_mjs = root / 'rust/web/i18n/texts.mjs'
    if cut and texts_mjs.is_file():
        node = shutil.which('node')
        if not node:
            issues.append('console: cut mode requires node on PATH to run rust/web/i18n/texts.mjs check --cut')
        elif not (root / 'rust/web/node_modules').is_dir():
            issues.append('console: cut mode requires rust/web/node_modules (run `npm ci` in rust/web)')
        else:
            res = subprocess.run(
                [node, 'i18n/texts.mjs', 'check', '--cut'],
                cwd=root / 'rust/web',
                capture_output=True,
                text=True,
                encoding='utf-8',
                errors='replace',
            )
            if res.returncode != 0:
                lines = [l for l in (res.stdout + '\n' + res.stderr).splitlines() if l.strip()]
                issues.extend(f'console: {l}' for l in (lines[:40] or [f'texts.mjs exited {res.returncode}']))
    return {'locales': len(tables), 'keys': len(all_keys), 'issues': issues}


def _find_android_key_file(directory, key):
    pat = re.compile(rf'<(string|plurals|string-array)\b[^>]*\bname="{re.escape(key)}"')
    for path in sorted(directory.glob('*.xml')):
        text = path.read_text(encoding='utf-8')
        if pat.search(text):
            return path
    return None


def upsert_android_string_xml(text, key, escaped_value, formatted=True):
    """Surgically update or insert <string name="key">...</string> preserving XML comments."""
    pat = re.compile(
        rf'(<string\b[^>]*\bname="{re.escape(key)}"[^>]*>)(.*?)(</string>)',
        re.S,
    )
    m = pat.search(text)
    if m:
        updated = text[:m.start(2)] + escaped_value + text[m.end(2):]
    else:
        fmt_attr = '' if formatted else ' formatted="false"'
        line = f'    <string name="{key}"{fmt_attr}>{escaped_value}</string>\n'
        close = text.rfind('</resources>')
        if close == -1:
            raise ValueError('missing </resources> closing tag')
        prefix = text[:close]
        if prefix and not prefix.endswith('\n'):
            prefix += '\n'
        updated = prefix + line + text[close:]
    # Verify XML stays strictly well-formed
    ET.fromstring(updated)
    return updated


def rename_android_key_xml(text, old_key, new_key):
    if re.search(rf'<(?:string|plurals|string-array)\b[^>]*\bname="{re.escape(new_key)}"', text):
        raise ValueError(f'target key already exists: {new_key!r}')
    pat = re.compile(rf'(<(?:string|plurals|string-array)\b[^>]*\bname="){re.escape(old_key)}(")')
    updated, count = pat.subn(rf'\g<1>{new_key}\g<2>', text)
    if count:
        ET.fromstring(updated)
    return updated, count


def prune_android_keys_xml(text, keys):
    removed = []
    updated = text
    for key in keys:
        pat = re.compile(
            rf'^[ \t]*<(string|plurals|string-array)\b[^>]*\bname="{re.escape(key)}"[^>]*>.*?</\1>[ \t]*\r?\n?',
            re.S | re.M,
        )
        new_text, count = pat.subn('', updated)
        if count:
            updated = new_text
            removed.append(key)
    if removed:
        ET.fromstring(updated)
    return updated, removed


# ---- Cross-fill engine (Glossary + Desktop <-> Android + Host) ----

def _normalize_ph_signature(text, style):
    """Map placeholders to canonical {0}, {1}, ... slots so Desktop <-> Android can match."""
    if style == 'desktop':
        idx = 0
        def repl(m):
            nonlocal idx
            tok = m.group(0)
            if tok in ('{{', '}}'):
                return tok
            inner = tok[1:-1]
            if inner.isdigit():
                return f'<<PH:{int(inner)}>>'
            slot = idx
            idx += 1
            return f'<<PH:{slot}>>'
        norm = re.sub(r'\{\{|\}\}|\{\d*\}', repl, text)
        return norm, None
    # Android style
    slots = []
    idx = 0
    def repl_and(m):
        nonlocal idx
        tok = m.group(0)
        if tok == '%%':
            return '%%'
        if m.group(1):
            slot = int(m.group(1)[:-1]) - 1
        else:
            slot = idx
            idx += 1
        slots.append((slot, tok))
        return f'<<PH:{slot}>>'
    norm = ANDROID_PH_RE.sub(repl_and, text)
    return norm, slots


def _adapt_placeholders(translated, src_style, dst_style, dst_android_slots=None):
    """Convert placeholder tokens when cross-filling between Desktop and Android."""
    if src_style == dst_style:
        return translated
    if src_style == 'desktop' and dst_style == 'android':
        slots = dst_android_slots or []
        by_idx = {s: tok for s, tok in slots}
        if not by_idx:
            return translated
        idx = 0
        def repl(m):
            nonlocal idx
            tok = m.group(0)
            if tok in ('{{', '}}'):
                return tok[0]
            inner = tok[1:-1]
            slot = int(inner) if inner.isdigit() else idx
            if not inner.isdigit():
                idx += 1
            return by_idx.get(slot, tok)
        return re.sub(r'\{\{|\}\}|\{\d*\}', repl, translated)
    if src_style == 'android' and dst_style == 'desktop':
        phs = [m for m in ANDROID_PH_RE.finditer(translated) if m.group(0) != '%%']
        multi = len(phs) > 1
        idx = 0
        def repl_a(m):
            nonlocal idx
            tok = m.group(0)
            if tok == '%%':
                return '%'
            if m.group(1):
                slot = int(m.group(1)[:-1]) - 1
            else:
                slot = idx
                idx += 1
            return f'{{{slot}}}' if multi else '{}'
        return ANDROID_PH_RE.sub(repl_a, translated)
    return translated


def _apos_norm(text):
    return text.replace('\u2019', "'")


def build_cross_fill_index(root, glossary, spec):
    """Build lookup maps from glossary, existing Desktop/Android tables, and current batch."""
    # Exact English -> {canon_locale: plain_text}
    exact = {}
    # Typographic-apostrophe-folded English -> {canon_locale: plain_text}
    folded = {}
    # Normalized placeholder English -> list of (style, {canon_locale: text})
    norm_entries = []

    def add_source(en_text, tr_map, style):
        if not en_text or not tr_map:
            return
        bucket = exact.setdefault(en_text, {})
        fbucket = folded.setdefault(_apos_norm(en_text), {})
        for loc, val in tr_map.items():
            bucket.setdefault(loc, val)
            fbucket.setdefault(loc, val)
        norm_en, _ = _normalize_ph_signature(_apos_norm(en_text), style)
        if '<<PH:' in norm_en:
            norm_entries.append((norm_en, style, tr_map))

    # 1. Same-batch Desktop & Android entries (highest priority for cross-fill!)
    for item in spec.get('desktop') or []:
        en = item.get('key', '')
        try:
            tr = normalize_translations_map(item.get('translations'))
        except ValueError:
            continue
        add_source(en, tr, 'desktop')
    for sec in ('android', 'android_tv'):
        for item in spec.get(sec) or []:
            raw_xml = bool(item.get('raw_xml', False))
            en_raw = item.get('en', '')
            try:
                en = android_unescape(android_xml_text(android_escape_value(en_raw, raw_xml=raw_xml))) if en_raw else ''
                raw_tr = normalize_translations_map(item.get('translations'))
            except (ValueError, ET.ParseError):
                continue
            tr = {}
            for k, v in raw_tr.items():
                try:
                    tr[k] = android_unescape(android_xml_text(android_escape_value(v, raw_xml=raw_xml)))
                except ET.ParseError:
                    tr[k] = android_unescape(v)
            add_source(en, tr, 'android')

    # 2. Shared glossary entries
    for en, raw_tr in (glossary.get('entries') or {}).items():
        add_source(en, normalize_translations_map(raw_tr), 'desktop')

    # 3. Live Desktop tables in repo
    desk_dir = root / DESKTOP_REL
    if desk_dir.is_dir():
        desk_by_en = {}
        for lang in DESKTOP_LOCALES:
            canon = DESKTOP_TO_CANON[lang]
            path = desktop_table_path(root, lang)
            if not path.is_file():
                continue
            try:
                parsed = parse_jsonl_table(path.read_text(encoding='utf-8'))
            except ValueError:
                continue
            for row in parsed['entries']:
                desk_by_en.setdefault(row['en'], {})[canon] = row['tr']
        for en, tr in desk_by_en.items():
            add_source(en, tr, 'desktop')

    # 4. Live Android tables in repo
    res_dir = root / ANDROID_REL
    if (res_dir / 'values').is_dir():
        and_en, _ = load_android_dir(res_dir / 'values')
        and_by_lang = {}
        for loc in ANDROID_LOCALES:
            d = res_dir / f'values-{loc}'
            if d.is_dir():
                and_by_lang[ANDROID_TO_CANON[loc]], _ = load_android_dir(d)
        for key, entry in and_en.items():
            if entry['type'] != 'string':
                continue
            en_plain = android_unescape(entry['values'].get('', ''))
            tr = {}
            for canon, loaded in and_by_lang.items():
                if key in loaded and loaded[key]['type'] == 'string':
                    tr[canon] = android_unescape(loaded[key]['values'].get('', ''))
            if tr:
                add_source(en_plain, tr, 'android')

    return (exact, folded), norm_entries


def cross_fill_for(en_text, target_style, needed_locales, existing_map, exact_index, norm_entries):
    """Fill missing canonical locales from exact_index or placeholder-compatible norm_entries."""
    filled = dict(existing_map)
    cross_filled_count = 0
    exact, folded = exact_index

    # Exact plain match first, then typographic-apostrophe-folded match
    for cand in (exact.get(en_text) or {}, folded.get(_apos_norm(en_text)) or {}):
        for loc in needed_locales:
            if loc not in filled and loc in cand:
                filled[loc] = cand[loc]
                cross_filled_count += 1

    # Placeholder-normalized match across Desktop <-> Android if still missing
    still_missing = [loc for loc in needed_locales if loc not in filled]
    if still_missing:
        norm_en, dst_slots = _normalize_ph_signature(_apos_norm(en_text), target_style)
        if '<<PH:' in norm_en:
            for src_norm, src_style, src_map in norm_entries:
                if src_norm != norm_en:
                    continue
                for loc in list(still_missing):
                    if loc in src_map and loc not in filled:
                        filled[loc] = _adapt_placeholders(src_map[loc], src_style, target_style, dst_slots)
                        cross_filled_count += 1
                        still_missing.remove(loc)
                if not still_missing:
                    break
    return filled, cross_filled_count


# ---- Subcommands ----

def cmd_check(args):
    root = pathlib.Path(args.root).resolve()
    glossary = load_glossary(args.glossary)
    cut = bool(getattr(args, 'cut', False) or os.environ.get('RUBYLIGHT_I18N_CUT') == '1')
    surfaces = ('host', 'desktop', 'android', 'console') if args.surface == 'all' else (args.surface,)
    report = {}
    all_issues = []
    if 'host' in surfaces:
        report['host'] = check_host(root, glossary, strict_host=args.strict_host, cut=cut)
        all_issues.extend(report['host']['issues'])
    if 'desktop' in surfaces:
        report['desktop'] = check_desktop(root, cut=cut)
        all_issues.extend(report['desktop']['issues'])
    if 'android' in surfaces:
        report['android'] = check_android(root, cut=cut)
        all_issues.extend(report['android']['issues'])
    if 'console' in surfaces and (args.surface == 'console' or (root / CONSOLE_REL).is_dir()):
        report['console'] = check_console(root, cut=cut)
        all_issues.extend(report['console']['issues'])

    if args.json:
        print(json.dumps({'ok': not all_issues, 'cut': cut, 'surfaces': report}, indent=2, ensure_ascii=False))
    else:
        mode = ' [cut]' if cut else ''
        if 'host' in report:
            h = report['host']
            notes = []
            if h.get('legacy_baselined'):
                notes.append(f'{h["legacy_baselined"]} legacy baselined')
            if h.get('pending'):
                notes.append(f'{h["pending"]} pending')
            if h.get('stale'):
                notes.append(f'{h["stale"]} stale')
            suffix = f' ({", ".join(notes)})' if notes else ''
            print(f'host{mode}:    {h["locales"]} locales, {h["keys"]} keys, {len(h["issues"])} issue(s){suffix}')
        if 'desktop' in report:
            d = report['desktop']
            print(f'desktop{mode}: {d["locales"]} tables, {d["keys"]} keys, {len(d["issues"])} issue(s)')
        if 'android' in report:
            a = report['android']
            notes = []
            if a.get('pending'):
                notes.append(f'{a["pending"]} pending')
            if a.get('stale'):
                notes.append(f'{a["stale"]} stale')
            suffix = f' ({", ".join(notes)})' if notes else ''
            print(
                f'android{mode}: {a["folders"]} values* folders '
                f'({a["base_locales"]} base + {a["tv_locales"]} tv), '
                f'{a["keys"]} keys, {len(a["issues"])} issue(s){suffix}'
            )
        if 'console' in report:
            c = report['console']
            print(f'console{mode}: {c["locales"]} locales, {c["keys"]} keys, {len(c["issues"])} issue(s)')
        for issue in all_issues:
            print(f'  ERROR: {issue}')
    return 1 if all_issues else 0


def load_spec(spec_arg):
    if spec_arg == '-':
        raw = sys.stdin.read()
        return json.loads(raw)
    path = pathlib.Path(spec_arg)
    raw = path.read_text(encoding='utf-8')
    if path.suffix.lower() == '.toml':
        return tomllib.loads(raw)
    return json.loads(raw)


def cmd_apply(args):
    root = pathlib.Path(args.root).resolve()
    glossary = load_glossary(args.glossary)
    try:
        spec = load_spec(args.spec)
    except (OSError, ValueError, json.JSONDecodeError, tomllib.TOMLDecodeError) as exc:
        print(f'ERROR: failed to load spec: {exc}', file=sys.stderr)
        return 1
    if not isinstance(spec, dict):
        print('ERROR: spec root must be a JSON/TOML object', file=sys.stderr)
        return 1
    exact_index, norm_entries = (({}, {}), []) if args.no_cross_fill else build_cross_fill_index(root, glossary, spec)

    errors = []
    planned_writes = {}  # pathlib.Path -> new_text
    stats = {'host': 0, 'desktop': 0, 'android': 0, 'android_tv': 0, 'cross_filled': 0}
    glossary_updates = {}

    # 1. Host JSON entries
    host_items = spec.get('host') or []
    if host_items:
        host_dir = root / HOST_REL
        locales = HOST_LOCALES
        host_docs = {}
        for loc in locales:
            p = host_dir / f'{loc}.json'
            if not p.is_file():
                errors.append(f'host/{loc}.json: missing target file')
                continue
            host_docs[loc] = json.loads(p.read_text(encoding='utf-8'))

        for item in host_items:
            key = item.get('key', '').strip()
            if not key:
                errors.append('host: entry missing non-empty "key"')
                continue
            try:
                tr_map = normalize_translations_map(item.get('translations'))
            except ValueError as exc:
                errors.append(f'host/{key}: {exc}')
                continue
            en_val = item.get('en', tr_map.get('en', ''))
            if not en_val or not en_val.strip():
                errors.append(f'host/{key}: missing English text ("en")')
                continue
            tr_map['en'] = en_val
            needed = [loc for loc in locales if loc != 'en']
            if not args.no_cross_fill:
                tr_map, cf = cross_fill_for(en_val, 'desktop', needed, tr_map, exact_index, norm_entries)
                stats['cross_filled'] += cf
                # Regional English variants fall back to en when unspecified
                for eng_var in ('en_GB', 'en_US'):
                    if eng_var in needed and eng_var not in tr_map:
                        tr_map[eng_var] = en_val
                        stats['cross_filled'] += 1
            missing = [loc for loc in locales if loc not in tr_map]
            if missing:
                errors.append(f'host/{key}: missing translations for {", ".join(missing)}')
                continue
            en_ph = sorted(HOST_PH_RE.findall(en_val))
            item_ok = True
            for loc in locales:
                val = tr_map[loc]
                if not val.strip():
                    errors.append(f'host/{key}/{loc}: empty translation')
                    item_ok = False
                    continue
                if sorted(HOST_PH_RE.findall(val)) != en_ph:
                    errors.append(f'host/{key}/{loc}: placeholder mismatch vs en')
                    item_ok = False
                    continue
                if loc in host_docs:
                    try:
                        set_nested(host_docs[loc], key, val)
                    except ValueError as exc:
                        errors.append(f'host/{loc}.json/{key}: {exc}')
                        item_ok = False
            if item_ok:
                stats['host'] += 1
                glossary_updates.setdefault(en_val, {}).update({k: v for k, v in tr_map.items() if k != 'en'})

        if not errors:
            for loc, doc in host_docs.items():
                planned_writes[host_dir / f'{loc}.json'] = json.dumps(doc, indent=2, ensure_ascii=False) + '\n'

    # 2. Desktop Rust table entries
    desk_items = spec.get('desktop') or []
    if desk_items:
        same_in_english = load_same_in_english(root)
        per_lang_updates = {lang: [] for lang in DESKTOP_LOCALES}
        needed_canon = [DESKTOP_TO_CANON[lang] for lang in DESKTOP_LOCALES]

        for item in desk_items:
            en_key = item.get('key', '')
            if not en_key or not en_key.strip():
                errors.append('desktop: entry missing non-empty "key"')
                continue
            try:
                tr_map = normalize_translations_map(item.get('translations'))
            except ValueError as exc:
                errors.append(f'desktop/{en_key!r}: {exc}')
                continue
            if not args.no_cross_fill:
                tr_map, cf = cross_fill_for(en_key, 'desktop', needed_canon, tr_map, exact_index, norm_entries)
                stats['cross_filled'] += cf
            missing = [CANON_TO_DESKTOP[c] for c in needed_canon if c not in tr_map]
            if missing:
                errors.append(f'desktop/{en_key!r}: missing translations for {", ".join(missing)}')
                continue
            item_ok = True
            for lang in DESKTOP_LOCALES:
                val = tr_map[DESKTOP_TO_CANON[lang]]
                pair_errs = validate_desktop_pair(lang, en_key, val, same_in_english)
                if pair_errs:
                    errors.extend(pair_errs)
                    item_ok = False
                else:
                    per_lang_updates[lang].append((en_key, val))
            if item_ok:
                stats['desktop'] += 1
                glossary_updates.setdefault(en_key, {}).update({c: tr_map[c] for c in needed_canon})

        if not errors:
            for lang, updates in per_lang_updates.items():
                table_path = desktop_table_path(root, lang)
                if not table_path.is_file():
                    errors.append(f'desktop/{lang}.jsonl: missing table file')
                    continue
                try:
                    planned_writes[table_path] = apply_desktop_edit(table_path.read_text(encoding='utf-8'), updates)
                except ValueError as exc:
                    errors.append(f'desktop/{lang}.jsonl: {exc}')

    # 3. Android XML entries (base + optional android_tv)
    tight_labels = load_tight_labels(root)
    needed_and_canon = [ANDROID_TO_CANON[loc] for loc in ANDROID_LOCALES]
    for sec, tv_suffix in (('android', ''), ('android_tv', '-television')):
        and_items = spec.get(sec) or []
        if not and_items:
            continue
        res_dir = root / ANDROID_REL
        default_dir = res_dir / ('values-television' if tv_suffix else 'values')
        # Keep in-memory XML buffer per path so multiple entries in one file compose cleanly
        xml_buffers = {}

        def read_xml_buf(path):
            if path in xml_buffers:
                return xml_buffers[path]
            if path.is_file():
                xml_buffers[path] = path.read_text(encoding='utf-8')
            else:
                xml_buffers[path] = '<?xml version="1.0" encoding="utf-8"?>\n<resources>\n</resources>\n'
            return xml_buffers[path]

        for item in and_items:
            key = item.get('key', '').strip()
            if not key:
                errors.append(f'{sec}: entry missing non-empty "key"')
                continue
            en_raw = item.get('en', '')
            if not en_raw or not en_raw.strip():
                errors.append(f'{sec}/{key}: missing English text ("en")')
                continue
            filename = item.get('file', 'strings.xml')
            raw_xml = bool(item.get('raw_xml', False))
            formatted = bool(item.get('formatted', True))
            en_escaped = android_escape_value(en_raw, raw_xml=raw_xml)
            try:
                en_xml_text = android_xml_text(en_escaped)
            except ET.ParseError as exc:
                errors.append(f'{sec}/values/{key}: invalid XML ({exc})')
                continue
            en_errs = validate_android_text(f'{sec}/values/{key}', en_xml_text)
            if en_errs:
                errors.extend(en_errs)
                continue
            en_plain = android_unescape(en_xml_text)

            try:
                tr_map = normalize_translations_map(item.get('translations'))
            except ValueError as exc:
                errors.append(f'{sec}/{key}: {exc}')
                continue
            if not args.no_cross_fill:
                tr_map, cf = cross_fill_for(en_plain, 'android', needed_and_canon, tr_map, exact_index, norm_entries)
                stats['cross_filled'] += cf
            missing = [CANON_TO_ANDROID[c] for c in needed_and_canon if c not in tr_map]
            if missing:
                errors.append(f'{sec}/{key}: missing translations for {", ".join(missing)}')
                continue

            item_errs = []
            en_ph = android_placeholders(en_xml_text) if formatted else []
            escaped_by_loc = {}
            plain_by_canon = {}
            for loc in ANDROID_LOCALES:
                canon = ANDROID_TO_CANON[loc]
                val_esc = android_escape_value(tr_map[canon], raw_xml=raw_xml)
                where = f'{sec}/values-{loc}{tv_suffix}/{key}'
                if not val_esc.strip():
                    item_errs.append(f'{where}: empty translation')
                    continue
                try:
                    val_xml_text = android_xml_text(val_esc)
                except ET.ParseError as exc:
                    item_errs.append(f'{where}: invalid XML ({exc})')
                    continue
                loc_errs = validate_android_text(where, val_xml_text)
                if loc_errs:
                    item_errs.extend(loc_errs)
                    continue
                if formatted and android_placeholders(val_xml_text) != en_ph:
                    item_errs.append(
                        f'{where}: placeholders {android_placeholders(val_xml_text)} differ from {en_ph}'
                    )
                if key in tight_labels and not fits_tight_label(en_xml_text, val_xml_text):
                    item_errs.append(f'{where}: "{val_xml_text}" exceeds tight label width for "{en_xml_text}"')
                escaped_by_loc[loc] = val_esc
                plain_by_canon[canon] = android_unescape(val_xml_text)

            if item_errs:
                errors.extend(item_errs)
                continue

            # Update default XML
            def_target = _find_android_key_file(default_dir, key) or (default_dir / filename)
            xml_buffers[def_target] = upsert_android_string_xml(
                read_xml_buf(def_target), key, en_escaped, formatted=formatted
            )
            # Update all 14 translated XMLs
            for loc, val_esc in escaped_by_loc.items():
                loc_dir = res_dir / f'values-{loc}{tv_suffix}'
                target = _find_android_key_file(loc_dir, key) or (loc_dir / filename)
                xml_buffers[target] = upsert_android_string_xml(
                    read_xml_buf(target), key, val_esc, formatted=formatted
                )
            stats[sec] += 1
            glossary_updates.setdefault(en_plain, {}).update(plain_by_canon)

        if not errors:
            planned_writes.update(xml_buffers)

    if errors:
        for err in errors:
            print(f'ERROR: {err}', file=sys.stderr)
        return 1

    if not args.dry_run:
        for path, content in sorted(planned_writes.items()):
            write_lf(path, content)
        if args.update_glossary and glossary_updates:
            entries = glossary.setdefault('entries', {})
            for en_text, trs in glossary_updates.items():
                entries.setdefault(en_text, {}).update(trs)
                entries[en_text] = dict(sorted(entries[en_text].items()))
            glossary['entries'] = dict(sorted(entries.items()))
            save_glossary(glossary, args.glossary)

    mode = '[dry-run] ' if args.dry_run else ''
    print(
        f'{mode}applied: host={stats["host"]}, desktop={stats["desktop"]}, '
        f'android={stats["android"]}, android_tv={stats["android_tv"]}, '
        f'cross_filled={stats["cross_filled"]}, files={len(planned_writes)}'
    )
    return 0


def cmd_rename(args):
    root = pathlib.Path(args.root).resolve()
    surface, old_key, new_key = args.surface, args.old_key, args.new_key
    if old_key == new_key:
        print('ERROR: old_key and new_key are identical', file=sys.stderr)
        return 1
    planned = {}

    if surface == 'host':
        host_dir = root / HOST_REL
        en_path = host_dir / 'en.json'
        en_doc = json.loads(en_path.read_text(encoding='utf-8'))
        _, exists = get_nested(en_doc, old_key)
        if not exists:
            print(f'ERROR: host/en.json does not contain {old_key!r}', file=sys.stderr)
            return 1
        for p in sorted(host_dir.glob('*.json')):
            doc = json.loads(p.read_text(encoding='utf-8'))
            val, found = get_nested(doc, old_key)
            if not found:
                continue
            _, collision = get_nested(doc, new_key)
            if collision:
                print(f'ERROR: host/{p.name} already contains {new_key!r}', file=sys.stderr)
                return 1
            delete_nested(doc, old_key)
            try:
                set_nested(doc, new_key, val)
            except ValueError as exc:
                print(f'ERROR: host/{p.name}: {exc}', file=sys.stderr)
                return 1
            planned[p] = json.dumps(doc, indent=2, ensure_ascii=False) + '\n'

    elif surface == 'desktop':
        for lang in DESKTOP_LOCALES:
            p = desktop_table_path(root, lang)
            if not p.is_file():
                continue
            text = p.read_text(encoding='utf-8')
            try:
                planned[p] = rename_desktop_key(text, old_key, new_key)
            except KeyError:
                print(f'ERROR: desktop/{lang}.jsonl: {old_key!r} not found', file=sys.stderr)
                return 1
            except ValueError as exc:
                print(f'ERROR: desktop/{lang}.jsonl: {exc}', file=sys.stderr)
                return 1

    elif surface in ('android', 'android-tv'):
        res_dir = root / ANDROID_REL
        groups = [True] if surface == 'android-tv' else [False, True]
        dirs = []
        for tv in groups:
            dirs.append(res_dir / ('values-television' if tv else 'values'))
            dirs += [res_dir / (f'values-{loc}-television' if tv else f'values-{loc}') for loc in ANDROID_LOCALES]
        total = 0
        for d in dirs:
            if not d.is_dir():
                continue
            for p in sorted(d.glob('*.xml')):
                try:
                    updated, count = rename_android_key_xml(p.read_text(encoding='utf-8'), old_key, new_key)
                except ValueError as exc:
                    print(f'ERROR: android/{d.name}/{p.name}: {exc}', file=sys.stderr)
                    return 1
                if count:
                    planned[p] = updated
                    total += count
        if not total:
            print(f'ERROR: {surface}: key {old_key!r} not found', file=sys.stderr)
            return 1

    if not args.dry_run:
        for p, text in sorted(planned.items()):
            write_lf(p, text)
    mode = '[dry-run] ' if args.dry_run else ''
    print(f'{mode}renamed {surface}: {old_key!r} -> {new_key!r} ({len(planned)} files)')
    return 0


def cmd_prune(args):
    root = pathlib.Path(args.root).resolve()
    surface = args.surface
    keys = list(args.keys)
    if not keys and not args.stale:
        print('ERROR: provide one or more KEY arguments or --stale', file=sys.stderr)
        return 1
    planned = {}
    removed_total = 0

    if surface == 'host':
        host_dir = root / HOST_REL
        en_doc = json.loads((host_dir / 'en.json').read_text(encoding='utf-8'))
        en_keys = set(flatten_json(en_doc))
        for p in sorted(host_dir.glob('*.json')):
            doc = json.loads(p.read_text(encoding='utf-8'))
            targets = sorted(set(flatten_json(doc)) - en_keys) if (args.stale and p.stem != 'en') else keys
            changed = False
            for k in targets:
                if delete_nested(doc, k):
                    changed = True
                    removed_total += 1
            if changed:
                planned[p] = json.dumps(doc, indent=2, ensure_ascii=False) + '\n'

    elif surface == 'desktop':
        if args.stale and not keys:
            print('ERROR: desktop prune requires explicit KEY arguments', file=sys.stderr)
            return 1
        for lang in DESKTOP_LOCALES:
            p = desktop_table_path(root, lang)
            if not p.is_file():
                continue
            updated, removed = prune_desktop_keys(p.read_text(encoding='utf-8'), keys)
            if removed:
                planned[p] = updated
                removed_total += len(removed)

    elif surface in ('android', 'android-tv'):
        res_dir = root / ANDROID_REL
        groups = [True] if surface == 'android-tv' else [False, True]
        for tv in groups:
            def_dir = res_dir / ('values-television' if tv else 'values')
            if not def_dir.is_dir():
                continue
            def_entries, _ = load_android_dir(def_dir)
            dirs = [] if args.stale else [def_dir]
            dirs += [res_dir / (f'values-{loc}-television' if tv else f'values-{loc}') for loc in ANDROID_LOCALES]
            for d in dirs:
                if not d.is_dir():
                    continue
                if args.stale:
                    loaded, _ = load_android_dir(d)
                    targets = sorted(set(loaded) - set(def_entries))
                else:
                    targets = keys
                if not targets:
                    continue
                for p in sorted(d.glob('*.xml')):
                    updated, removed = prune_android_keys_xml(p.read_text(encoding='utf-8'), targets)
                    if removed:
                        planned[p] = updated
                        removed_total += len(removed)

    if not args.dry_run:
        for p, text in sorted(planned.items()):
            write_lf(p, text)
    mode = '[dry-run] ' if args.dry_run else ''
    print(f'{mode}pruned {surface}: {removed_total} entry(ies) across {len(planned)} file(s)')
    return 0


# ---- Beta-cut pending audit, branch folder/converter, pack applier, merge driver ----

_XML_ELEM_BLOCK_RE = re.compile(
    r'([ \t]*<(string|plurals|string-array)\b[^>]*\bname="([^"]+)"[^>]*>.*?</\2>)',
    re.S,
)


def _extract_xml_blocks(text):
    """Return {name: exact_element_block} for string/plurals/string-array elements."""
    out = {}
    for m in _XML_ELEM_BLOCK_RE.finditer(text):
        out[m.group(3)] = m.group(1)
    return out


def _upsert_xml_block(text, name, block):
    """Replace an existing <string|plurals|string-array name="name"> block or append before </resources>."""
    pat = re.compile(
        rf'[ \t]*<(string|plurals|string-array)\b[^>]*\bname="{re.escape(name)}"[^>]*>.*?</\1>',
        re.S,
    )
    if pat.search(text):
        return pat.sub(lambda _m: block, text, count=1)
    close_idx = text.rfind('</resources>')
    if close_idx == -1:
        raise ValueError(f'missing </resources> while inserting {name!r}')
    prefix = text[:close_idx]
    if prefix and not prefix.endswith('\n'):
        prefix += '\n'
    return f'{prefix}{block}\n{text[close_idx:]}'


def _write_console_locale(path, data):
    """Write console locale JSON in one-entry-per-line format matching rust/web/i18n/locale.mjs."""
    items = list(data.items())
    lines = ['{']
    for idx, (k, v) in enumerate(items):
        comma = ',' if idx + 1 < len(items) else ''
        lines.append(f'{json.dumps(k, ensure_ascii=False)}: {json.dumps(v, ensure_ascii=False)}{comma}')
    lines.append('}')
    write_lf(path, '\n'.join(lines) + '\n')


def _git_show_optional(root, ref, rel_path):
    res = subprocess.run(
        ['git', '-C', str(root), 'show', f'{ref}:{rel_path}'],
        capture_output=True,
    )
    if res.returncode != 0:
        return None
    return res.stdout.decode('utf-8', errors='replace')


def _classify_non_english_locale_path(rel_path):
    """Return (surface, locale_code, filename) for non-English locale paths, else None."""
    p = rel_path.replace('\\', '/')
    console_prefix = f'{CONSOLE_REL.as_posix()}/'
    if p.startswith(console_prefix) and p.endswith('.json'):
        loc = pathlib.PurePosixPath(p).stem
        if loc in CONSOLE_LOCALES:
            return ('console', loc, pathlib.PurePosixPath(p).name)
    desk_prefix = f'{DESKTOP_REL.as_posix()}/'
    if p.startswith(desk_prefix) and p.endswith('.jsonl'):
        loc = pathlib.PurePosixPath(p).stem
        if loc in DESKTOP_LOCALES:
            return ('desktop', loc, pathlib.PurePosixPath(p).name)
    and_prefix = f'{ANDROID_REL.as_posix()}/'
    if p.startswith(and_prefix) and p.endswith('.xml'):
        parts = p[len(and_prefix):].split('/')
        if len(parts) == 2:
            folder, fname = parts
            m_base = ANDROID_BASE_DIR_RE.match(folder)
            if m_base and m_base.group(1) in ANDROID_LOCALES:
                return ('android', m_base.group(1), fname)
            m_tv = ANDROID_TV_DIR_RE.match(folder)
            if m_tv and m_tv.group(1) in ANDROID_LOCALES:
                return ('android_tv', m_tv.group(1), fname)
    host_prefix = f'{HOST_REL.as_posix()}/'
    if p.startswith(host_prefix) and p.endswith('.json'):
        loc = pathlib.PurePosixPath(p).stem
        if loc in HOST_LOCALES and loc != 'en':
            return ('host', loc, pathlib.PurePosixPath(p).name)
    return None


def cmd_pending(args):
    """List untranslated English keys across surfaces for the beta-cut translation job."""
    root = pathlib.Path(args.root).resolve()
    glossary = load_glossary(args.glossary)
    surfaces = ('host', 'desktop', 'android', 'console') if args.surface == 'all' else (args.surface,)
    pending = {'host': {}, 'desktop': {}, 'android': {}, 'android_tv': {}, 'console': {}}

    if 'host' in surfaces and (root / HOST_REL / 'en.json').is_file():
        en_flat = flatten_json(json.loads((root / HOST_REL / 'en.json').read_text(encoding='utf-8')))
        for loc in HOST_LOCALES:
            if loc == 'en':
                continue
            p = root / HOST_REL / f'{loc}.json'
            if not p.is_file():
                continue
            flat = flatten_json(json.loads(p.read_text(encoding='utf-8')))
            allowed = host_legacy_allowed(glossary, loc)
            for key in sorted(set(en_flat) - set(flat) - allowed):
                pending['host'].setdefault(key, []).append(loc)

    if 'desktop' in surfaces and (root / DESKTOP_REL).is_dir():
        marked, _ = _scan_desktop_sources(root)
        if marked:
            for lang in DESKTOP_LOCALES:
                p = root / DESKTOP_REL / f'{lang}.jsonl'
                if not p.is_file():
                    continue
                have = desktop_keys(p.read_text(encoding='utf-8'))
                for key in sorted(set(marked) - have):
                    pending['desktop'].setdefault(key, []).append(lang)

    if 'android' in surfaces and (root / ANDROID_REL / 'values').is_dir():
        for sec, default_name, suffix in (('android', 'values', ''), ('android_tv', 'values-television', '-television')):
            def_dir = root / ANDROID_REL / default_name
            if not def_dir.is_dir():
                continue
            req, _ = load_android_dir(def_dir, require_translatable_only=True)
            for loc in ANDROID_LOCALES:
                ldir = root / ANDROID_REL / f'values-{loc}{suffix}'
                if not ldir.is_dir():
                    continue
                have, _ = load_android_dir(ldir)
                for name in sorted(set(req) - set(have)):
                    pending[sec].setdefault(name, []).append(loc)

    if 'console' in surfaces and (root / 'rust/web/i18n/texts.mjs').is_file():
        node = shutil.which('node')
        if not node:
            print('ERROR: console pending check requires node on PATH', file=sys.stderr)
            return 1
        if not (root / 'rust/web/node_modules').is_dir():
            print('ERROR: console pending check requires rust/web/node_modules (run `npm ci` in rust/web)', file=sys.stderr)
            return 1
        res = subprocess.run(
            [node, 'i18n/texts.mjs', 'missing'],
            cwd=root / 'rust/web',
            capture_output=True,
            text=True,
            encoding='utf-8',
            errors='replace',
        )
        if res.returncode != 0:
            err_msg = (res.stderr or res.stdout or f'texts.mjs exited {res.returncode}').strip()
            print(f'ERROR: console pending check failed: {err_msg}', file=sys.stderr)
            return 1
        for line in res.stdout.splitlines():
            m = re.match(r'^([\w-]+):\s+(\d+)\s+in English', line.strip())
            if m and int(m.group(2)) > 0:
                pending['console'][m.group(1)] = int(m.group(2))

    if args.out:
        write_lf(pathlib.Path(args.out), json.dumps(pending, indent=2, ensure_ascii=False) + '\n')
    if args.json:
        print(json.dumps(pending, indent=2, ensure_ascii=False))
    else:
        print(
            f'pending: host={len(pending["host"])}, desktop={len(pending["desktop"])}, '
            f'android={len(pending["android"])}, android_tv={len(pending["android_tv"])}, '
            f'console_langs={len(pending["console"])}'
        )
    return 0


def fold_branch_translations(root, branch, base=None):
    """Extract non-English locale additions/modifications on `base..branch` into a portable pack."""
    if not base:
        base = subprocess.check_output(
            ['git', '-C', str(root), 'merge-base', 'HEAD', branch],
            text=True,
        ).strip()
    diff_out = subprocess.check_output(
        ['git', '-C', str(root), 'diff', '--name-status', f'{base}..{branch}'],
        text=True,
    )
    pack = {
        'schema_version': 1,
        'branch': branch,
        'base': base,
        'console': {},
        'desktop': {},
        'android': {},
        'android_tv': {},
        'host': {},
    }
    touched = []
    for line in diff_out.splitlines():
        if not line.strip():
            continue
        parts = line.split('\t')
        status = parts[0]
        rel_path = parts[-1]
        info = _classify_non_english_locale_path(rel_path)
        if info is None:
            continue
        surface, loc, fname = info
        touched.append((status, rel_path))
        old_raw = _git_show_optional(root, base, rel_path)
        new_raw = _git_show_optional(root, branch, rel_path)
        if new_raw is None:
            continue

        if surface == 'console':
            old_map = json.loads(old_raw) if old_raw else {}
            new_map = json.loads(new_raw)
            for key, val in new_map.items():
                if old_map.get(key) != val:
                    pack['console'].setdefault(key, {})[loc] = val
        elif surface == 'desktop':
            old_map = {r['en']: r['tr'] for r in parse_jsonl_table(old_raw)['entries']} if old_raw else {}
            new_map = {r['en']: r['tr'] for r in parse_jsonl_table(new_raw)['entries']}
            for key, val in new_map.items():
                if old_map.get(key) != val:
                    pack['desktop'].setdefault(key, {})[loc] = val
        elif surface in ('android', 'android_tv'):
            old_blocks = _extract_xml_blocks(old_raw) if old_raw else {}
            new_blocks = _extract_xml_blocks(new_raw)
            for name, block in new_blocks.items():
                if old_blocks.get(name) != block:
                    entry = pack[surface].setdefault(name, {'file': fname, 'locales': {}})
                    entry['locales'][loc] = block
        elif surface == 'host':
            old_flat = flatten_json(json.loads(old_raw)) if old_raw else {}
            new_flat = flatten_json(json.loads(new_raw))
            for key, val in new_flat.items():
                if old_flat.get(key) != val:
                    pack['host'].setdefault(key, {})[loc] = val

    # Deterministic ordering for clean diffs and reproducibility.
    for sec in ('console', 'desktop', 'host'):
        pack[sec] = {k: dict(sorted(v.items())) for k, v in sorted(pack[sec].items())}
    for sec in ('android', 'android_tv'):
        pack[sec] = {
            k: {'file': v['file'], 'locales': dict(sorted(v['locales'].items()))}
            for k, v in sorted(pack[sec].items())
        }
    return pack, touched


def cmd_fold(args):
    root = pathlib.Path(args.root).resolve()
    pack, touched = fold_branch_translations(root, args.branch, base=args.base)
    out_text = json.dumps(pack, indent=2, ensure_ascii=False) + '\n'
    if args.out:
        write_lf(pathlib.Path(args.out), out_text)
    if args.apply_to_worktree and touched:
        to_checkout = [rel for status, rel in touched if not status.startswith('A')]
        to_remove = [rel for status, rel in touched if status.startswith('A')]
        if to_checkout:
            subprocess.run(
                ['git', '-C', str(root), 'checkout', pack['base'], '--', *to_checkout],
                check=True,
            )
        if to_remove:
            subprocess.run(
                ['git', '-C', str(root), 'rm', '-qf', '--ignore-unmatch', '--', *to_remove],
                check=True,
            )
            for rel in to_remove:
                target = root / rel
                if target.exists():
                    target.unlink()
    counts = {k: len(pack[k]) for k in ('console', 'desktop', 'android', 'android_tv', 'host')}
    print(
        f'folded {pack["branch"]} (base {pack["base"][:10]}): '
        f'files={len(touched)}, console={counts["console"]}, desktop={counts["desktop"]}, '
        f'android={counts["android"]}, android_tv={counts["android_tv"]}, host={counts["host"]}'
    )
    return 0


def cmd_apply_pack(args):
    root = pathlib.Path(args.root).resolve()
    console_updates = {}
    desktop_updates = {}
    android_updates = {'android': {}, 'android_tv': {}}
    host_updates = {}

    for pack_path in args.packs:
        pack = json.loads(pathlib.Path(pack_path).read_text(encoding='utf-8'))
        for key, locs in (pack.get('console') or {}).items():
            for loc, val in locs.items():
                console_updates.setdefault(loc, {})[key] = val
        for key, locs in (pack.get('desktop') or {}).items():
            for loc, val in locs.items():
                desktop_updates.setdefault(loc, []).append((key, val))
        for sec in ('android', 'android_tv'):
            for name, info in (pack.get(sec) or {}).items():
                fname = info.get('file', 'strings.xml')
                for loc, block in (info.get('locales') or {}).items():
                    android_updates[sec].setdefault(loc, []).append((name, fname, block))
        for key, locs in (pack.get('host') or {}).items():
            for loc, val in locs.items():
                host_updates.setdefault(loc, {})[key] = val

    touched_files = 0
    stats = {'console': 0, 'desktop': 0, 'android': 0, 'android_tv': 0, 'host': 0}

    for loc, updates in sorted(console_updates.items()):
        path = root / CONSOLE_REL / f'{loc}.json'
        data = json.loads(path.read_text(encoding='utf-8')) if path.is_file() else {}
        data.update(updates)
        stats['console'] += len(updates)
        touched_files += 1
        if not args.dry_run:
            _write_console_locale(path, data)

    for loc, updates in sorted(desktop_updates.items()):
        path = desktop_table_path(root, loc)
        raw = path.read_text(encoding='utf-8') if path.is_file() else ''
        updated = apply_desktop_edit(raw, updates)
        stats['desktop'] += len(updates)
        touched_files += 1
        if not args.dry_run:
            write_lf(path, updated)

    for sec, suffix in (('android', ''), ('android_tv', '-television')):
        for loc, items in sorted(android_updates[sec].items()):
            loc_dir = root / ANDROID_REL / f'values-{loc}{suffix}'
            buffers = {}
            for name, fname, block in items:
                target = (_find_android_key_file(loc_dir, name) if loc_dir.is_dir() else None) or (loc_dir / fname)
                if target not in buffers:
                    if target.is_file():
                        buffers[target] = target.read_text(encoding='utf-8')
                    else:
                        needs_tools = any('tools:' in b for _, fn, b in items if fn == fname)
                        ns = ' xmlns:tools="http://schemas.android.com/tools"' if needs_tools else ''
                        buffers[target] = f'<?xml version="1.0" encoding="utf-8"?>\n<resources{ns}>\n</resources>\n'
                buffers[target] = _upsert_xml_block(buffers[target], name, block)
                stats[sec] += 1
            touched_files += len(buffers)
            if not args.dry_run:
                for target, content in sorted(buffers.items()):
                    write_lf(target, content)

    for loc, updates in sorted(host_updates.items()):
        path = root / HOST_REL / f'{loc}.json'
        doc = json.loads(path.read_text(encoding='utf-8')) if path.is_file() else {}
        for key, val in updates.items():
            set_nested(doc, key, val)
            stats['host'] += 1
        touched_files += 1
        if not args.dry_run:
            write_lf(path, json.dumps(doc, indent=2, ensure_ascii=False) + '\n')

    mode = '[dry-run] ' if args.dry_run else ''
    print(
        f'{mode}applied pack(s): files={touched_files}, console={stats["console"]}, '
        f'desktop={stats["desktop"]}, android={stats["android"]}, '
        f'android_tv={stats["android_tv"]}, host={stats["host"]}'
    )
    return 0


def cmd_install_merge_driver(args):
    root = pathlib.Path(args.root).resolve()
    python = pathlib.Path(sys.executable).as_posix()
    script = 'tools/i18n_merge.py'
    driver = (
        f'PY="{python}"; command -v "$PY" >/dev/null 2>&1 || PY=python3; '
        f'if test -f {script} && command -v "$PY" >/dev/null 2>&1; then "$PY" {script} %O %A %B %P; '
        'else git merge-file -L ours -L base -L theirs %A %O %B; fi'
    )
    for key, value in (
        ('merge.rubylight-i18n.name', 'Rubylight key-level translation merge driver'),
        ('merge.rubylight-i18n.driver', driver),
    ):
        subprocess.run(['git', '-C', str(root), 'config', key, value], check=True)
    print('merge driver rubylight-i18n registered for this clone and its worktrees')
    return 0


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--root', default=str(ROOT), help='repository root directory')
    parser.add_argument('--glossary', default=str(DEFAULT_GLOSSARY), help='path to i18n_glossary.json')
    sub = parser.add_subparsers(dest='command', required=True)

    p_check = sub.add_parser('check', help='verify placeholders, escaping, and structure (plus completeness with --cut)')
    p_check.add_argument('--surface', choices=('all', 'host', 'desktop', 'android', 'console'), default='all')
    p_check.add_argument('--cut', action='store_true', help='enforce 100%% locale completeness and zero stale keys (beta/release cut)')
    p_check.add_argument('--strict-host', action='store_true', help='fail on legacy baselined host missing keys too')
    p_check.add_argument('--json', action='store_true', help='emit machine-readable JSON report')
    p_check.set_defaults(func=cmd_check)

    p_pending = sub.add_parser('pending', help='list untranslated English keys across surfaces for a beta cut')
    p_pending.add_argument('--surface', choices=('all', 'host', 'desktop', 'android', 'console'), default='all')
    p_pending.add_argument('--json', action='store_true')
    p_pending.add_argument('--out', help='write pending report JSON to file')
    p_pending.set_defaults(func=cmd_pending)

    p_fold = sub.add_parser('fold', help='extract non-English locale edits from a branch into a pack (converter for old branches)')
    p_fold.add_argument('--branch', required=True, help='git ref of the branch to convert')
    p_fold.add_argument('--base', help='base commit (default: git merge-base HEAD <branch>)')
    p_fold.add_argument('--out', help='output pack JSON path')
    p_fold.add_argument('--apply-to-worktree', action='store_true', help='revert non-English locale edits in current worktree to base')
    p_fold.set_defaults(func=cmd_fold)

    p_pack = sub.add_parser('apply-pack', help='apply one or more translation packs produced by fold or beta-cut job')
    p_pack.add_argument('packs', nargs='+', help='pack JSON file(s)')
    p_pack.add_argument('--dry-run', action='store_true')
    p_pack.set_defaults(func=cmd_apply_pack)

    p_md = sub.add_parser('install-merge-driver', help='register tools/i18n_merge.py as merge.rubylight-i18n in git config')
    p_md.set_defaults(func=cmd_install_merge_driver)

    p_apply = sub.add_parser('apply', help='apply a batch JSON/TOML translation spec with automatic cross-fill')
    p_apply.add_argument('spec', help='path to batch JSON/TOML file, or - for stdin')
    p_apply.add_argument('--dry-run', action='store_true', help='validate and print plan without writing files')
    p_apply.add_argument('--no-cross-fill', action='store_true', help='disable automatic glossary and Desktop<->Android cross-fill')
    p_apply.add_argument('--update-glossary', action='store_true', help='persist newly applied translations into glossary')
    p_apply.set_defaults(func=cmd_apply)

    p_rename = sub.add_parser('rename', help='rename a key across all locale files of a surface')
    p_rename.add_argument('surface', choices=('host', 'desktop', 'android', 'android-tv'))
    p_rename.add_argument('old_key')
    p_rename.add_argument('new_key')
    p_rename.add_argument('--dry-run', action='store_true')
    p_rename.set_defaults(func=cmd_rename)

    p_prune = sub.add_parser('prune', help='remove keys (or stale orphan keys) across all locale files of a surface')
    p_prune.add_argument('surface', choices=('host', 'desktop', 'android', 'android-tv'))
    p_prune.add_argument('keys', nargs='*')
    p_prune.add_argument('--stale', action='store_true', help='prune stale keys absent from canonical English source')
    p_prune.add_argument('--dry-run', action='store_true')
    p_prune.set_defaults(func=cmd_prune)
    return parser


def main(argv=None):
    if hasattr(sys.stdout, 'reconfigure'):
        sys.stdout.reconfigure(encoding='utf-8', errors='replace')
    if hasattr(sys.stderr, 'reconfigure'):
        sys.stderr.reconfigure(encoding='utf-8', errors='replace')
    args = build_parser().parse_args(argv)
    return args.func(args)


if __name__ == '__main__':
    sys.exit(main())
