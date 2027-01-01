"""Use fixed paths for Windows network tests while the caller owns the client build slot.

Windows Firewall remembers decisions by executable path. Cargo changes the names
in deps when build inputs change. Ask nextest which binaries it built, copy only
these network tests beside their originals and run the complete list. No rule
changes, shared installation or per-test wrapper process are needed. A new
slot or profile may need a first decision. This applies to dev.py check and
ordinary dev.py cargo nextest runs. Plain cargo test (including the fallback
without nextest) and custom build or runner options still go straight to Cargo.
"""
import contextlib, json, os, pathlib, re, shutil, stat, subprocess, sys, tempfile

from build_lock import wait_child


NETWORK_TESTS = {
    'nightjar-core': 'nightjar_core',
    'nightjar-engine': 'nightjar_engine',
    'nightjar-gamestream': 'nightjar_gamestream',
    'nightjar-core::session_loopback': 'session_loopback',
    'rubylight-traverse': 'rubylight_traverse',
}
BUILD_VALUES = {'--target-dir', '--build-jobs', '--test', '-p', '--package', '-F', '--features'}
RUN_VALUES = {'-E', '--filterset', '--test-threads', '-j'}
SHARED_VALUES = {'--profile', '-P', '--config-file', '--manifest-path'}


def commands(argv):
    """Split ordinary client checks into a build and a run. Leave custom commands alone."""
    if argv[1:3] != ['nextest', 'run']:
        return None
    build = [argv[0], 'nextest', 'list', '--list-type', 'binaries-only', '--message-format', 'json']
    run = []
    packages = []
    args = iter(argv[3:])
    for word in args:
        arg, sep, value = word.partition('=')
        if arg == '--':
            run.extend([arg, *args])
            break
        elif arg in ('--locked', '--workspace', '--lib', '--tests', '--all-features', '--no-default-features'):
            build.append(word)
        elif arg in ('--no-fail-fast', '--fail-fast', '--no-capture', '--nocapture'):
            run.append(word)
        elif arg in BUILD_VALUES or arg in SHARED_VALUES or arg in RUN_VALUES:
            if not sep:
                value = next(args, None)
            if not value or value.startswith('-'):
                return None
            if arg in ('-p', '--package'):
                packages.append(value.split('@')[0])
            if arg not in RUN_VALUES:
                build.extend([arg, value])
            if arg not in BUILD_VALUES:
                run.extend([arg, value])
        else:
            return None
    if packages and not any(p in NETWORK_TESTS for p in packages):
        return None
    return build, run


def remove_copy(path, original):
    try:
        if os.path.samestat(path.lstat(), original):
            path.unlink()
    except FileNotFoundError:
        pass


def check_path(path, *, before_build=False):
    for item in (*reversed(path.parents), path):
        try:
            state = item.lstat()
        except FileNotFoundError:
            if before_build:  # Cargo creates a cold target.
                return
            raise
        if stat.S_ISLNK(state.st_mode) or getattr(state, 'st_file_attributes', 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT:
            raise OSError(f'Linked path in the test slot: {item}')


def preflight(target):
    """Check both Cargo layouts before claiming the slot or building in it."""
    def check_build(base):
        for folder in ('deps', '.fingerprint', 'build'):
            check_path(base / 'debug' / folder, before_build=True)

    target = pathlib.Path(target).absolute()
    check_build(target)
    for triple in target.glob('*-windows-*'):
        if triple.is_dir():
            check_build(triple)


@contextlib.contextmanager
def staged(metadata, target):
    """Reserve each name exclusively. Never overwrite another run or a Cargo output."""
    target = pathlib.Path(target).absolute()
    if pathlib.Path(metadata['rust-build-meta']['target-directory']) != target:
        raise ValueError('The test build is outside the leased slot. Pass --target-dir before the cargo separator.')
    check_path(target)
    names = []
    with contextlib.ExitStack() as cleanup:
        for key, name in NETWORK_TESTS.items():
            record = metadata['rust-binaries'].get(key)
            if record is None:
                continue
            src = pathlib.Path(record['binary-path'])
            deps = src.parent
            # An implicit Cargo target adds a triple before debug/deps.
            base = deps.parent.parent
            if (deps.name != 'deps' or deps.parent.name != 'debug'
                    or not (base == target or (base.parent == target and re.fullmatch(r'[\w.-]+-windows-[\w.-]+', base.name)))
                    or record['binary-name'] != name
                    or not re.fullmatch(name + r'-[0-9a-f]{16}\.exe', src.name)):
                raise ValueError(f'Unexpected path for {key} in the test list')
            check_path(src)
            dst = deps / f'{name}-local-test.exe'
            try:
                handle = dst.open('xb')
            except FileExistsError as exc:
                raise OSError(f'{dst} is occupied. Check for an interrupted test and move the stale file aside.') from exc
            with handle as copy:
                cleanup.callback(remove_copy, dst, os.fstat(copy.fileno()))
                with src.open('rb') as binary:
                    shutil.copyfileobj(binary, copy)
            record['binary-path'] = str(dst)
            names.append(dst.name)
        yield names


def run_tests(pair, cwd, env, target, log=None):
    """Both phases run in the same leased slot, including on failure or Ctrl+C."""
    build, run = pair
    target = pathlib.Path(target).absolute()
    for index, word in enumerate(build):
        if word == '--target-dir' and pathlib.Path(cwd) / build[index + 1] != target:
            raise OSError('Pass --target-dir before the cargo separator to lease that folder.')
    preflight(target)
    with tempfile.TemporaryDirectory() as folder:
        path = pathlib.Path(folder) / 'tests.json'
        with path.open('wb') as out:
            status = wait_child(subprocess.Popen(build, cwd=cwd, env=env, stdout=out, stderr=log))
        if status:
            return status
        try:
            data = json.loads(path.read_bytes())
            with staged(data, target) as names:
                if names:
                    print('Windows test paths:', ', '.join(names), file=log or sys.stderr, flush=True)
                path.write_text(json.dumps(data), encoding='utf-8')
                command = [build[0], 'nextest', 'run', '--binaries-metadata', str(path), *run]
                return wait_child(subprocess.Popen(command, cwd=cwd, env=env, stdout=log, stderr=log))
        except (KeyError, ValueError, OSError) as exc:
            raise OSError(f'Cannot stage the Windows network tests: {exc}') from exc
