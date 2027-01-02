import base64, contextlib, io, json, os, pathlib, re, shutil, subprocess, tempfile, tomllib, unittest
from unittest.mock import Mock, patch
import yaml
import beta, signed_files

ROOT = pathlib.Path(__file__).resolve().parents[2]
FULL = '9.8.0'
FLOWS = ROOT / '.github/workflows'


def release(tag, pre=None, draft=False, number=1, bot=True):
    return {'id': number, 'bot': bot, 'tag': tag, 'draft': draft, 'pre': '-' in tag if pre is None else pre}


def flow(name):
    text = (FLOWS / name).read_text(encoding='utf-8')
    made = yaml.safe_load(text)
    return made.get('on', made.get(True)), made['jobs'], text


class Repository(unittest.TestCase):
    """A clone with the files bump.py writes to, and its origin."""

    @classmethod
    def setUpClass(cls):
        cls.pattern = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.pattern.cleanup)
        base = pathlib.Path(cls.pattern.name)
        work = base / 'work'
        members = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']['members']
        for name in (*beta.VERSIONED, *(f'{member}/Cargo.toml' for member in members), 'README.md', 'docs/README.md', 'docs/getting-started.md', 'rust/README.md', 'rust/RELEASE_NOTES.md',
                     'rust/release/beta.py', 'rust/release/next-version', 'rust/release/bump.py', 'rust/release/fragments.py', 'rust/release/notes.d/README.md',
                     '.github/workflows/beta.yml', '.github/workflows/nightjar-mirror.yml'):
            (work / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, work / name)
        subprocess.run(['git', 'init', '-q', '-b', 'main', str(work)], check=True)
        for setting in ('user.name=t', 'user.email=t@example.org', 'core.autocrlf=false', 'commit.gpgsign=false', 'tag.gpgsign=false'):
            subprocess.run(['git', '-C', str(work), 'config', *setting.split('=')], check=True)
        subprocess.run([os.sys.executable, str(work / 'rust/release/bump.py'), FULL], check=True, stdout=subprocess.DEVNULL)
        for command in (['add', '-A'], ['commit', '-qm', f'release({FULL}): out'], ['tag', f'v{FULL}']):
            subprocess.run(['git', '-C', str(work), *command], check=True)

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work, self.origin = pathlib.Path(folder.name) / 'work', pathlib.Path(folder.name) / 'origin.git'
        shutil.copytree(pathlib.Path(self.pattern.name) / 'work', self.work)
        self.git('clone', '-q', '--bare', str(self.work), str(self.origin))
        self.git('remote', 'add', 'origin', str(self.origin))
        self.git('fetch', '-q', 'origin')
        patcher = patch.object(beta, 'ROOT', self.work)
        patcher.start()
        self.addCleanup(patcher.stop)
        # Nightjar's releases and tags.
        self.app, self.app_tags = [], []
        patcher = patch.object(beta, 'releases', lambda repository=None: self.app if repository == beta.NIGHTJAR else [release(f'v{FULL}')])
        patcher.start()
        self.addCleanup(patcher.stop)
        self.name_next('0.0.0')

    def name_next(self, version):
        self.commit(f'{version} is next', 'rust/release/next-version', f'{version}\n')

    def git(self, *arguments, **options):
        return subprocess.run(['git', *arguments], cwd=self.work, check=True, capture_output=True, text=True, encoding='utf-8', **options).stdout.strip()

    def commit(self, subject, name='rust/host/src/main.rs', text=None):
        path = self.work / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text or subject, encoding='utf-8', newline='\n')
        self.git('add', '-A')
        self.git('commit', '-qm', subject)
        self.git('push', '-q', 'origin', 'HEAD:main')
        self.git('fetch', '-q', 'origin')
        return self.git('rev-parse', 'HEAD')

    def tags(self):
        return {line.split('refs/tags/')[1] for line in self.git('ls-remote', '--tags', 'origin').splitlines()}

    def plan(self, every, green, *more, under_way=None, refusal=None, code=0):
        out = self.work.parent / 'output'
        out.write_text('', encoding='utf-8')
        notes = self.work.parent / 'body.md'
        with (patch.object(beta, 'releases', lambda repository=None: self.app if repository == beta.NIGHTJAR else every),
              patch.object(beta, 'app_tags', lambda start: [tag for tag in self.app_tags if tag.startswith(start)]),
              patch.object(beta, 'green', lambda full: green),
              patch.object(beta, 'under_way', lambda full: under_way),
              patch.object(beta.signing_logins, 'refusal', lambda: refusal), patch.dict(os.environ, GITHUB_OUTPUT=str(out)),
              contextlib.redirect_stdout(io.StringIO()) as said):
            self.assertEqual(beta.main(['plan', '--notes', str(notes), *more]), code)
        values = dict(line.split('=', 1) for line in out.read_text(encoding='utf-8').splitlines())
        return values, said.getvalue(), notes.read_text(encoding='utf-8') if notes.exists() else ''


