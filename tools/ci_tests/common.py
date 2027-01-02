import contextlib, hashlib, http.server, io, json, os, pathlib, re, shlex, shutil, subprocess, sys, tempfile, threading, tomllib, unittest, zipfile
from unittest import mock

import yaml

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import ci  # noqa: E402
import release_nightjar  # noqa: E402

CACHE_KEYS = '.github/actions/setup-windows-rust/cache_keys.py'
PUSH = {'github.event_name': 'push', 'github.ref': 'refs/heads/main', 'github.run_id': '77'}



def cache_key(kind, cwd, env):
    """The step output a workflow gets from cache_keys.py, run in cwd."""
    with tempfile.TemporaryDirectory() as td:
        output = pathlib.Path(td) / 'output'
        subprocess.run([sys.executable, str(ci.ROOT / CACHE_KEYS), kind], cwd=cwd,
                       env={**env, 'GITHUB_OUTPUT': str(output)}, capture_output=True, text=True, check=True)
        match = re.fullmatch(r'key=([0-9a-f]{16})\n', output.read_text(encoding='utf-8'))
    assert match, f'{kind}: no 16-digit key'
    return match[1]


def _git(cwd, *args):
    env = dict(os.environ, GIT_AUTHOR_NAME='t', GIT_AUTHOR_EMAIL='t@t',
               GIT_COMMITTER_NAME='t', GIT_COMMITTER_EMAIL='t@t',
               GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1')
    out = subprocess.run(['git', '-C', str(cwd), *args], env=env, capture_output=True, text=True)
    if out.returncode:
        raise AssertionError(f'git {args}: {out.stderr}')
    return out.stdout.strip()


def _expression(text, values):
    """What GitHub makes of an `if` or `${{ }}` expression, as far as the workflows here use them."""
    text = text.strip()
    if text.startswith('${{') and text.endswith('}}') and text.count('${{') == 1:
        text = text[3:-2]

    def python(token):
        string, operator, name = token.groups()
        if string:
            return repr(string[1:-1].replace("''", "'"))
        if operator:
            return {'&&': ' and ', '||': ' or ', '!': ' not '}[operator]
        if name in ('true', 'false'):
            return name.title()
        if re.match(r'\s*\(', token.string[token.end():]):
            return {'format': '_format', 'contains': '_contains', 'startsWith': '_starts'}.get(name, name)
        return f'_value({name!r})'

    source = re.sub(r"('(?:[^']|'')*')|(&&|\|\||!(?!=))|([A-Za-z_][\w.-]*)", python, ' '.join(text.split()))
    return eval(source, {'__builtins__': {}, '_value': lambda name: values.get(name, ''),  # noqa: S307
                         '_format': lambda pattern, *a: pattern.format(*a),
                         '_contains': lambda where, what: str(what) in str(where),
                         '_starts': lambda where, what: str(where).startswith(what),
                         'cancelled': lambda: False, 'always': lambda: True})


def _filled(text, values):
    return re.sub(r'\$\{\{.*?\}\}', lambda m: str(_expression(m[0], values)), str(text), flags=re.S)

