"""Nightjar's beta, vX.Y.Z-beta.N: the app's side of beta.yml. beta.py has the host's side, and picks the commit of
main and the number both share.

  python rust/release/nightjar_beta.py --clone <folder> --commit <sha of main> --tag <tag> [--rehearse]

It finds nightjar's commit with the same files as client/ has there. The mirror brings a commit over once Nightjar's checks
passed (nightjar-mirror.yml): if it didn't yet, the newest one below it that nightjar has is taken, and the run's summary
says which. None from before Nightjar's last beta. On top of it, outside any branch, it tags one commit that only sets the version and adds the
release text. The tag starts nightjar's release.yml, which builds, signs and publishes it like any release, and clears it
away if that fails. There is none while a release is under way or when the app didn't change since its last beta. Before the
tag it deletes what the new beta makes superfluous: betas older than the newest full release, of the newer ones all but the
newest seven, betas that were never published, and the release candidates (8.3.1-rc.N).

`folder` is a clone of nightjar with its whole history. Without --rehearse, which only prints the text, the token in GH_TOKEN
must be allowed to write there.
"""
import argparse, os, pathlib, re, sys
import beta
from beta import NIGHTJAR, Refused, git, key, newest
sys.path.append(str(beta.ROOT / 'tools'))
import nightjar_notes

PAGE = f'https://github.com/{NIGHTJAR}'
# What the app is made of: all but texts, store pages and what only runs on GitHub.
APP = ['.', *(f':(exclude){path}' for path in ('*.md', 'docs', 'fastlane', 'store-assets', '.github', 'LICENSE.txt'))]
GRADLE, NOTES = 'app/build.gradle', 'RELEASE_NOTES.md'
VERSION_NAME = re.compile(r'(?m)^(\s*versionName ")([^"]*)(")$')


def bullets(text, path):
    """A fragment as beta.news reads it: no topic, and the lines of its bullets."""
    return '', [f'- {bullet}' for section in nightjar_notes.parse(text, path).values() for bullet in section]


def under_way(clone, commit, full):
    """The version nightjar's main already bears without a release."""
    return beta.unreleased(VERSION_NAME.search(git('show', f'{commit}:{GRADLE}', tree=clone))[2], full)


def notes(tag, commit, previous, full, lines, told):
    version, files = tag[1:], f'{PAGE}/releases/download/{tag}'
    desktop = f'{files}/nightjar-desktop-{version}'
    downloads = (
        f'**[Download for Android]({files}/nightjar-{version}.apk)** · [Windows]({desktop}-windows-x86_64-setup.exe) '
        f'([ARM]({desktop}-windows-arm64-setup.exe)) · [Debian and Ubuntu]({desktop}-linux-x86_64.deb) · '
        f'[Fedora and openSUSE]({desktop}-linux-x86_64.rpm) · [AppImage]({desktop}-x86_64.AppImage) · '
        f'[LG TV]({files}/com.butterpollo.nightjar_{version}_arm.ipk)')
    return beta.page('Nightjar', PAGE, downloads, 'Settings → App → Beta releases', 'turn off **Beta releases** and install',
                     tag, commit, previous, full, lines, told)


def mirrored(clone, commit):
    """nightjar's commit with the files client/ has in this commit of Rubylight, or in the newest one below it that has one:
    both commits. The mirror brings a commit over once Nightjar's checks passed, which takes longer than the host's."""
    there = {}
    for line in git('log', '--format=%T %H', 'origin/main', tree=clone).splitlines():
        there.setdefault(*line.split())  # The newest of several.
    for sha in git('rev-list', '--first-parent', '--max-count=500', commit).splitlines():
        if made := there.get(git('rev-parse', f'{sha}:client')):
            return sha, made
    raise Refused(f'nightjar has none of the newest 500 commits up to {commit}: does nightjar-mirror.yml still run?')


def say(text):
    """In the log, and in the summary of the workflow's run."""
    print(f'::notice::{text}')
    if file := os.environ.get('GITHUB_STEP_SUMMARY'):
        with open(file, 'a', encoding='utf-8') as out:
            out.write(f'{text}\n\n')