class Plan(Repository):
    def test_no_tag_in_either_repository_before_both_versions_and_the_exact_push_pass(self):
        self.commit('Video', 'client/app/build.gradle', '    versionName "9.8.0"\n')
        with patch.object(beta, 'under_way', return_value=None), patch.object(beta, 'app_tags', return_value=[]):
            beta.prepare()
        self.commit('beta-number: 9.8.1-beta.1', 'rust/release/next-version', '0.0.0\n')
        main = self.commit('App only', 'client/app/changed.txt')
        host, tags = [release(f'v{FULL}')], self.tags()

        def refused(runs, message, missing_host=False):
            with (patch.object(beta.signed_files, 'runs', return_value=iter(runs)),
                  patch.object(beta.signed_files, 'source') as source):
                if missing_host:
                    source.side_effect = beta.Refused('No green main push')
                with contextlib.redirect_stderr(io.StringIO()) as errors:
                    values, _, _ = self.plan(host, main, '--cut', main, code=1)
                self.assertIn(message, errors.getvalue())
                self.assertNotIn('tag', values)
                self.assertEqual(self.tags(), tags)
                if missing_host:
                    source.assert_called_once_with(main, True)
                else:
                    source.assert_not_called()

        for runs in ([], [dict(conclusion='failure')], [dict(conclusion=None)]):
            refused(runs, 'Developer workflow')
        green = [dict(conclusion='success')]
        with patch.dict(os.environ, NVIDIA='true'):
            refused(green, 'No green main push', missing_host=True)
        main = self.commit('Mismatched app', 'client/app/build.gradle', '    versionName "9.8.1-beta.2"\n')
        refused(green, 'in both apps')

    def test_number_only_then_tag_the_exact_cut_then_bump_stable(self):
        self.commit('Picture fits', 'client/app/build.gradle', '    versionCode 123\n    versionName "9.8.0"\n')
        original = (self.work / 'rust/RELEASE_NOTES.md').read_bytes()
        with patch.object(beta, 'under_way', return_value=None), patch.object(beta, 'app_tags', return_value=[]):
            beta.prepare()
        self.assertEqual((self.work / 'rust/RELEASE_NOTES.md').read_bytes(), original)
        self.assertIn('versionCode 123', (self.work / 'client/app/build.gradle').read_text(encoding='utf-8'))
        self.commit('beta-number: 9.8.1-beta.1', 'rust/release/next-version', '0.0.0\n')
        main = self.commit('Sound returns')
        host = [release(f'v{FULL}')]
        for old in (None, self.git('rev-parse', 'HEAD^')):
            self.plan(host, old, '--cut', main, code=1)
        with (patch.object(beta.signed_files, 'runs', return_value=iter([dict(conclusion='success')])),
              patch.object(beta.signed_files, 'source') as source):
            values, _, notes = self.plan(host, main, '--cut', main)
            source.assert_called_once_with(main, os.environ.get('NVIDIA') == 'true')
        self.assertEqual(values['reuse'], 'true')
        self.assertNotIn('beta-number', notes)
        self.assertEqual(values['commit'], main)
        self.assertEqual(self.git('ls-remote', 'origin', 'refs/tags/' + values['tag']).split()[0], main)
        subprocess.run([os.sys.executable, 'rust/release/bump.py', '9.8.1'], cwd=self.work, check=True)
        self.assertIn('9.8.1', (self.work / 'rust/RELEASE_NOTES.md').read_text(encoding='utf-8').splitlines()[0])


    def test_a_beta_has_the_next_version_and_a_commit_that_only_sets_it(self):
        main = self.commit('fix(host): sound returns for @someone')
        values, _, notes = self.plan([release(f'v{FULL}')], main)
        self.assertEqual((values['go'], values['version'], values['tag']), ('true', '9.8.1-beta.1', 'v9.8.1-beta.1'))
        made = values['commit']
        self.assertEqual(self.git('log', '-1', '--format=%P', made), main)
        self.assertEqual(set(self.git('diff', '--name-only', main, made).splitlines()), set(beta.VERSIONED))
        for name in beta.VERSIONED:
            text = self.git('show', f'{made}:{name}')
            self.assertIn('9.8.1-beta.1', text, name)
            self.assertNotIn(f'"{FULL}"', text, name)
        self.assertIn('- Sound returns for @\u200bsomeone\n', notes)
        self.assertIn('for experienced players', notes)
        self.assertIn(f'install [{FULL}](https://github.com/RamazanKara/Rubylight/releases/tag/v{FULL})', notes)
        self.assertEqual(self.tags(), {f'v{FULL}', 'v9.8.1-beta.1'})
        self.assertEqual(self.git('ls-remote', 'origin', 'refs/tags/v9.8.1-beta.1').split()[0], made)
        # On no branch, and nothing left in the checkout.
        self.assertEqual(self.git('ls-remote', '--heads', 'origin').split(), [main, 'refs/heads/main'])
        self.assertEqual((self.git('status', '--porcelain'), len(self.git('worktree', 'list').splitlines())), ('', 1))

    def test_the_tag_has_the_workflows_of_mains_head(self):
        # GitHub refuses a workflow's token any other tag.
        green = self.commit('A change')
        self.git('rm', '-q', '.github/workflows/nightjar-mirror.yml')
        self.commit('ci: other workflows', '.github/workflows/new.yml')
        head = self.commit('ci: one changed', '.github/workflows/beta.yml')
        made = self.plan([release(f'v{FULL}')], green)[0]['commit']
        self.assertEqual(self.git('log', '-1', '--format=%P', made), green)
        self.assertEqual(self.git('rev-parse', f'{made}:.github/workflows'), self.git('rev-parse', f'{head}:.github/workflows'))
        self.commit('ci: main moves on', '.github/workflows/new.yml')
        self.assertEqual(beta.verify(made), green)

    def test_the_number_goes_on_and_the_notes_start_at_the_last_published_beta(self):
        first = self.commit('First change')
        self.git('tag', 'v9.8.1-beta.1', first)
        self.git('tag', 'v9.8.1-beta.10', first)
        second = self.commit('Second change')
        every = [release('v9.8.1-beta.1'), release(f'v{FULL}'), release('v9.8.1-beta.10'), release('v9.8.1-rc.77'),
                 release('v9.8.1-beta.11', draft=True)]
        values, _, notes = self.plan(every, second)
        self.assertEqual(values['tag'], 'v9.8.1-beta.12')
        self.assertIn('### New since 9.8.1-beta.10\n\n- Second change\n', notes)
        self.assertNotIn('First change', notes)

    def test_the_next_version_is_the_named_one_until_it_is_out(self):
        self.name_next('9.8.2')
        main = self.commit('A change')

        def tag(*host, app=()):
            self.app = [release(name) for name in app]
            for name in host:
                if name != f'v{FULL}':
                    self.git('tag', '-f', name, 'HEAD^')
            tag = self.plan([release(name) for name in host], main)[0]['tag']
            self.git('push', '-q', 'origin', f':refs/tags/{tag}')
            return tag
        self.assertEqual(tag('v9.8.0'), 'v9.8.2-beta.1')
        # What a release candidate of an earlier version left changes nothing.
        self.assertEqual(tag('v9.8.0', 'v9.8.1-rc.70'), 'v9.8.2-beta.1')
        self.assertEqual(tag('v9.8.0', 'v9.8.2-beta.1'), 'v9.8.2-beta.2')
        # A quick 9.8.1 between two betas.
        self.assertEqual(tag('v9.8.1', 'v9.8.0', 'v9.8.2-beta.2'), 'v9.8.2-beta.3')
        # Once it is out, also if only Nightjar's is, the patch after it.
        self.assertEqual(tag('v9.8.2', 'v9.8.2-beta.2'), 'v9.8.3-beta.1')
        self.assertEqual(tag('v9.8.1', app=['v9.8.2']), 'v9.8.3-beta.1')
        self.assertEqual(tag('v9.9.0'), 'v9.9.1-beta.1')

    def test_a_hotfix_from_its_own_branch_stops_no_beta(self):
        self.name_next('9.8.2')
        first = self.commit('First change')
        every = [release(f'v{FULL}')]
        cargo = lambda path, _: [base64.b64encode(self.git('show', 'main:Cargo.toml').encode()).decode()]

        def plan(tested):
            ran = lambda workflow, *events, green: iter([{'id': 1, 'sha': tested, 'conclusion': 'success'}])
            with (patch.object(beta, 'api', cargo), patch.object(signed_files, 'runs', ran),
                  patch.object(signed_files, 'built', lambda *_, **__: None)):
                return self.plan(every, beta.green(beta.newest(every, beta=False)), under_way=beta.under_way(beta.newest(every, beta=False)))
        values, _, _ = plan(first)
        self.assertEqual((values['tag'], values['main']), ('v9.8.2-beta.1', first))
        self.git('fetch', '-q', '--tags', 'origin')
        # 9.8.1 comes from a branch off 9.8.0, and main goes on saying 9.8.0.
        self.git('checkout', '-q', '-b', 'hotfix', f'v{FULL}')
        subprocess.run([os.sys.executable, str(self.work / 'rust/release/bump.py'), '9.8.1'], check=True, stdout=subprocess.DEVNULL)
        self.git('commit', '-qam', 'release(9.8.1): out')
        self.git('tag', 'v9.8.1')
        self.git('checkout', '-q', 'main')
        every += [release('v9.8.2-beta.1'), release('v9.8.1')]
        second = self.commit('Second change')
        values, _, notes = plan(second)
        self.assertEqual((values['go'], values['tag'], values['main']), ('true', 'v9.8.2-beta.2', second))
        self.assertIn('### New since 9.8.2-beta.1\n\n- Second change\n', notes)
        self.assertNotIn('First change', notes)
        self.assertIn('install [9.8.1](', notes)
        self.assertEqual(list(beta.outdated(every)), [])
        with patch.object(beta, 'releases', lambda repository=None: self.app if repository == beta.NIGHTJAR else every):
            self.assertEqual(beta.verify(values['commit']), second)

    def test_both_apps_share_the_number(self):
        main = self.commit('A change')
        # Nightjar had a beta on a day without a change to the host, and one that was never published.
        self.app, self.app_tags = [release('v9.8.0'), release('v9.8.1-beta.2')], ['v9.8.0', 'v9.8.1-beta.2', 'v9.8.1-beta.3']
        self.git('tag', 'v9.8.1-beta.1', 'HEAD^')
        self.assertEqual(self.plan([release(f'v{FULL}'), release('v9.8.1-beta.1')], main)[0]['tag'], 'v9.8.1-beta.4')

    def test_the_text_is_what_the_fragments_say_to_players(self):
        folder = 'rust/release/notes.d'
        self.commit('One', f'{folder}/b-sound.md', '# Linux\n- **Sound returns.** It did not. Thanks to **Ada** (@ada, #7).\n- **Pads.** They work.\n')
        self.commit('Two', f'{folder}/a-start.md', '<!-- not for players -->\n- **It starts.** Sooner,\n  and better.\n')
        self.commit('Three', f'{folder}/headline.md', '**A loud day.**\n')
        first = self.commit('Four')
        _, _, notes = self.plan([release(f'v{FULL}')], first)
        self.assertTrue(notes.startswith('**A loud day.**\n\n**[Download for Windows](https://github.com/RamazanKara/Rubylight/releases/download/v9.8.1-beta.1/rubylight-setup-9.8.1-beta.1.exe)**'))
        self.assertIn('### Thank you!\n\n- **Sound returns.** Thanks to **Ada** (@ada, #7).\n\n'
                      f'### New since {FULL}\n\n#### Linux\n\n- **Sound returns.** It did not.\n- **Pads.** They work.\n\n'
                      '#### And more\n\n- **It starts.** Sooner,\n  and better.\n\n<details><summary>Every change, one by one</summary>\n\n- Four\n', notes)
        self.assertNotIn('not for players', notes)
        # The next one: only what is new or reworded, what players had already is folded, and the headline is used up.
        self.git('tag', 'v9.8.1-beta.1', first)
        self.commit('Five', f'{folder}/a-start.md', '# Windows\n- **It starts at once.**\n')
        second = self.commit('Six')
        _, _, notes = self.plan([release(f'v{FULL}'), release('v9.8.1-beta.1')], second)
        self.assertNotIn('A loud day', notes)
        self.assertIn('### New since 9.8.1-beta.1\n\n#### Windows\n\n- **It starts at once.**\n\n'
                      f'<details><summary>Already in the betas since {FULL}</summary>\n\n#### Linux\n\n- **Sound returns.**', notes)
        self.assertNotIn('### Thank you!', notes)
        # Without a new fragment, the subjects are the text.
        self.git('tag', 'v9.8.1-beta.2', second)
        _, _, notes = self.plan([release(f'v{FULL}'), release('v9.8.1-beta.2')], self.commit('Seven'))
        self.assertIn('### New since 9.8.1-beta.2\n\n- Seven\n\n<details><summary>Already in', notes)
        self.assertNotIn('one by one', notes)

    def test_there_is_none_without_a_change_to_the_host(self):
        same = self.git('rev-parse', f'v{FULL}')
        self.commit('A new page', 'docs/new.md')
        self.commit('A new gate', 'rust/release/tool.py')
        self.commit('Notes for the next one', 'rust/notes.md')
        for green in (same, self.commit('A desktop page', 'client/protocol/desktop-ui/src/lib.rs')):
            values, said, _ = self.plan([release(f'v{FULL}')], green)
            # Nightjar's may still come, with the same number.
            self.assertEqual(values, {'tag': 'v9.8.1-beta.1', 'main': green, 'go': 'false'})
            self.assertIn(f"no beta today: the host didn't change since v{FULL}", said)
        values, _, _ = self.plan([release(f'v{FULL}')], green, '--rehearse')
        self.assertEqual(values['go'], 'true')

    def test_there_is_none_while_a_release_is_under_way_or_main_is_red(self):
        main = self.commit('A change')
        for green, under_way, why in ((main, '9.9.0', 'the release of 9.9.0 is under way'), (None, None, f'no green commit since v{FULL}')):
            for more in ((), ('--rehearse',)):
                values, said, _ = self.plan([release(f'v{FULL}')], green, *more, under_way=under_way)
                self.assertEqual(values, {'go': 'false'})
                self.assertIn(why, said)
        self.assertEqual(self.tags(), {f'v{FULL}'})

    def test_nothing_is_built_after_a_failed_login(self):
        main = self.commit('A change')
        self.assertEqual(self.plan([release(f'v{FULL}')], main, refusal='a login failed', code=1)[0], {})
        self.assertEqual(self.tags(), {f'v{FULL}'})
        # On a day without a change to the host, Nightjar's would log in.
        self.assertEqual(self.plan([release(f'v{FULL}')], self.git('rev-parse', f'v{FULL}'), refusal='a login failed', code=1)[0], {})

    def test_what_a_stopped_beta_left_goes_but_only_our_own(self):
        main = self.commit('A change')
        self.plan([release(f'v{FULL}')], main)
        self.plan([release(f'v{FULL}'), release('v9.8.1-beta.1', draft=True)], main)
        self.git('fetch', '-q', '--tags', 'origin')
        self.git('tag', 'v9.9.0-beta.1', main)
        self.assertEqual(self.tags(), {f'v{FULL}', 'v9.8.1-beta.1', 'v9.8.1-beta.2'})
        # beta.1 has a draft, beta.2 only its tag, beta.3 only a draft. 9.9.0-beta.1 was tagged by hand.
        every = [release(f'v{FULL}'), release('v9.8.1-beta.1', draft=True, number=11), release('v9.8.1-beta.3', draft=True, number=13),
                 release('v9.9.0-beta.1', draft=True, number=14), release('v9.8.1-beta.4', draft=True, number=15, bot=False),
                 release('v9.9.0', draft=True, number=16)]
        files = [{'id': 7, 'run': 70, 'expired': False}, {'id': 8, 'run': 70, 'expired': True}]
        for more, expected in (['--dry-run'], []), ([], [
                ('DELETE', 'actions/artifacts/20'), ('DELETE', 'actions/artifacts/7'), ('DELETE', 'actions/artifacts/9'), ('DELETE', 'git/refs/tags/v9.8.1-beta.1'),
                ('DELETE', 'git/refs/tags/v9.8.1-beta.2'), ('DELETE', 'releases/11'), ('DELETE', 'releases/13')]):
            sent = []
            images = {6: [{'id': 20, 'name': f'{beta.MAC_IMAGE}{"e" * 40}', 'expired': False}],
                      # A full release's, which the maintainer still has to publish.
                      7: [{'id': 21, 'name': f'{beta.MAC_IMAGE}{main}', 'expired': False}]}
            answers = {'actions/workflows/beta.yml/runs': [{'id': 5}], **{f'actions/runs/{run}/artifacts': made for run, made in images.items()}}
            macs = [{'id': 6, 'conclusion': 'success'}, {'id': 7, 'conclusion': 'success'}, {'id': 8, 'conclusion': None}]
            with (patch.object(beta, 'releases', lambda: every), patch.object(beta, 'send', lambda *call, repository=None: sent.append(call)),
                  patch.object(beta, 'api', lambda path, _: answers[path]),
                  patch.object(signed_files, 'runs', lambda workflow, *events, green:
                               macs if (workflow, events, green) == (beta.MAC, ('workflow_dispatch',), False) else self.fail(workflow)),
                  patch.object(signed_files, 'kept', lambda betas, green: files if (betas, green) == ([{'id': 5}], False) else self.fail(betas)),
                  patch.object(signed_files, 'artifacts', lambda run, name: [{'id': 9, 'run': run, 'expired': False}]),
                  contextlib.redirect_stdout(io.StringIO())):
                self.assertEqual(beta.main(['prune', *more]), 0)
            self.assertEqual(sorted(sent), expected)

    def test_a_commit_older_than_the_daily_beta_is_not_taken(self):
        # The jobs after the login run that commit's scripts.
        self.git('rm', '-qf', 'rust/release/next-version')
        values, said, _ = self.plan([release(f'v{FULL}')], self.commit('A change'), '--rehearse')
        self.assertEqual(values, {'go': 'false'})
        self.assertIn('older than the daily beta itself', said)
        self.assertEqual(self.tags(), {f'v{FULL}'})

    def test_main_bears_a_version_without_a_release(self):
        content = json.dumps(base64.b64encode(b'[workspace.package]\nversion = "9.9.0"\n').decode())
        with patch.object(beta, 'api', lambda *_: [json.loads(content)]):
            self.assertEqual(beta.under_way(f'v{FULL}'), '9.9.0')
            self.assertIsNone(beta.under_way('v9.9.0'))
            # A hotfix from a branch of its own is newer than what main bears.
            self.assertIsNone(beta.under_way('v9.9.1'))
        self.assertEqual(beta.unreleased('9.9.0-rc.1', 'v9.9.1'), '9.9.0-rc.1')

    def test_green_takes_the_newest_commit_with_everything_passed(self):
        old, new = self.commit('Old'), self.commit('New')
        # Only Nightjar's files: GitHub starts no Windows run for such a push.
        app = self.commit('App', 'client/app/src/App.java')
        self.commit('Only pushed')
        ran, red = {}, set()

        def runs(workflow, *events, green):
            self.assertEqual((events, green), (('push',), False))
            return iter([{'id': 1, 'sha': sha, 'conclusion': ended} for sha, ended in ran[workflow].items()])

        def built(sha, ended):
            self.assertTrue(ended)
            if sha in red:
                raise beta.Refused('ended with failure')

        def green(windows, tools):
            ran.update({'rust-windows.yml': windows, 'developer-tools.yml': tools})
            with (patch.object(signed_files, 'built', built), patch.object(signed_files, 'runs', runs),
                  contextlib.redirect_stdout(io.StringIO())):
                return beta.green(f'v{FULL}')
        passed = 'success'
        self.assertEqual(green({new: passed, old: passed}, {app: passed, new: passed, old: passed}), app)
        self.assertEqual(green({new: passed}, {new: passed}), new)
        # Nothing of the tools' changed: they have no run at all.
        self.assertEqual(green({new: passed}, {}), new)
        # Cancelled or still going proves nothing.
        for ended in ('failure', 'cancelled', 'skipped', None):
            self.assertEqual(green({new: passed, old: passed}, {app: ended, new: passed, old: passed}), new, ended)
            self.assertEqual(green({new: passed, old: passed}, {new: ended, old: passed}), old, ended)
        # A red host stays red below a green change to the app.
        red.add(new)
        self.assertEqual(green({new: 'failure', old: passed}, {app: passed, new: passed, old: passed}), old)
        red.add(old)
        self.assertIsNone(green({new: 'failure', old: 'failure'}, {app: passed, new: passed, old: passed}))
        self.assertIsNone(green({}, {}))


