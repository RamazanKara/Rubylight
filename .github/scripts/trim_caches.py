"""Drop caches nothing needs any more, before GitHub drops ones that something does.

GitHub keeps 10 GB of this repository's caches and removes what was read longest ago. Every change of a lock
file saves 5 GB of compiled dependencies beside the ones they replace, and that pushed out small caches (shaders,
media libraries, SDKs) that take 3 to 10 minutes to build again. So trim-caches.yml deletes by itself:

- on main, a large cache once a newer one of the same kind exists: every job restores the newest by its prefix;
- a branch's large cache once main has a newer one of the same kind;
- everything a deleted branch or a closed pull request left;
- when still over budget, the least recently used large Cargo caches first.

usage: trim_caches.py [--dry-run]     needs gh, GITHUB_REPOSITORY and a token with actions: write
"""
import json, os, re, subprocess, sys

# Below this a cache costs next to no room, and an older branch may still ask for exactly that key.
LARGE = 50 * 1024 * 1024
# Leave headroom for several jobs finishing together. GitHub measures the
# repository limit in bytes, including caches created by other workflows.
BUDGET = 8_500_000_000
MAIN = 'refs/heads/main'


def kind(key):
    """A cache key without its hashes: what is left names the job, the system and the versions."""
    return re.sub(r'(?<![0-9A-Za-z])[0-9a-f]{8,64}(?![0-9A-Za-z])', '*', key)


def superfluous(caches, refs):
    """(cache, why) for each cache that can go. `refs` holds the refs that still exist."""
    newest = {}
    for cache in caches:
        if cache['ref'] == MAIN:
            best = newest.get(kind(cache['key']))
            if best is None or cache['created_at'] > best['created_at']:
                newest[kind(cache['key'])] = cache
    found = []
    for cache in caches:
        best = newest.get(kind(cache['key']))
        # Tags count towards the limit, but leave their caches to GitHub.
        if cache['ref'].startswith('refs/tags/'):
            continue
        if cache['ref'] != MAIN and cache['ref'] not in refs:
            found.append((cache, f"{cache['ref']} is gone"))
        elif cache['size_in_bytes'] >= LARGE and best and best['created_at'] > cache['created_at']:
            found.append((cache, 'main has a newer one'))
    removed = {cache['id'] for cache, _ in found}
    kept = [cache for cache in caches if cache['id'] not in removed]
    total = sum(cache['size_in_bytes'] for cache in kept)
    cargo = [cache for cache in kept if cache['key'].startswith('v0-rust-') and cache['size_in_bytes'] >= LARGE
             and not cache['ref'].startswith('refs/tags/')]
    for cache in sorted(cargo, key=lambda c: c.get('last_accessed_at') or c['created_at']):
        if total <= BUDGET:
            break
        found.append((cache, 'least recently used Cargo cache over budget'))
        total -= cache['size_in_bytes']
    return found


def api(path, *args):
    """Every page of a GitHub API answer, one JSON value per line."""
    out = subprocess.run(['gh', 'api', f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}", *args],
                         check=True, capture_output=True, text=True, encoding='utf-8').stdout
    return [json.loads(line) for line in out.splitlines() if line.strip()]


def existing_refs():
    refs = set(api('git/matching-refs/heads/', '--paginate', '--jq', '.[].ref | tojson'))
    if MAIN not in refs:
        raise SystemExit('The list of branches has no main: deleting nothing')
    numbers = api('pulls?state=open&per_page=100', '--paginate', '--jq', '.[].number')
    return refs | {f'refs/pull/{number}/merge' for number in numbers}


def main(argv):
    if argv not in ([], ['--dry-run']):
        raise SystemExit(__doc__)
    caches = api('actions/caches?per_page=100', '--paginate', '--jq', '.actions_caches[] | tojson')
    left = sum(cache['size_in_bytes'] for cache in caches)
    for cache, why in superfluous(caches, existing_refs()):
        print(f"{cache['size_in_bytes'] / 2**20:6.0f} MB  {cache['key'][:120]}  ({why})")
        if not argv:
            try:
                api(f"actions/caches/{int(cache['id'])}", '--method', 'DELETE', '--silent')
            except subprocess.CalledProcessError as error:
                # GitHub may have dropped it first.
                print(f'  not deleted: {error.stderr.strip()[:200]}')
                continue
        left -= cache['size_in_bytes']
    print(f'{left / 10**9:.1f} GB of caches left')
    if left > BUDGET:
        print('::warning::Caches still exceed the 8.5 GB budget')


if __name__ == '__main__':
    main(sys.argv[1:])
