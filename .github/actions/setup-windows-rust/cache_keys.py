"""Cache keys of rust-windows.yml, written as step outputs. Run from the repository root.

    cache_keys.py rust              key=      profiles, patches and toolchain; not the version, so bumps keep it
    cache_keys.py shaders           key=      HLSL sources, build_shaders.rs, fixed.rs and d3dcompiler_47.dll's metadata
    cache_keys.py shaders-complete  complete= whether the shader cache holds every entry of build_shaders.rs and fixed.rs
"""
import hashlib, json, os, re, sys, tomllib
from pathlib import Path

SHADER_BUILD = Path('rust/windows/abi/build_shaders.rs')
SHADER_KINDS = Path('rust/windows/abi/src/shaders/fixed.rs')
SHADER_SOURCES = (
    Path('rust/windows/abi/src/shaders/color.hlsl'),
    Path('rust/windows/abi/src/shaders/rtx_video.hlsl'),
    SHADER_BUILD,
    SHADER_KINDS,
)


def rust_key():
    cargo = tomllib.loads(Path('Cargo.toml').read_text(encoding='utf-8'))
    toolchain = tomllib.loads(Path('rust-toolchain.toml').read_text(encoding='utf-8'))
    parts = {'profile': cargo.get('profile', {}), 'patch': cargo.get('patch', {}), 'toolchain': toolchain}
    return hashlib.sha256(json.dumps(parts, sort_keys=True).encode('utf-8')).hexdigest()[:16]


def shader_key():
    digest = hashlib.sha256()
    for path in SHADER_SOURCES:
        data = path.read_bytes()
        digest.update(path.as_posix().encode() + b'\0' + str(len(data)).encode() + b':' + data)
    dll = Path(os.environ.get('SystemRoot') or r'C:\Windows') / 'System32' / 'd3dcompiler_47.dll'
    stat = dll.stat() if dll.is_file() else None
    digest.update(f'{stat.st_size}:{stat.st_mtime_ns}'.encode() if stat else b'unavailable')
    return digest.hexdigest()[:16]


def shader_entries():
    """File names build_shaders.rs caches: its ENTRIES, RTX_VIDEO_ENTRIES with their prefix, and fixed.rs's two a line."""
    source = SHADER_BUILD.read_text(encoding='utf-8')
    names = set()
    for table, prefix in (('ENTRIES', ''), ('RTX_VIDEO_ENTRIES', 'rtx_video_')):
        match = re.search(rf'^const {table}: \[\(&str, &str\); (\d+)\] = \[(.*?)^\];', source, re.M | re.S)
        entries = re.findall(r'^\s*\("(\w+)", "\w+"\),', match[2], re.M) if match else []
        if not match or len(entries) != int(match[1]):
            raise SystemExit(f'{SHADER_BUILD}: cannot read {table}')
        names.update(f'{prefix}{entry}.dxbc' for entry in entries)
    kinds = re.search(r'= fixed!\[(.*?)^\];', SHADER_KINDS.read_text(encoding='utf-8'), re.M | re.S)
    lines = [line for line in kinds[1].splitlines() if line.strip()] if kinds else []
    kinds = [re.fullmatch(r'\s*"(\w+)": \d \d \d,', line) for line in lines]
    if not kinds or not all(kinds):
        raise SystemExit(f'{SHADER_KINDS}: cannot read ALL')
    names.update(f'yuv420_{kind[1]}{size}_cs.dxbc' for kind in kinds for size in ('', '_scaled'))
    return names


def shaders_complete(directory):
    # Every blob is published by a rename, so one that is there is whole.
    present = {path.name for path in Path(directory).glob('*/*.dxbc') if path.stat().st_size}
    return shader_entries() <= present


def main(argv):
    if argv == ['rust']:
        line = f'key={rust_key()}'
    elif argv == ['shaders']:
        line = f'key={shader_key()}'
    elif argv == ['shaders-complete']:
        cache = Path(os.environ['LOCALAPPDATA']) / 'ButterpolloRust' / 'shader-cache'
        line = f'complete={str(shaders_complete(cache)).lower()}'
    else:
        raise SystemExit(__doc__)
    print(line)
    if output := os.environ.get('GITHUB_OUTPUT'):
        with open(output, 'a', encoding='utf-8', newline='\n') as file:
            file.write(line + '\n')


if __name__ == '__main__':
    main(sys.argv[1:])