class Verify(Repository):
    def refused(self, commit, why):
        with contextlib.redirect_stderr(io.StringIO()) as said:
            self.assertEqual(beta.main(['verify', commit]), 1)
        self.assertRegex(said.getvalue(), why)

    def test_only_main_and_a_version_on_top_of_it(self):
        main = self.commit('A change')
        good = beta.version_commit(main, '9.8.1-beta.3')
        self.assertEqual((beta.verify(main), beta.verify(good)), (main, main))
        self.refused(main[:10], 'whole SHA')
        # Only a beta of the next version: no older or later one's, no full release's, no other kind's.
        for version in ('9.7.9-beta.1', '9.8.0-beta.1', '9.8.2-beta.1', '9.9.0-beta.1', '9.8.1', '9.8.1-rc.1'):
            self.refused(beta.version_commit(main, version), 'the version of a beta of 9.8.1')
        # The next one is what that commit's own file names, or follows the newest full release of either app.
        self.name_next('9.9.0')
        named = self.commit('Another')
        self.assertEqual(beta.verify(beta.version_commit(named, '9.9.0-beta.1')), named)
        self.refused(beta.version_commit(named, '9.8.1-beta.3'), 'the version of a beta of 9.9.0')
        self.assertEqual(beta.verify(good), main)
        self.app = [release('v9.8.4')]
        self.refused(good, 'the version of a beta of 9.8.5')
        self.app = []
        self.git('checkout', '-q', '--detach', good)
        self.git('commit', '-q', '--allow-empty', '-m', 'two on top')
        self.refused(self.git('rev-parse', 'HEAD'), 'neither on main nor right on top')
        # What a fork's commit is here: one whose history isn't main's.
        self.git('checkout', '-q', '--orphan', 'fork')
        self.git('commit', '-qm', 'fork')
        self.refused(self.git('rev-parse', 'HEAD'), 'neither on main nor right on top')

    def test_anything_beside_the_version_is_refused(self):
        main = self.commit('A change')
        good = beta.version_commit(main, '9.8.1-beta.3')
        lock = self.git('show', f'{good}:Cargo.lock') + '\n'
        other = re.search(r'(?m)^version = "(?!9\.8\.)[^"]+"$', lock)[0]
        for name, text in (('rust/host/src/main.rs', 'evil'), ('.github/workflows/beta.yml', 'evil'), ('.github/workflows/new.yml', 'evil'), ('Cargo.lock', lock.replace(other, 'version = "0.0.1"', 1)),
                           ('Cargo.toml', self.git('show', f'{good}:Cargo.toml').replace('9.8.1-beta.3', '9.9.0')),
                           ('rust/web/package.json', self.git('show', f'{good}:rust/web/package.json').replace('"private": true', '"private": false'))):
            with self.subTest(name):
                self.git('checkout', '-q', '--detach', good)
                (self.work / name).parent.mkdir(parents=True, exist_ok=True)
                (self.work / name).write_text(text, encoding='utf-8', newline='\n')
                self.git('add', '-A')
                self.git('commit', '-q', '--amend', '-m', 'changed')
                self.refused(self.git('rev-parse', 'HEAD'), "nothing but the version of a beta|workflows that main never had")