def outdated(clone, app, tags):
    """The betas a full release replaced, those beyond the newest seven, those that were never published and have a newer one, and the
    candidates a beta contains."""
    full, last = newest(app, beta=False), newest(app, beta=True)
    published = {made['tag'] for made in app if not made['draft']}
    surplus = sorted((made['tag'] for made in app if made['bot'] and made['tag'] in published and key(made['tag']) and '-' in made['tag']),
                     key=key)[:-beta.KEEP]
    for tag in sorted({made['tag'] for made in app} | set(tags)):
        if key(tag) and '-' in tag and (key(tag) < key(full) or tag in surplus or tag not in published and last and key(tag) < key(last)):
            yield tag
        # As a beta, a candidate was one commit beside main.
        elif beta.CANDIDATE.fullmatch(tag) and last and beta.contains(last, f'{tag}^', clone):
            yield tag


def make(clone, main, tag, rehearse):
    def none(why):
        say(f'No beta of Nightjar today: {why}')

    app, version = beta.releases(NIGHTJAR), tag[1:]
    full, last = newest(app, beta=False), newest(app, beta=True)
    if not full or not key(tag) or '-' not in tag or key(tag) <= key(full):
        raise Refused(f'{tag} is no beta newer than the full release {full}')
    source, commit = mirrored(clone, main)
    if source != main:
        say(f"nightjar doesn't have {main} yet, or Nightjar's checks failed there. The newest one it has is {source}, there {commit}")
    # Its own release.yml makes the beta. An older one clears nothing away and asks nothing before the login.
    if not git('ls-tree', commit, '--', 'scripts/beta_ready.py', tree=clone):
        return none(f"nightjar's {commit} is older than the daily beta itself, and the mirror hasn't brought a newer one yet")
    if bears := under_way(clone, commit, full):
        return none(f'the release of {bears} is under way')
    previous = last if last and key(last) > key(full) else full
    # None either if nightjar only has one from before the last beta.
    if not (lines := beta.changes(previous, commit, APP, clone)):
        return none(f"the app didn't change since {previous}")
    tags = beta.app_tags('v')
    if tag in tags:
        raise Refused(f'{tag} is there already: start a new beta instead of running this one again')
    text = notes(tag, commit, previous, full, lines, beta.news(previous, commit, 'notes.d', bullets, clone))
    print(text)
    if rehearse:
        return
    for old in outdated(clone, app, tags):
        if beta.delete(old, [made for made in app if made['tag'] == old], old in tags, NIGHTJAR):
            print(f'deleted {old}')
    git('checkout', '--quiet', '--detach', commit, tree=clone)
    gradle, texts = clone / GRADLE, clone / NOTES
    gradle.write_text(VERSION_NAME.sub(rf'\g<1>{version}\g<3>', gradle.read_text(encoding='utf-8'), count=1), encoding='utf-8', newline='\n')
    before, heading, after = texts.read_text(encoding='utf-8').partition('\n## New in ')
    texts.write_text(f'{before}\n## New in {version}\n\n{text}{heading}{after}', encoding='utf-8', newline='\n')
    git('commit', '--quiet', '-m', f'Nightjar {version}: only the version and its text, on top of {commit[:10]}', '--', GRADLE, NOTES, tree=clone)
    git('-c', 'credential.helper=!gh auth git-credential', 'push', '--quiet', 'origin', f'HEAD:refs/tags/{tag}', tree=clone)
    say(f'{PAGE}/actions/workflows/release.yml builds and publishes {tag} from {commit}, {len(lines)} changes since {previous}')


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--clone', type=pathlib.Path, required=True)
    parser.add_argument('--commit', required=True)
    parser.add_argument('--tag', required=True)
    parser.add_argument('--rehearse', action='store_true')
    args = parser.parse_args(arguments)
    try:
        make(args.clone, args.commit, args.tag, args.rehearse)
    except Refused as reason:
        print(f'::error::{reason}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
