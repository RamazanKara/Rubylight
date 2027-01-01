"""Use only pinned sources. Keep compiled SDKs and extracted Go modules out of the cache."""
import hashlib
import os
from pathlib import Path
import tarfile

SOURCE_SHA256 = 'f9ae41528ef30cef8c228902c9fbf371f2e9664e13ab61756fcac011080fac74'


def prepare(downloads, temp, env):
    # Go treats the restored files as an untrusted module proxy. It checks
    # downloaded modules against the checkout's go.sum in a fresh module cache.
    proxy = (downloads / 'go/cache/download').resolve().as_uri()
    print(f'GOPROXY={proxy},https://proxy.golang.org,direct', file=env)
    archive = downloads / 'sources.tar.gz'
    if hashlib.sha256(archive.read_bytes()).hexdigest() != SOURCE_SHA256:
        raise ValueError('Wrong network source archive')
    with tarfile.open(archive, 'r:gz') as bundle:
        for member in bundle:
            if member.name.startswith('network-sdk-sources/libzt/upstream/'):
                bundle.extract(member, temp, filter='data')
        # A newer checkout can have advanced libzt since the pinned archive.
        # The builder checks this revision and fetches normally on a mismatch.
        manifest = bundle.extractfile('network-sdk-sources/libzt/build.py').read().decode()
    source = temp / 'network-sdk-sources/libzt/upstream'
    if not (source / 'REVISIONS').stat().st_size:
        raise ValueError('Incomplete network source archive')
    revision = next(line.split('"')[1] for line in manifest.splitlines() if line.startswith('REVISION = "'))
    print(f'RUBYLIGHT_CI_LIBZT={source}', file=env)
    print(f'RUBYLIGHT_CI_LIBZT_REVISION={revision}', file=env)


def main():
    # A default-branch Linux package can later be promoted. It seeds the
    # source cache but always uses its ordinary build environment.
    seed = os.environ['GITHUB_JOB'] == 'linux-package' and os.environ['GITHUB_REF'] == 'refs/heads/main'
    output = os.devnull if seed else os.environ['GITHUB_ENV']
    with open(output, 'a', encoding='utf-8') as env:
        prepare(Path('.network-inputs'), Path(os.environ['RUNNER_TEMP']), env)


if __name__ == '__main__':
    main()