class Words(unittest.TestCase):
    def test_versions_go_up_to_the_full_release(self):
        tags = ['v8.3.0', 'v8.3.1-beta.1', 'v8.3.1-beta.2', 'v8.3.1-beta.10', 'v8.3.1', 'v8.4.0-beta.1', 'v8.4.0']
        self.assertEqual(sorted(reversed(tags), key=beta.key), tags)
        for other in ('v8.3.1-rc.4', '2.0.0-rc.30', 'v3.0.0-alpha.3', 'v8.3', '2.0.0-beta.3-butter.1'):
            self.assertIsNone(beta.key(other), other)

    def test_subjects_lose_their_type_and_keep_their_words(self):
        for subject, text in (('feat(web)!: the page opens', 'The page opens'), ('release(8.3.0): AV1 on NVIDIA', 'AV1 on NVIDIA'),
                              ('Mac host: a device streams (#12)', 'Mac host: a device streams (#12)'), ('iOS and more', 'iOS and more')):
            self.assertEqual(beta.plain(subject), text)

    def test_what_a_newer_release_replaces_goes_and_nothing_else(self):
        every = [release('v9.8.1-beta.2'), release('v9.8.1-beta.1'), release(f'v{FULL}'), release('v9.8.0-beta.9'), release('v9.7.1-beta.1'),
                 release('v9.8.1-rc.5'), release('v9.8.1-rc.9'), release('v9.7.0'), release('v3.0.0-alpha.3'), release('v2.2.1', pre=True),
                 release('2.0.0-rc.30'), release('v9.8.0-beta.10', draft=True), release('v9.8.0-beta.11', pre=False)]
        def contains(newer, older):
            self.assertEqual(newer, 'v9.8.1-beta.2')
            return older == 'v9.8.1-rc.5'
        # Of the release candidates, those the newest beta contains.
        with patch.object(beta, 'contains', contains):
            self.assertEqual([made['tag'] for made in beta.outdated(every)], ['v9.8.0-beta.9', 'v9.7.1-beta.1', 'v9.8.1-rc.5'])
            self.assertEqual(list(beta.outdated([release(f'v{FULL}'), release('v9.8.1-rc.5')])), [])
        self.assertEqual(list(beta.outdated([release('v9.8.1-beta.1')])), [])

    def test_the_newest_full_release_stays_among_the_newest_30(self):
        # Hosts up to 8.3.1 read no more. Forty days without a full release, then one, and on.
        every = [release(f'v9.7.{patch}') for patch in range(39, -1, -1)]
        for day in range(100):
            gone = [made['tag'] for made in beta.outdated(every)]
            every = [made for made in every if made['tag'] not in gone]
            full = 'v9.8.1' if day >= 40 else 'v9.7.39'
            if day == 40:
                every.insert(0, release(full))
            every.insert(0, release(f'v9.8.{2 if day >= 40 else 1}-beta.{day + 1}'))
            self.assertIn(full, [made['tag'] for made in every][:10], day)
            self.assertTrue(all('beta' in tag for tag in gone))
        betas = [made['tag'] for made in every if made['pre']]
        self.assertEqual(betas, [f'v9.8.2-beta.{number}' for number in range(100, 92, -1)])
        # Somebody else's are not ours to delete.
        others = [release(f'v9.8.2-beta.{number}', bot=False) for number in range(20, 0, -1)] + [release('v9.8.1')]
        self.assertEqual(list(beta.outdated(others)), [])


