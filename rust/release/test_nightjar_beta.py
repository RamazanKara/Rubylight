import contextlib, io, os, pathlib, re, subprocess, sys, tempfile, unittest
from unittest.mock import patch
import yaml
import beta, nightjar_beta
from test_beta import release

sys.path.append(str(beta.ROOT / 'client/scripts'))
import extract_release_notes

GRADLE = 'android {{\n    defaultConfig {{\n        versionCode 467\n        versionName "{}"\n    }}\n}}\n'
NOTES = '# Nightjar release notes\n\nHow they are made.\n\n## New in 9.8.0\n\nOut.\n'


class Nightjar(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        base = pathlib.Path(folder.name)
        self.work, self.origin = base / 'work', base / 'origin.git'
        subprocess.run(['git', 'init', '-q', '-b', 'main', str(self.work)], check=True)
        for setting in ('user.name=t', 'user.email=t@example.org', 'core.autocrlf=false', 'commit.gpgsign=false', 'tag.gpgsign=false'):
            self.git('config', *setting.split('=', 1))
        subprocess.run(['git', 'init', '-q', '--bare', '-b', 'main', str(self.origin)], check=True)
        self.git('remote', 'add', 'origin', str(self.origin))
        self.app, self.refused = [release('v9.8.0')], ()
        self.commit('release(9.8.0): out', {'app/build.gradle': GRADLE.format('9.8.0'), 'RELEASE_NOTES.md': NOTES,
                                              'scripts/beta_ready.py': ''})
        self.tag('v9.8.0')

    def git(self, *arguments, folder=None):
        return subprocess.run(['git', *arguments], cwd=folder or self.work, check=True, capture_output=True, text=True, encoding='utf-8').stdout.strip()

    def commit(self, subject, files):
        for name, text in files.items():
            (self.work / name).parent.mkdir(parents=True, exist_ok=True)
            (self.work / name).write_text(text, encoding='utf-8', newline='\n')
        self.git('add', '-A')
        self.git('commit', '-qm', subject)
        self.git('push', '-q', 'origin', 'main')
        return self.git('rev-parse', 'HEAD')

    def tag(self, name):
        self.git('tag', name)
        self.git('push', '-q', 'origin', name)

    def tags(self):
        return self.git('tag', '--list', folder=self.origin).splitlines()

    def call(self, version, *more, code=0, main='main'):
        """What it says for this commit of main, whose client/ the test's nightjar has as its own files."""
        self.sent = []
        clone = pathlib.Path(tempfile.mkdtemp(dir=self.work.parent))
        self.git('clone', '-q', '--no-checkout', str(self.origin), str(clone))

        def git(*arguments, tree=None, **options):
            if tree:
                return beta.git(*arguments, tree=tree, **options)
            return self.git(*[argument.replace(':client', '^{tree}') for argument in arguments])
        summary = clone / 'summary.md'
        summary.write_text('', encoding='utf-8')
        with (patch.dict(os.environ, GITHUB_STEP_SUMMARY=str(summary)),
              patch.object(beta, 'releases', lambda repository: self.app if repository == beta.NIGHTJAR else self.fail(repository)),
              patch.object(beta, 'app_tags', lambda start: [tag for tag in self.tags() if tag.startswith(start)]),
              patch.object(beta, 'send', self.send),
              patch.object(nightjar_beta, 'git', git),
              contextlib.redirect_stdout(io.StringIO()) as said, contextlib.redirect_stderr(said)):
            self.assertEqual(nightjar_beta.main(['--clone', str(clone), '--commit', self.git('rev-parse', main), '--tag', f'v{version}', *more]),
                             code, said.getvalue())
        self.summary = summary.read_text(encoding='utf-8')
        return said.getvalue()

    def send(self, method, path, body=None, repository=None):
        self.sent.append((method, repository, path))
        if path in self.refused:
            raise beta.Refused('Repository rule violations found')

    def test_a_beta_only_sets_the_version_and_its_text(self):
        main = self.commit('fix(nightjar): the picture fits again', {'app/src/App.java': 'x', 'notes.d/fit.md':
                           '## en\n- **The picture fits.** Also on a tablet. Thanks to **Ada** (@ada, #7).\n## desktop\n- **Windows** too.\n- Keys work. Thanks to **Bob** (@bob, #8).\n'})
        named = '9.8.1-beta.3'
        # A rehearsal shows the text and writes nothing.
        text = self.call(named, '--rehearse')
        self.assertEqual((self.sent, self.tags()), ([], ['v9.8.0']))
        self.assertIn(f'releases/download/v{named}/nightjar-{named}.apk', text)
        self.assertIn('**Settings → App → Beta releases**', text)
        self.assertIn('### Thank you!\n\n- **The picture fits.** Thanks to **Ada** (@ada, #7).', text)
        self.assertIn('### New since 9.8.0\n\n- **The picture fits.** Also on a tablet.\n- **Windows** too.\n- Keys work. Thanks to **Bob** (@bob, #8).\n', text)
        self.assertIn('- The picture fits again\n', text)

        self.call(named)
        self.assertEqual(self.sent, [])
        self.assertEqual(self.tags(), ['v9.8.0', f'v{named}'])
        show = lambda name: self.git('show', f'v{named}:{name}', folder=self.origin)
        self.assertEqual(self.git('rev-parse', f'v{named}^', folder=self.origin), main)
        self.assertEqual(self.git('diff', '--name-only', main, f'v{named}', folder=self.origin).splitlines(), ['RELEASE_NOTES.md', 'app/build.gradle'])
        self.assertEqual(show('app/build.gradle') + '\n', GRADLE.format(named))
        # release.yml takes the release's text from there. Nothing in it ends the section early.
        self.assertEqual(extract_release_notes.extract_section(show('RELEASE_NOTES.md'), named), text.strip())
        self.assertEqual(extract_release_notes.extract_section(show('RELEASE_NOTES.md'), '9.8.0'), 'Out.')
        self.assertEqual(self.git('rev-parse', 'main', folder=self.origin), main)
        # Another try with the same number is refused, not pushed over it.
        self.assertIn('is there already', self.call(named, code=1))

    def test_it_is_made_from_the_commit_the_hosts_beta_has(self):
        main = self.commit('A change', {'app/src/App.java': 'x'})
        self.commit('Not checked on the host yet', {'app/src/App.java': 'y'})
        self.assertNotIn('Not checked', self.call('9.8.1-beta.1', main=main))
        self.assertEqual(self.git('rev-parse', 'v9.8.1-beta.1^', folder=self.origin), main)
        self.assertNotIn("doesn't have", self.summary)
        self.assertIn(f'publishes v9.8.1-beta.1 from {main}', self.summary)

    def test_without_the_exact_tree_even_a_newer_checked_change_is_not_substituted(self):
        first = self.commit('First', {'app/src/App.java': 'x'})
        self.call('9.8.1-beta.1')
        self.app.append(release('v9.8.1-beta.1'))
        self.commit('Second', {'app/src/App.java': 'y'})
        (self.work / 'app/src/App.java').write_text('unmirrored', encoding='utf-8')
        self.git('commit', '-qam', 'Still waiting for the checks')
        self.assertIn('exact client tree', self.call('9.8.1-beta.2', code=1))
        self.assertEqual((self.sent, self.tags()), ([], ['v9.8.0', 'v9.8.1-beta.1']))
        self.assertIn("the app didn't change since v9.8.1-beta.1", self.call('9.8.1-beta.2', main=first))

    def test_prepared_beta_pins_one_run_and_adds_only_notes(self):
        version = '9.8.1-beta.2'
        main = self.commit('Second', {'app/src/App.java': 'y', 'app/build.gradle': GRADLE.format(version)})
        pinned = dict(run=42, commit=main, files={})
        with patch.object(nightjar_beta.beta_packages, 'wait', return_value=pinned) as wait:
            self.call(version, '--reuse')
            wait.assert_called_once_with(main)
        self.assertEqual(self.git('diff', '--name-only', main, f'v{version}', folder=self.origin), 'RELEASE_NOTES.md')
        self.assertEqual(self.git('log', '-1', '--format=%s', f'v{version}', folder=self.origin),
                         nightjar_beta.beta_packages.subject(version, pinned))

    def test_there_is_none_from_a_commit_whose_release_yml_knows_no_betas(self):
        # nightjar's newest commit until the mirror brings the daily beta's own files over.
        self.git('rm', '-q', 'scripts/beta_ready.py')
        old = self.commit('Before the daily beta', {'app/src/App.java': 'x'})
        self.assertIn(f"nightjar's {old} is older than the daily beta itself", self.call('9.8.1-beta.1'))
        self.assertEqual((self.sent, self.tags()), ([], ['v9.8.0']))
        self.commit('The daily beta', {'scripts/beta_ready.py': ''})
        self.call('9.8.1-beta.1')
        self.assertEqual(self.tags(), ['v9.8.0', 'v9.8.1-beta.1'])

    def test_a_hotfix_from_its_own_branch_stops_no_beta(self):
        self.commit('First', {'app/src/App.java': 'x'})
        self.call('9.8.2-beta.1')
        # 9.8.1 comes from a branch off 9.8.0, and main goes on saying 9.8.0.
        self.git('checkout', '-q', '-b', 'hotfix', 'v9.8.0')
        (self.work / 'app/build.gradle').write_text(GRADLE.format('9.8.1'), encoding='utf-8', newline='\n')
        self.git('commit', '-qam', 'release(9.8.1): out')
        self.tag('v9.8.1')
        self.git('checkout', '-q', 'main')
        self.app += [release('v9.8.2-beta.1'), release('v9.8.1')]
        self.commit('Second', {'app/src/App.java': 'y'})
        text = self.call('9.8.2-beta.2')
        self.assertIn('### New since 9.8.2-beta.1\n\n- Second\n', text)
        self.assertIn('install [9.8.1](', text)
        self.assertEqual((self.sent, self.tags()), ([], ['v9.8.0', 'v9.8.1', 'v9.8.2-beta.1', 'v9.8.2-beta.2']))

    def test_there_is_none_without_a_change_to_the_app(self):
        self.commit('docs: a page', {'docs/page.md': 'x', 'README.md': 'x', '.github/workflows/x.yml': 'x', 'notes.d/x.md': '## en\n- x\n',
                                     'fastlane/metadata/x.txt': 'x', 'store-assets/x.svg': 'x'})
        self.assertIn("the app didn't change since v9.8.0", self.call('9.8.1-beta.1'))
        # Since its own last beta, which is one commit beside main.
        self.commit('A change', {'app/src/App.java': 'x'})
        self.call('9.8.1-beta.1')
        self.app.append(release('v9.8.1-beta.1'))
        self.assertIn("the app didn't change since v9.8.1-beta.1", self.call('9.8.1-beta.2'))
        self.assertEqual(self.tags(), ['v9.8.0', 'v9.8.1-beta.1'])
        self.commit('Another', {'app/src/App.java': 'y'})
        text = self.call('9.8.1-beta.3')
        self.assertIn('### New since 9.8.1-beta.1\n\n- Another\n', text)
        self.assertNotIn('A change', text)

    def test_there_is_none_while_a_release_is_under_way(self):
        self.commit('release(9.9.0): soon', {'app/build.gradle': GRADLE.format('9.9.0'), 'app/src/App.java': 'x'})
        self.assertIn('the release of 9.9.0 is under way', self.call('9.9.1-beta.1'))
        self.assertEqual(self.tags(), ['v9.8.0'])

    def test_it_clears_away_what_a_full_release_replaced_and_what_never_came_out(self):
        self.commit('A change', {'app/src/App.java': 'x'})
        # A candidate was one commit beside main, as a beta is: rc.70 before the last beta, rc.71 after it.
        self.git('checkout', '-q', '--detach')
        self.git('commit', '-q', '--allow-empty', '-m', 'rc')
        for name in ('v9.7.1-beta.1', 'v9.8.1-beta.1', 'v9.8.1-beta.2', 'v9.8.1-beta.3', 'v9.8.1-rc.70'):
            self.tag(name)
        self.git('checkout', '-q', 'main')
        self.commit('Another', {'app/src/App.java': 'y'})
        self.git('checkout', '-q', '--detach')
        self.git('commit', '-q', '--allow-empty', '-m', 'rc')
        self.tag('v9.8.1-rc.71')
        self.app += [release('v9.7.1-beta.1', number=11), release('v9.8.1-beta.1', draft=True, number=12), release('v9.8.1-beta.2', number=13),
                     release('v9.8.1-rc.70', number=14), release('v9.8.1-rc.71', number=15)]
        self.call('9.8.1-beta.4', '--rehearse')
        self.assertEqual(self.sent, [])
        for version in ('9.8.0-beta.9', '9.8.0', '9.9.0', '9.8.1-rc.1'):
            self.call(version, code=1)
            self.assertEqual(self.sent, [])
        # The ruleset may keep the candidate's tag: then its release stays too, and the beta comes all the same.
        self.refused = ('git/refs/tags/v9.8.1-rc.70',)
        self.assertIn('::warning::v9.8.1-rc.70 of', self.call('9.8.1-beta.4'))
        self.assertIn('v9.8.1-beta.4', self.tags())
        # beta.1 is a draft, and beta.3 a tag that may still be building.
        first = [('DELETE', beta.NIGHTJAR, path) for path in (
            'git/refs/tags/v9.7.1-beta.1', 'releases/11', 'git/refs/tags/v9.8.1-beta.1', 'releases/12', 'git/refs/tags/v9.8.1-rc.70')]
        self.assertEqual(self.sent, first)
        self.refused = ()
        self.commit('One more', {'app/src/App.java': 'z'})
        self.call('9.8.1-beta.5')
        self.assertEqual(self.sent, [*first, ('DELETE', beta.NIGHTJAR, 'releases/14')])

    def test_the_newest_seven_betas_stay(self):
        # Nightjar up to 8.3.1 reads only the newest ten releases, so a full one has to stay among them.
        numbers = range(9, 0, -1)
        self.app = [*(release(f'v9.8.1-beta.{number}') for number in numbers), release('v9.8.0')]
        for number in reversed(numbers):
            self.tag(f'v9.8.1-beta.{number}')
        self.commit('fix: x', {'app/src/App.java': 'x'})
        deleted = [f'deleted v9.8.1-beta.{number}' for number in (1, 2)]
        said = self.call('9.8.1-beta.10').splitlines()
        self.assertEqual([line for line in said if line.startswith('deleted')], deleted)
        # Somebody else's are not ours to delete.
        self.app = [*(release(f'v9.8.1-beta.{number}', bot=False) for number in numbers), release('v9.8.0')]
        self.assertNotIn('deleted', self.call('9.8.1-beta.11'))


class Today(unittest.TestCase):
    def test_the_text_fits_the_packages_a_release_has(self):
        workflow = (beta.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8')
        text = nightjar_beta.notes('v9.8.1-beta.1', 'c' * 40, 'v9.8.0', 'v9.8.0', ['A change'], ('', [], []))
        files = re.findall(r'releases/download/v9\.8\.1-beta\.1/([^)]+)', text)
        self.assertEqual(len(files), 7)
        for name in files:
            pattern = re.sub(r'9\.8\.1-beta\.1', '{version}', name)
            self.assertIn(f'"{pattern}"', workflow, name)

    @unittest.skipUnless(sys.platform == 'linux', "runs the job's own script")
    def test_a_beta_that_was_not_published_leaves_nothing(self):
        jobs = yaml.safe_load((beta.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))['jobs']
        clean = jobs['clean']
        self.assertEqual(clean['if'], "${{ always() && github.ref_type == 'tag' && contains(github.ref_name, '-beta.') "
                                      "&& needs.release.result != 'success' }}")
        # After everything that leaves files behind.
        self.assertLessEqual({*jobs['release']['needs'], 'release'}, set(clean['needs']))
        with tempfile.TemporaryDirectory() as folder:
            stub, calls = pathlib.Path(folder) / 'gh', pathlib.Path(folder) / 'calls'
            stub.write_text('#!/bin/sh\necho "$*" >> calls\ncase "$*" in *DELETE*refs/tags*) exit $REFUSED;; *DELETE*) ;; *releases*) printf "$MADE";; '
                            '*artifacts*) printf "7\\n8\\n";; *matching-refs*) printf "$AT";; esac\n', encoding='utf-8')
            stub.chmod(0o755)
            files, tag, ours = ['artifacts/7', 'artifacts/8'], 'refs/tags/v9.8.1-beta.1', 'c' * 40
            for made, at, refused, deleted in (
                    ('', ours, 0, [*files, tag]), ('5 false', ours, 0, []), ('5 true', ours, 0, [*files, 'releases/5', tag]),
                    # Run again after it was cleared away: nothing is there to delete, or the next beta got the number.
                    ('', '', 0, files), ('5 true', '', 0, [*files, 'releases/5']), ('5 true', 'd' * 40, 0, files),
                    ('', ours, 1, [*files, tag])):
                calls.write_text('', encoding='utf-8')
                done = subprocess.run(['bash', '--noprofile', '--norc', '-eo', 'pipefail', '-c', clean['steps'][0]['run']], cwd=folder, capture_output=True, text=True,
                                      env=os.environ | {'PATH': f'{folder}:{os.environ["PATH"]}', 'MADE': made, 'AT': at, 'REFUSED': str(refused), 'REPO': 'repos/o/r',
                                                        'GITHUB_REF_NAME': 'v9.8.1-beta.1', 'GITHUB_RUN_ID': '1', 'GITHUB_SHA': ours})
                self.assertEqual((done.returncode, 'stays' in done.stdout), (0, bool(refused)), done.stderr)
                asked = [call for call in calls.read_text(encoding='utf-8').splitlines() if 'DELETE' in call]
                self.assertEqual([next((end for end in deleted if call.endswith(end)), call) for call in asked], deleted)

    def test_a_beta_that_was_cleared_away_stops_before_anything_is_built(self):
        jobs = yaml.safe_load((beta.ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8'))['jobs']
        checkout, ready = jobs['preflight']['steps'][:2]
        # The tag is gone: GitHub still hands out its commit, and the step after it says what happened.
        self.assertEqual(checkout['with']['ref'], '${{ github.sha }}')
        self.assertEqual((ready['if'], ready['run']), ("github.ref_type == 'tag' && contains(github.ref_name, '-beta.')",
                                                       'python3 scripts/beta_ready.py "$GITHUB_REF_NAME" "$GITHUB_SHA"'))
        for name in ('desktop-linux', 'desktop-windows', 'sign-windows', 'android', 'webos', 'decky', 'release'):
            self.assertIn('preflight', jobs[name]['needs'], name)
        [publish] = [step['run'] for step in jobs['release']['steps'] if step.get('id') == 'publish']
        self.assertLess(publish.index('scripts/beta_ready.py "$GITHUB_REF_NAME" "$GITHUB_SHA"'), publish.index('if gh release view'))
        for name in ('preflight', 'release'):
            files = next(step['with']['sparse-checkout'] for step in jobs[name]['steps'] if 'sparse-checkout' in step.get('with', {})).split()
            self.assertLessEqual({'scripts/beta_ready.py', 'scripts/signing_logins.py'}, set(files), name)

    def test_the_sources_and_the_version_are_where_it_looks(self):
        self.assertRegex(nightjar_beta.VERSION_NAME.search((beta.ROOT / 'client/app/build.gradle').read_text(encoding='utf-8'))[2], r'^\d+\.\d+\.\d+')
        self.assertRegex((beta.ROOT / 'rust/release/next-version').read_text(encoding='utf-8'), r'\A\d+\.\d+\.\d+\n\Z')
        for path in sorted((beta.ROOT / 'client/notes.d').glob('*.md')):
            if path.name not in ('README.md', 'headline.md'):
                self.assertTrue(nightjar_beta.bullets(path.read_text(encoding='utf-8'), path.name)[1], path.name)


if __name__ == '__main__':
    unittest.main()