class Runs(unittest.TestCase):
    def call(self, *arguments, **patches):
        with contextlib.ExitStack() as stack:
            stack.enter_context(patch.object(beta.time, 'sleep', lambda _: None))
            for name, value in patches.items():
                stack.enter_context(patch.object(beta, name, value))
            out = stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
            err = stack.enter_context(contextlib.redirect_stderr(io.StringIO()))
            code = beta.main(list(arguments))
        return code, out.getvalue() + err.getvalue()

    def quiet(self, busy=0, refusal=None, under_way=None, at='c' * 40):
        answers = [beta.Refused('never two logins at once')] * busy + [None]
        with patch.object(signed_files, 'others', side_effect=answers) as others:
            code, said = self.call('quiet', 'v9.8.1-beta.1', 'c' * 40, signing_logins=type('Logins', (), {'refusal': lambda: refusal}),
                                   releases=lambda: [release(f'v{FULL}')], tagged=lambda tag: [at], under_way=lambda full: under_way)
        self.assertEqual(others.call_count, busy + 1 if at == 'c' * 40 else 0)
        return code, said

    def test_signing_waits_for_the_other_logins(self):
        self.assertEqual(self.quiet(busy=3)[0], 0)
        self.assertTrue(self.quiet()[1].endswith('go=true\n'))
        with patch.object(signed_files, 'others', side_effect=beta.Refused('never two logins at once')):
            code, said = self.call('quiet', 'v9.8.1-beta.1', 'c' * 40, ready=lambda *_: None,
                                   time=type('Clock', (), {'monotonic': iter([0, 99999]).__next__, 'sleep': None}))
            self.assertEqual((code, 'never two logins' in said), (1, True))
        # Failed jobs that were run again after `clean` don't even wait.
        self.assertEqual(self.quiet(at='d' * 40)[0], 1)

    def test_no_login_follows_a_refused_one_and_none_goes_before_a_release(self):
        code, said = self.quiet(refusal='the login there ended with failure')
        self.assertEqual(code, 1)
        self.assertIn('the login there ended with failure', said)
        self.assertNotIn('go=', said)
        code, said = self.quiet(under_way='9.9.0')
        self.assertEqual((code, said.splitlines()[-1]), (0, 'go=false'))

    def test_a_few_answers_that_did_not_come_cost_no_beta(self):
        def flaky(failures, answer):
            """Fails so often in a row, before each answer."""
            asked = []

            def ask(*_, **__):
                asked.append(1)
                if len(asked) % (failures + 1):
                    raise RuntimeError('gh: HTTP 502')
                return answer
            return ask

        def quiet(failures):
            with patch.object(signed_files, 'others', flaky(failures, None)):
                return self.call('quiet', 'v9.8.1-beta.1', 'c' * 40, tagged=flaky(failures, ['c' * 40]), under_way=flaky(failures, None),
                                 releases=lambda: [release(f'v{FULL}')], signing_logins=type('Logins', (), {'refusal': flaky(failures, None)}))
        self.assertEqual(quiet(9)[0], 0)
        self.assertTrue(quiet(9)[1].endswith('go=true\n'))
        # Without an answer in the end there is no login.
        self.assertRaisesRegex(RuntimeError, 'HTTP 502', quiet, 10)

        def clean(failures):
            sent = []
            with (patch.object(signed_files, 'kept', flaky(failures, [{'id': 1, 'run': 6, 'expired': False}])),
                  patch.object(signed_files, 'artifacts', lambda *_: [])):
                self.assertEqual(self.call('clean', '5', 'v9.8.1-beta.1', send=lambda *call, repository=None: sent.append(call),
                                           releases=flaky(failures, []), tagged=flaky(failures, ['c']), api=flaky(failures, []))[0], 0)
            return sent
        self.assertEqual(clean(3), [('DELETE', 'git/refs/tags/v9.8.1-beta.1'), ('DELETE', 'actions/artifacts/1')])
        self.assertRaisesRegex(RuntimeError, 'HTTP 502', clean, 10)

    def test_every_login_asks_right_before_it(self):
        sign = "${{ env.SIGN == 'true' }}"
        for workflow, job, script, condition in (
                # Without keep it asks for its own start: it may have waited in line behind the login that failed.
                ('.github/workflows/signing-check.yml', 'sign',
                 "client/scripts/signing_logins.py --turn @(if ($env:KEEP -ne 'true') { '--run', $env:GITHUB_RUN_ID })", None),
                ('client/.github/workflows/release.yml', 'sign-windows', 'scripts/signing_logins.py --turn', sign)):
            jobs = yaml.safe_load((ROOT / workflow).read_text(encoding='utf-8'))['jobs']
            made = jobs[job]
            import signing_turn
            self.assertEqual(made.get('name', job), signing_turn.JOBS[signing_turn.HOST if job == 'sign' else signing_turn.APP])
            self.assertIn('turn', made['needs'])
            self.assertNotIn('environment', jobs['turn'])
            self.assertNotIn('CERTUM_TOTP_SECRET', str(jobs['turn']))
            self.assertTrue(jobs['turn']['steps'][-1]['run'].endswith('signing_turn.py wait'))
            self.assertLessEqual(made['timeout-minutes'], 40)
            steps = made['steps']
            at = [step.get('name') for step in steps].index(beta.signing_logins.STEP)
            before = steps[at - 1]
            self.assertEqual((before['run'], before.get('if')), (f'python {script}', condition), workflow)
            self.assertNotIn('continue-on-error', before)
            self.assertIn('GH_TOKEN', {**made.get('env', {}), **before.get('env', {})})
            self.assertEqual(sum(step.get('name') == beta.signing_logins.STEP or 'certum-login' in step.get('run', '') for step in steps), 1)
            # Also a beta that was stopped while its login waited in line.
            self.assertEqual((steps[at - 2]['run'], steps[at - 2]['if']), {
                'sign': ('python rust/release/beta.py ready "v$env:VERSION" $env:COMMIT', 'inputs.beta_run'),
                'sign-windows': ('python scripts/beta_ready.py $env:GITHUB_REF_NAME $env:GITHUB_SHA',
                                 "github.ref_type == 'tag' && contains(github.ref_name, '-beta.')")}[job])
            self.assertNotIn('continue-on-error', steps[at - 2])
            self.assertRegex(steps[at - 3]['name'], 'No (other )?login .*under way')

    def test_a_beta_needs_its_tag_and_to_be_the_newest(self):
        def ready(at='c' * 40, *more):
            def api(path, pick):
                self.assertEqual(path, 'git/matching-refs/tags/v9.8.1-beta.1')
                return [at] if at else []
            return self.call('ready', 'v9.8.1-beta.1', 'c' * 40, api=api, releases=lambda: [release(tag) for tag in (f'v{FULL}', *more)])
        self.assertEqual(ready(), (0, ''))
        self.assertEqual(ready('c' * 40, 'v9.7.9')[0], 0)
        self.assertIn('is gone', ready(None)[1])
        self.assertIn('is at ' + 'd' * 40, ready('d' * 40)[1])
        for newer in ('v9.8.1', 'v9.8.2', 'v9.9.0', 'v10.0.0'):
            code, said = ready('c' * 40, newer)
            self.assertEqual(code, 1)
            self.assertIn(f'not newer than the full release {newer}', said)
        # No answer is no yes.
        with self.assertRaises(RuntimeError):
            self.call('ready', 'v9.8.1-beta.1', 'c' * 40, api=lambda *_: ['c' * 40], releases=Mock(side_effect=RuntimeError))

    def test_a_started_run_is_followed_to_its_end(self):
        sent = []
        code, said = self.call('start', 'x.yml', 'keep=true', 'beta_run=5', send=lambda *call: sent.append(call) or {'workflow_run_id': 77})
        self.assertEqual((code, said.splitlines()[-1]), (0, 'run=77'))
        self.assertEqual(sent, [('POST', 'actions/workflows/x.yml/dispatches',
                                 {'ref': 'main', 'inputs': {'keep': 'true', 'beta_run': '5'}, 'return_run_details': True})])
        self.assertEqual(self.call('start', 'x.yml', send=lambda *_: None)[0], 1)
        for ended, code in (('success', 0), ('failure', 1), ('cancelled', 1)):
            answers = iter([[{'status': 'queued', 'conclusion': None}], RuntimeError('no answer'), [{'status': 'completed', 'conclusion': ended}]])

            def api(*_):
                answer = next(answers)
                if isinstance(answer, Exception):
                    raise answer
                return answer
            self.assertEqual(self.call('wait', '77', api=api)[0], code, ended)

    def test_a_published_beta_is_never_cleaned_away(self):
        for tag, every in (('v9.8.1-beta.1', [release('v9.8.1-beta.1')]), (f'v{FULL}', [])):
            code, _ = self.call('clean', '5', tag, releases=lambda: every, send=lambda *call: self.fail(call))
            self.assertEqual(code, 1)

    def test_signed_files_nobody_published_are_deleted_once_no_signing_is_under_way(self):
        busy, sent = iter([[9], [9], []]), []
        files = [{'id': 1, 'run': 6, 'expired': False}, {'id': 2, 'run': 6, 'expired': True}]

        def kept(every, green):
            self.assertEqual((every, green, next(busy, 'asked to the end')), ([{'id': 5}], False, 'asked to the end'))
            return files
        with patch.object(signed_files, 'kept', kept), patch.object(signed_files, 'artifacts', lambda run, name: [{'id': 3, 'run': run, 'expired': False}]):
            self.assertEqual(self.call('clean', '5', 'v9.8.1-beta.1', send=lambda *call, repository=None: sent.append(call),
                                       releases=lambda: [release('v9.8.1-beta.1', draft=True, number=4), release('v9.8.1-beta.2')],
                                       api=lambda path, _: ['c'] if 'matching-refs' in path else next(busy))[0], 0)
        self.assertEqual(sent, [('DELETE', 'git/refs/tags/v9.8.1-beta.1'), ('DELETE', 'releases/4'),
                                ('DELETE', 'actions/artifacts/1'), ('DELETE', 'actions/artifacts/3')])

    def test_a_beta_that_was_not_published_leaves_no_mac_image(self):
        for ended in (False, True):
            sent, going = [], iter([[6], [6], []])

            def send(method, path, body=None, repository=None):
                sent.append((method, path))
                if ended and path.endswith('/cancel'):
                    raise beta.Refused('Cannot cancel a workflow run that is completed')

            def api(path, pick):
                if path == 'actions/runs/6':
                    self.assertIn('select(.status != "completed")', pick)
                    return next(going)
                if path == 'actions/runs/6/artifacts':
                    # It may upload the image right before it stops.
                    self.assertEqual(next(going, 'asked to the end'), 'asked to the end')
                    self.assertIn('startswith("rubylight-macos-signed-")', pick)
                    return [{'id': 20, 'name': f'{beta.MAC_IMAGE}{"e" * 40}', 'expired': False}]
                return []
            with patch.object(signed_files, 'kept', lambda *_, **__: []), patch.object(signed_files, 'artifacts', lambda *_: []):
                self.assertEqual(self.call('clean', '5', 'v9.8.1-beta.1', '--mac', '6', send=send, api=api, releases=lambda: [],
                                           contains=lambda newer, older: False)[0], 0)
            self.assertEqual(sent, [('POST', 'actions/runs/6/cancel'), ('DELETE', 'actions/artifacts/20')])

    def test_a_release_goes_only_with_its_tag_and_a_refusal_stops_nothing(self):
        sent = []

        def send(method, path, repository):
            sent.append(path)
            if path.endswith('-rc.70'):
                raise beta.Refused('Repository rule violations found')
        with patch.object(beta, 'send', send), contextlib.redirect_stdout(io.StringIO()) as said:
            self.assertFalse(beta.delete('v9.8.1-rc.70', [{'id': 1}], True))
            self.assertTrue(beta.delete('v9.8.1-beta.1', [{'id': 2}], True))
            self.assertTrue(beta.delete('v9.8.1-beta.2', [{'id': 3}], False))
        self.assertEqual(sent, ['git/refs/tags/v9.8.1-rc.70', 'git/refs/tags/v9.8.1-beta.1', 'releases/2', 'releases/3'])
        self.assertIn('::warning::v9.8.1-rc.70 of', said.getvalue())


class Workflow(unittest.TestCase):
    def test_only_a_maintainer_starts_it_and_only_on_main(self):
        events, jobs, text = flow('beta.yml')
        self.assertEqual(set(events), {'workflow_dispatch'})
        self.assertEqual(jobs['plan']['if'], "github.ref == 'refs/heads/main'")
        self.assertIs(events['workflow_dispatch']['inputs']['rehearse']['default'], False)
        for name, job in jobs.items():
            self.assertTrue(name == 'plan' or 'plan' in job['needs'], name)
        self.assertEqual(yaml.safe_load(text)['permissions'], {})
        # Logins stay in the Signing check. The one secret is the bot's, which writes to nightjar, in the job that does.
        for word in ('secrets:', 'environment:', 'certum-login'):
            self.assertNotIn(word, text)
        self.assertEqual(re.findall(r'secrets\.\w+', text), ['secrets.PRETRIAGE_APP_KEY'])
        self.assertIn('secrets.PRETRIAGE_APP_KEY', str(jobs['nightjar']))

    def test_nightjars_beta_goes_out_beside_the_hosts(self):
        _, jobs, _ = flow('beta.yml')
        job = jobs['nightjar']
        # Also on a day without a change to the host.
        self.assertEqual((job['needs'], job['if'], job['permissions']), ('plan', "needs.plan.outputs.tag != ''", {'contents': 'read'}))
        [token] = [step for step in job['steps'] if step.get('id') == 'app']
        self.assertEqual(token['if'], '${{ !inputs.rehearse }}')
        self.assertEqual({name: job['steps'][-1]['env'][name] for name in ('TAG', 'COMMIT')},
                         {'TAG': '${{ needs.plan.outputs.tag }}', 'COMMIT': '${{ needs.plan.outputs.main }}'})
        self.assertIn('|| echo --rehearse', job['steps'][-1]['run'])
        self.assertNotIn('nightjar', jobs['sign']['needs'])
        self.assertIn('reuse', jobs['sign']['needs'])
        self.assertIn("needs.reuse.result == 'success'", jobs['sign']['if'])
        self.assertNotIn('nightjar', jobs['sign']['if'])
        for name in set(jobs) - {'nightjar', 'sign'}:
            self.assertNotIn('nightjar', jobs[name].get('needs', []), name)

    def test_nothing_is_published_before_it_was_built_signed_tested_and_taken(self):
        _, jobs, text = flow('beta.yml')
        for name, before in (('sign', 'build'), ('test', 'sign'), ('take', 'test'), ('publish', 'take'), ('mac', 'publish')):
            self.assertIn(before, jobs[name]['needs'])
            self.assertIn(f"needs.{before}.result == 'success'", jobs[name]['if'])
        self.assertIn("needs.sign.outputs.go == 'true'", jobs['test']['if'])
        self.assertIn('!inputs.rehearse', jobs['publish']['if'])
        self.assertEqual(text.count('gh release create'), 1)
        publish, named = (step['run'] for step in jobs['publish']['steps'][-2:])
        # The beta is out by then: a line that didn't get there is no reason to call it failed.
        self.assertTrue(named.startswith('python3 client/scripts/newest_beta.py "$GH_REPO" "$TAG" || echo "::warning::'))
        self.assertIn('--prerelease --latest=false', publish)
        # Also in a run whose failed jobs are run again after its tag was deleted.
        ask = 'python3 rust/release/beta.py ready "$TAG" "$COMMIT"'
        self.assertLess(publish.index(ask), publish.index('gh release create'))
        [start] = [step['run'] for step in jobs['sign']['steps'] if 'signing-check.yml' in step.get('run', '')]
        self.assertTrue(start.endswith('keep=true "beta_run=$GITHUB_RUN_ID" "commit=$COMMIT"'))
        self.assertEqual(jobs['sign']['env']['COMMIT'], '${{ needs.plan.outputs.commit }}')
        self.assertNotIn('continue-on-error', text)
        self.assertEqual(jobs['clean']['if'], "${{ always() && needs.plan.outputs.go == 'true' "
                                              "&& needs.publish.result != 'success' }}")
        self.assertLessEqual({'mac-build', 'sign', 'test', 'take', 'publish'}, set(jobs['clean']['needs']))
        # The Mac build signs too: none for a rehearsal, and what it made goes with the rest.
        self.assertEqual(jobs['mac-build']['if'], "needs.plan.outputs.go == 'true' && !inputs.rehearse")
        self.assertEqual(jobs['clean']['env']['MAC'], '${{ needs.mac-build.outputs.run }}')
        self.assertTrue(jobs['clean']['steps'][-1]['run'].endswith('${MAC:+--mac "$MAC"}'))
        # Tells a full release's image by main's history.
        self.assertEqual(jobs['clean']['steps'][0]['with']['fetch-depth'], 0)
        self.assertIn(f'name: {beta.TAKEN}\n', text)

    def test_the_host_workflow_builds_only_packages_for_it(self):
        events, jobs, text = flow('rust-windows.yml')
        self.assertEqual(set(events['workflow_call']['inputs']), {'beta'})
        self.assertIn("${{ inputs.beta && 'beta' || ", text)
        built = {job.removeprefix('build / ') for job in signed_files.BETA_BUILT} | {'nvidia'}
        for name in built:
            [checkout] = [step for step in jobs[name]['steps'] if str(step.get('uses', '')).startswith('actions/checkout@')]
            self.assertEqual(checkout['with']['ref'], '${{ inputs.beta }}', name)
            self.assertNotIn('!inputs.beta', jobs[name]['if'])
        for name in built - {'installed'}:
            self.assertIn("(github.event_name != 'schedule' || inputs.beta)", jobs[name]['if'], name)
        # The others don't run for it: by their own condition, or because they ask for a push, a tag or a publication.
        for name in set(jobs) - built:
            condition = jobs[name]['if']
            self.assertTrue('!inputs.beta' in condition or "github.event_name == 'push' && github.ref == 'refs/heads/main'" in condition
                            or "needs.tag.result == 'success'" in condition or "needs.publish.result == 'success'" in condition
                            or name in ('changes', 'tag', 'notes'), name)
        _, caller, _ = flow('beta.yml')
        self.assertEqual(caller['build']['uses'], './.github/workflows/rust-windows.yml')
        most = {scope for job in jobs.values() for scope in (job.get('permissions') or {}).items()}
        self.assertLessEqual({scope for scope, level in most if level == 'write'},
                             {scope for scope, level in caller['build']['permissions'].items() if level == 'write'})

    def test_the_signing_and_the_mac_take_nothing_else_for_a_beta(self):
        events, _, text = flow('signing-check.yml')
        self.assertIn('beta_run', events['workflow_dispatch']['inputs'])
        self.assertIn("if ($env:BETA_RUN) { '--beta', $env:BETA_RUN }", text)
        self.assertLess(text.index("-ne ($version -match '-beta\\.\\d+$')"), text.index(f'- name: {beta.signing_logins.STEP}'))
        events, jobs, _ = flow('macos-host.yml')
        self.assertIn('commit', events['workflow_dispatch']['inputs'])
        steps = jobs['package']['steps']
        [take] = [step for step in steps if 'beta.py verify "$COMMIT"' in step.get('run', '')]
        self.assertLess(take['run'].index('verify'), take['run'].index('git checkout'))
        self.assertIn('GH_TOKEN', take['env'])
        self.assertTrue(steps[-1]['with']['name'].startswith("rubylight-macos-${{ inputs.release && 'signed'"))
        self.assertEqual(beta.MAC_IMAGE, 'rubylight-macos-signed-')
        self.assertLessEqual(steps[-1]['with']['retention-days'], 7)
        self.assertLess(steps.index(take), next(n for n, step in enumerate(steps) if 'secrets.' in str(step.get('env', ''))))

    def test_the_hosts_sources_are_what_its_workflow_builds(self):
        events, _, _ = flow('rust-windows.yml')
        paths = events['push']['paths']
        ours = set(beta.SOURCES) | {f'!{path}' for path in beta.NOT_SOURCES}
        self.assertEqual(ours - set(paths), {'packaging/macos/**', '!rust/release/**', '!rust/tests/**'})
        self.assertEqual(set(paths) - ours, {'tests/**', '!tests/**/*.md', '.signpath/**', 'clippy.toml', '.github/workflows/rust-windows.yml',
                                             '.github/workflows/driver-update.yml', '.github/actions/setup-windows-rust/**',
                                             '.github/actions/network-inputs/**', 'tools/wincheck*.py'})


    def test_release_and_beta_workflows_enforce_i18n_cut_and_folded_fragments(self):
        _, beta_jobs, _ = flow('beta.yml')
        plan_runs = '\n'.join(step.get('run', '') for step in beta_jobs['plan']['steps'])
        self.assertIn('tools/i18n.py check --cut', plan_runs)
        self.assertIn('tools/generated_docs.py fold-fragments --check', plan_runs)

        _, host_jobs, _ = flow('rust-windows.yml')
        tag_runs = '\n'.join(step.get('run', '') for step in host_jobs['tag']['steps'])
        self.assertIn('tools/i18n.py check --cut', tag_runs)
        self.assertIn('tools/generated_docs.py fold-fragments --check', tag_runs)

        nightjar_release = (ROOT / 'client/.github/workflows/release.yml').read_text(encoding='utf-8')
        self.assertIn("RUBYLIGHT_I18N_CUT: '1'", nightjar_release)
        self.assertIn('-PrubylightI18nCut=true', nightjar_release)


if __name__ == '__main__':
    unittest.main()
