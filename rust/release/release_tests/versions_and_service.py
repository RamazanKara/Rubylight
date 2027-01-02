import pathlib, sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import base64, contextlib, ctypes, hashlib, importlib.util, io, json, os, pathlib, re, shutil, subprocess, sys, tarfile, tempfile, textwrap, tomllib, unittest
import urllib.error, urllib.request, zipfile
import xml.etree.ElementTree as ET
from unittest import mock
import signed_files
import yaml


ROOT = pathlib.Path(__file__).resolve().parents[3]
BASH = pathlib.Path(os.environ.get('ProgramFiles', ''), 'Git/bin/bash.exe') if os.name == 'nt' else shutil.which('bash')


NS = '{http://signpath.io/artifact-configuration/v1}'

class ReleaseVersions(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = pathlib.Path(self.temp.name)
        for name in ('Cargo.toml', 'Cargo.lock', 'README.md', 'docs/README.md',
                     'docs/getting-started.md', 'rust/README.md', 'rust/RELEASE_NOTES.md',
                     'rust/release/bump.py', 'rust/release/notes.py', 'rust/release/body.md',
                     'rust/release/fragments.py', 'rust/release/notes.d/README.md',
                     'rust/web/package.json', 'rust/web/package-lock.json',
                     'client/scripts/extract_release_notes.py'):
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, target)
        ws = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']['members']
        for rel in (*ws, 'rust/service'):
            source = ROOT / rel / 'Cargo.toml'
            target = self.root / rel / 'Cargo.toml'
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
        self.version = re.search(r'(?m)^version = "([^"]+)"', (self.root / 'Cargo.toml').read_text(encoding='utf-8'))[1]

        # Main can already have a beta number while the public notes still name the last release.
        self.published = re.search(r'(?m)^## New in (\S+)', (self.root / 'rust/RELEASE_NOTES.md').read_text(encoding='utf-8'))[1]

    def run_tool(self, name, *args):
        return subprocess.run([sys.executable, str(self.root / 'rust/release' / name), *args],
                              capture_output=True, text=True, encoding='utf-8')

    def test_prefixed_tag_keeps_bare_asset_version_and_tagged_source_links(self):
        notes = self.root / 'rust/RELEASE_NOTES.md'
        # Only 2.0.0 release candidates are headed by their bare label; every later version keeps its full version.
        label = self.version.split('-')[-1] if self.version.startswith('2.0.0-rc.') else self.version
        notes.write_text(f'## New in {label}\n\n#### Thank you!\n\nTo you.\n\nA [guide](../docs/api.md).\n\n## Earlier\n', encoding='utf-8')
        for tag in (f'v{self.version}', self.version):
            with self.subTest(tag=tag):
                out = self.root / 'body.md'
                result = self.run_tool('notes.py', tag, '--out', str(out))
                self.assertEqual(result.returncode, 0, result.stderr)
                body = out.read_text(encoding='utf-8')
                self.assertIn(f'/download/{tag}/rubylight-setup-{self.version}.exe', body)
                self.assertIn(f'/download/{tag}/rubylight-{self.version}-windows-x64.zip', body)
                self.assertIn(f'/blob/{tag}/rust/../docs/api.md', body)
                self.assertIn(f'/blob/{tag}/rust/RELEASE_NOTES.md', body)
                # The SignPath Foundation asks for the policy on every download page.
                self.assertIn('[Code signing policy](https://ramazankara.github.io/Rubylight/docs/code-signing-policy.html)', body)

    def test_a_stable_version_thanks_people_and_does_not_name_our_test_hardware(self):
        cargo, notes, out = self.root / 'Cargo.toml', self.root / 'rust/RELEASE_NOTES.md', self.root / 'body.md'
        text = cargo.read_text(encoding='utf-8')
        thanks = '#### Thank you!\n\n- **Alex** (@alex) fixed it.\n\n#### Fixes\n\n'
        for version, section, problem in (
                ('8.7.0', thanks + 'Half as many late pictures in our test streams.', ''),
                ('8.7.0', 'Half as many late pictures.', 'no `Thank you!` section'),
                ('8.7.0', '#### Thank you!\n\n#### Fixes\n\n- One.', 'no `Thank you!` section'),
                ('8.7.0', thanks + 'Measured on a Radeon.', 'says what we tested with'),
                ('8.7.0-rc.1', 'A first look.', '')):
            with self.subTest(section=section):
                cargo.write_text(re.sub(r'(?m)^version = "[^"]+"', f'version = "{version}"', text, count=1), encoding='utf-8')
                notes.write_text(f'## New in {version}\n\n{section}\n\n## Earlier\n', encoding='utf-8')
                result = self.run_tool('notes.py', version, '--out', str(out))
                self.assertEqual(result.returncode, 1 if problem else 0, result.stderr)
                self.assertIn(problem, result.stderr)

    def test_wrong_tag_version_is_rejected(self):
        out = self.root / 'body.md'
        result = self.run_tool('notes.py', 'v9.9.9', '--out', str(out))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('Cargo.toml is at', result.stderr)
        self.assertFalse(out.exists())

    def test_bump_updates_stale_public_downloads_and_web_without_rewriting_history(self):
        readme = self.root / 'README.md'
        readme.write_text('[Download 2.1.0](https://github.com/RamazanKara/Rubylight/releases/tag/2.1.0)\n'
                          '`rubylight-setup-2.1.0.exe`\nMeasured in 2.1.0.\n', encoding='utf-8')
        major, minor, patch = map(int, self.version.split('-')[0].split('.'))
        new = f'{major}.{minor}.{patch + 1}'
        result = self.run_tool('bump.py', f'v{new}')
        self.assertEqual(result.returncode, 0, result.stderr)
        text = readme.read_text(encoding='utf-8')
        self.assertIn(f'[Download {new}]', text)
        self.assertIn(f'/tag/v{new})', text)
        self.assertIn(f'rubylight-setup-{new}.exe', text)
        self.assertIn('Measured in 2.1.0.', text)
        self.assertIn(f'version = "{new}"', (self.root / 'Cargo.toml').read_text(encoding='utf-8'))
        self.assertIn(f'## New in {new}', (self.root / 'rust/RELEASE_NOTES.md').read_text(encoding='utf-8'))
        package = json.loads((self.root / 'rust/web/package.json').read_text(encoding='utf-8'))
        lock = json.loads((self.root / 'rust/web/package-lock.json').read_text(encoding='utf-8'))
        self.assertEqual(package['version'], new)
        self.assertEqual(lock['version'], new)
        self.assertEqual(lock['packages']['']['version'], new)
        # The service keeps its own version (rust/service).
        service = self.root / 'rust/service/Cargo.toml'
        self.assertEqual(service.read_bytes(), (ROOT / 'rust/service/Cargo.toml').read_bytes())

    def test_bump_updates_all_workspace_crates_in_cargo_lock_and_keeps_fixed_versions(self):
        major, minor, patch = map(int, self.version.split('-')[0].split('.'))
        new = f'{major}.{minor}.{patch + 1}'
        result = self.run_tool('bump.py', f'v{new}')
        self.assertEqual(result.returncode, 0, result.stderr)
        lock = (self.root / 'Cargo.lock').read_text(encoding='utf-8')
        versions = dict(re.findall(r'(?m)^name = "([^"]+)"\nversion = "([^"]+)"$', lock))
        for crate in ('butterpollo', 'butterpollo-crypto', 'butterpollo-config',
                      'butterpollo-media-policy', 'butterpollo-input-policy', 'butterpollo-session',
                      'butterpollo-win-abi', 'butterpollo-win-graphics', 'butterpollo-win-display',
                      'butterpollo-win-io', 'butterpollo-stream', 'butterpollo-gamestream', 'butterpollo-webrtc',
                      'butterpollo-web', 'butterpollo-probes', 'butterpollo-setup',
                      'butterpollo-vulkan-layer'):
            self.assertEqual(versions.get(crate), new, crate)
        self.assertEqual(versions.get('rubylight-vdisplay-proto'), '0.1.0')
        self.assertEqual(versions.get('rubylight-vgamepad-proto'), '0.1.0')
        self.assertEqual(versions.get('butterpollo-host-tests'), '0.0.0')
        self.assertEqual(versions.get('rubylight-interop'), '0.0.0')

    def test_prerelease_keeps_its_full_version_as_label(self):
        readme = self.root / 'README.md'
        readme.write_text(f'[Download {self.version}](https://github.com/RamazanKara/Rubylight/releases/tag/v{self.version})\n'
                          f'`rubylight-setup-{self.version}.exe`\n', encoding='utf-8')
        notes = self.root / 'rust/RELEASE_NOTES.md'
        # Pending notes would replace the empty bullet this test fills in.
        notes.write_text(re.sub(r'(?ms)^## Unreleased\n.*?(?=^## )', '', notes.read_text(encoding='utf-8')),
                         encoding='utf-8')
        # Ahead of whatever the repository is at, so the test survives the next prerelease bump.
        major, minor, patch = map(int, self.version.split('-')[0].split('.'))
        base = f'{major}.{minor}.{patch + 1}'
        for new in (f'{base}-alpha.1', f'{base}-alpha.2', f'{base}-beta.1', f'{base}-rc.1'):
            with self.subTest(new=new):
                result = self.run_tool('bump.py', f'v{new}')
                self.assertEqual(result.returncode, 0, result.stderr)
                text = readme.read_text(encoding='utf-8')
                self.assertIn(f'[Download {new}](https://github.com/RamazanKara/Rubylight/releases/tag/v{new})', text)
                self.assertIn(f'`rubylight-setup-{new}.exe`', text)
                history = notes.read_text(encoding='utf-8')
                anchor = '#new-in-' + new.replace('.', '')
                self.assertIn(f'[{new}]({anchor})', history)
                self.assertEqual(history.count(f'## New in {new}\n'), 1)
                notes.write_text(history.replace(f'## New in {new}\n\n- \n', f'## New in {new}\n\n- Change.\n', 1),
                                 encoding='utf-8')
                out = self.root / 'body.md'
                result = self.run_tool('notes.py', f'v{new}', '--out', str(out))
                self.assertEqual(result.returncode, 0, result.stderr)
                body = out.read_text(encoding='utf-8')
                self.assertIn(f'### New in {new}', body)
                self.assertIn('- Change.', body)

    def test_bump_rejects_unknown_prerelease_kinds(self):
        result = self.run_tool('bump.py', '3.0.0-preview.1')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f'version = "{self.version}"', (self.root / 'Cargo.toml').read_text(encoding='utf-8'))

    def test_bump_carries_pending_notes_into_the_next_release(self):
        notes = self.root / 'rust/RELEASE_NOTES.md'
        history = notes.read_text(encoding='utf-8')
        history = re.sub(r'(?ms)^## Unreleased\n.*?(?=^## )', '', history)
        heading = f'## New in {self.published}'
        pending = '- Bundled USB audio and haptics for Steam Deck and DualSense.'
        original = history.replace(heading, f'## Unreleased\n\n{pending}\n\n{heading}', 1)
        extra = self.root / 'extra.md'
        extra.write_text('- Another release change.', encoding='utf-8')
        major, minor, patch = map(int, self.version.split('-')[0].split('.'))
        for with_extra in (False, True):
            with self.subTest(with_extra=with_extra):
                notes.write_text(original, encoding='utf-8')
                new = f'{major}.{minor}.{patch + 1}'
                result = self.run_tool('bump.py', new, *(['--notes', str(extra)] if with_extra else []))
                self.assertEqual(result.returncode, 0, result.stderr)
                updated = notes.read_text(encoding='utf-8')
                section = updated.split(f'## New in {new}\n', 1)[1].split('\n## ', 1)[0]
                self.assertIn(pending, section)
                self.assertEqual(updated.count(pending), 1)
                self.assertNotIn('## Unreleased', updated)
                if with_extra:
                    self.assertIn('- Another release change.', section)
            # Restore the input version and manifests for the second case.
            for name in ('Cargo.toml', 'Cargo.lock', 'rust/web/package.json', 'rust/web/package-lock.json'):
                shutil.copyfile(ROOT / name, self.root / name)

    def test_bump_assembles_the_note_fragments_after_the_pending_notes(self):
        notes = self.root / 'rust/RELEASE_NOTES.md'
        history = re.sub(r'(?ms)^## Unreleased\n.*?(?=^## )', '', notes.read_text(encoding='utf-8'))
        notes.write_text(history.replace(f'## New in {self.published}',
                                         f'## Unreleased\n\n- Pending.\n\n## New in {self.published}', 1),
                         encoding='utf-8')
        fragments = self.root / 'rust/release/notes.d'
        (fragments / 'b-usb.md').write_text('# USB\n<!-- host side -->\n- USB forwarding.\n  Experimental.\n',
                                            encoding='utf-8')
        (fragments / 'a-hdr.md').write_text('## en\n\n- Dolby Vision.\n- HLG.\n', encoding='utf-8')
        (fragments / 'headline.md').write_text("**Only for a beta's page.**\n", encoding='utf-8')
        major, minor, patch = map(int, self.version.split('-')[0].split('.'))
        new = f'{major}.{minor}.{patch + 1}'
        result = self.run_tool('bump.py', new)
        self.assertEqual(result.returncode, 0, result.stderr)
        updated = notes.read_text(encoding='utf-8')
        section = updated.split(f'## New in {new}\n', 1)[1].split('\n## ', 1)[0]
        self.assertEqual(section.strip(), '- Pending.\n- Dolby Vision.\n- HLG.\n- USB forwarding.\n  Experimental.')
        self.assertNotIn('## Unreleased', updated)
        self.assertNotIn('host side', section)
        self.assertEqual(sorted(p.name for p in fragments.iterdir()), ['README.md'])

    def test_a_malformed_fragment_stops_bump_before_it_writes(self):
        (self.root / 'rust/release/notes.d/x.md').write_text('Just a sentence.\n', encoding='utf-8')
        cargo = (self.root / 'Cargo.toml').read_text(encoding='utf-8')
        notes = (self.root / 'rust/RELEASE_NOTES.md').read_text(encoding='utf-8')
        result = self.run_tool('bump.py', '9.9.9')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('x.md', result.stderr)
        self.assertEqual((self.root / 'Cargo.toml').read_text(encoding='utf-8'), cargo)
        self.assertEqual((self.root / 'rust/RELEASE_NOTES.md').read_text(encoding='utf-8'), notes)
        self.assertTrue((self.root / 'rust/release/notes.d/x.md').exists())

    def test_broken_release_notes_stops_bump_before_writing_cargo_or_docs(self):
        notes = self.root / 'rust/RELEASE_NOTES.md'
        broken_notes = 'Missing header line\n'
        notes.write_text(broken_notes, encoding='utf-8')
        cargo = (self.root / 'Cargo.toml').read_text(encoding='utf-8')
        lock = (self.root / 'Cargo.lock').read_text(encoding='utf-8')
        pkg = (self.root / 'rust/web/package.json').read_text(encoding='utf-8')
        readme = (self.root / 'README.md').read_text(encoding='utf-8')
        result = self.run_tool('bump.py', '9.9.9')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual((self.root / 'Cargo.toml').read_text(encoding='utf-8'), cargo)
        self.assertEqual((self.root / 'Cargo.lock').read_text(encoding='utf-8'), lock)
        self.assertEqual((self.root / 'rust/web/package.json').read_text(encoding='utf-8'), pkg)
        self.assertEqual((self.root / 'README.md').read_text(encoding='utf-8'), readme)
        self.assertEqual(notes.read_text(encoding='utf-8'), broken_notes)

    def test_fragments_collect_into_unreleased_between_releases(self):
        notes = self.root / 'rust/RELEASE_NOTES.md'
        history = re.sub(r'(?ms)^## Unreleased\n.*?(?=^## )', '', notes.read_text(encoding='utf-8'))
        fragment = self.root / 'rust/release/notes.d/roaming.md'
        for existing in ('', '- Already here.'):
            with self.subTest(existing=existing):
                start = history.replace(f'## New in {self.published}',
                                        f'## Unreleased\n\n{existing}\n\n## New in {self.published}', 1) \
                    if existing else history
                notes.write_text(start, encoding='utf-8')
                fragment.write_text('- Roaming.\n', encoding='utf-8')
                result = self.run_tool('fragments.py')
                self.assertEqual(result.returncode, 0, result.stderr)
                updated = notes.read_text(encoding='utf-8')
                pending = updated.split('## Unreleased\n', 1)[1].split('\n## ', 1)[0]
                self.assertEqual(pending.strip(), (existing + '\n' if existing else '') + '- Roaming.')
                self.assertLess(updated.index('## Unreleased'), updated.index(f'## New in {self.published}'))
                self.assertFalse(fragment.exists())
        result = self.run_tool('fragments.py')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('no fragments', result.stdout)

    def test_fragments_refuses_arguments_and_moves_nothing(self):
        # "fragments.py --help" once moved every fragment into the notes.
        notes = self.root / 'rust/RELEASE_NOTES.md'
        before = notes.read_text(encoding='utf-8')
        fragment = self.root / 'rust/release/notes.d/roaming.md'
        fragment.write_text('- Roaming.\n', encoding='utf-8')
        result = self.run_tool('fragments.py', '--help')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('takes no arguments', result.stderr)
        self.assertTrue(fragment.exists())
        self.assertEqual(notes.read_text(encoding='utf-8'), before)

    @unittest.skipUnless(BASH and pathlib.Path(BASH).is_file(), 'Bash is not installed')
    def test_a_release_reuses_mains_build_and_with_certum_makes_none_of_its_own(self):
        # Which run is that build: signed_files.py and its tests. A configured SignPath project never reuses one.
        workflow = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        script = textwrap.dedent(re.search(r'(?ms)^      - id: built\n.*?^        run: \|\n(.*?)(?=^  \S)', workflow)[1])
        stub = '''python3() {
          [ "$*" = "rust/release/signed_files.py build --commit abc" ] || return 2
          if [ -n "$MOCK_RUN" ]; then echo "$MOCK_RUN"; else echo "::error::no build" >&2; return 1; fi
        }
        '''
        for run, certum, project, code, expected, says in (
                ('123', '', '', 0, 'run=123\n', 'runs/123'), ('123', 'true', '', 0, 'run=123\n', 'runs/123'),
                ('', '', '', 0, 'run=\n', 'building it here: no build'), ('', 'true', '', 1, '', '::error::no build'),
                ('123', 'true', 'rubylight', 0, 'sign=true\n', 'SignPath')):
            with self.subTest(run=run, certum=certum, project=project):
                env = dict(os.environ, MOCK_RUN=run, CERTUM_SIGNING=certum, SIGNPATH_PROJECT=project, GITHUB_OUTPUT='output.txt',
                           GITHUB_REPOSITORY='owner/repo', GITHUB_SHA='abc', GITHUB_SERVER_URL='https://github.com')
                out = self.root / 'output.txt'
                out.write_text('', encoding='utf-8')
                result = subprocess.run([str(BASH), '--noprofile', '--norc', '-ec', stub + script],
                                        cwd=self.root, env=env, capture_output=True, text=True)
                self.assertEqual((result.returncode, out.read_text(encoding='utf-8')), (code, expected), result.stderr)
                self.assertIn(says, result.stdout)

    @unittest.skipUnless(BASH and pathlib.Path(BASH).is_file(), 'Bash is not installed')
    def test_tag_job_refuses_failed_main_ci_run_and_workflow_covers_all_suites_and_v10(self):
        workflow = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        self.assertIn("tags: ['v[0-9]*']", workflow)
        self.assertIn('python tools/dev.py test-suite rust/release', workflow)
        script = textwrap.dedent(re.search(
            r'(?ms)^      - name: Check main CI\n.*?^        run: \|\n(.*?)(?=^      - id: built\b)', workflow)[1])
        stub = 'gh() { printf \'%s\' "$MOCK_BAD"; }\n'
        for bad, rc in [('', 0), ('123 (failure)', 1), ('456 (timed_out)', 1)]:
            with self.subTest(bad=bad):
                env = dict(os.environ, MOCK_BAD=bad, GITHUB_REPOSITORY='owner/repo', GITHUB_SHA='abc')
                res = subprocess.run([str(BASH), '--noprofile', '--norc', '-ec', stub + script],
                                     cwd=self.root, env=env, capture_output=True, text=True)
                self.assertEqual(res.returncode, rc, res.stdout + res.stderr)


class NightjarNotes(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = pathlib.Path(self.temp.name)
        self.metainfo = 'client/protocol/desktop/packaging/linux/io.github.ramazankara.nightjar.metainfo.xml'
        for name in ('tools/nightjar_notes.py', 'client/app/build.gradle', 'client/notes.d/README.md', self.metainfo):
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, self.root / name)
        self.code = int(re.search(r'versionCode\s*=?\s*(\d+)',
                                  (ROOT / 'client/app/build.gradle').read_text(encoding='utf-8'))[1])
        self.notes = self.root / 'client/notes.d'
        self.out = self.root / 'whats-new.md'

    def run_tool(self, *args):
        return subprocess.run([sys.executable, str(self.root / 'tools/nightjar_notes.py'), '--out', str(self.out),
                               *args], capture_output=True, text=True, encoding='utf-8')

    def changelog(self, locale, code=None):
        return self.root / f'client/fastlane/metadata/android/{locale}/changelogs/{code or self.code}.txt'

    def test_fragments_become_the_draft_and_the_english_changelog(self):
        (self.notes / 'b-menu.md').write_text('## en\n- The **stream menu** opens\n  with a long press.\n',
                                              encoding='utf-8')
        (self.notes / 'a-tv.md').write_text('<!-- nightjar#7 -->\n## en\n- A new [TV design](https://x.test).\n',
                                            encoding='utf-8')
        result = self.run_tool()
        self.assertEqual(result.returncode, 0, result.stderr)
        draft = self.out.read_text(encoding='utf-8')
        self.assertEqual(draft, "## What's new\n\n- A new [TV design](https://x.test).\n"
                                '- The **stream menu** opens with a long press.\n\n**Tested.** \n')
        self.assertEqual(self.changelog('en-US').read_text(encoding='utf-8'),
                         '• A new TV design.\n• The stream menu opens with a long press.\n')
        self.assertFalse(self.changelog('de').exists())
        self.assertEqual([p.name for p in self.notes.iterdir()], ['README.md'])

    def test_a_new_version_heads_the_list_of_the_linux_app_once(self):
        gradle, metainfo = self.root / 'client/app/build.gradle', self.root / self.metainfo
        gradle.write_text(re.sub(r'versionName "[^"]+"', 'versionName "99.0.1"', gradle.read_text(encoding='utf-8')),
                          encoding='utf-8')
        before = metainfo.read_text(encoding='utf-8')
        for _ in range(2):
            (self.notes / 'a.md').write_text('## en\n- Faster.\n', encoding='utf-8')
            result = self.run_tool('--force')
            self.assertEqual(result.returncode, 0, result.stderr)
        versions = re.findall(r'<release version="([^"]+)"', metainfo.read_text(encoding='utf-8'))
        self.assertEqual(versions, ['99.0.1', *re.findall(r'<release version="([^"]+)"', before)])

    def test_desktop_bullets_reach_the_release_text_and_not_the_store(self):
        notes = self.root / 'client/notes.d'
        (notes / 'a.md').write_text('## en\n- For phones.\n', encoding='utf-8')
        (notes / 'b.md').write_text('## desktop\n- ' + 'For Linux. ' * 60 + '\n', encoding='utf-8')
        result = self.run_tool()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('- For phones.', self.out.read_text(encoding='utf-8'))
        self.assertIn('For Linux.', self.out.read_text(encoding='utf-8'))
        self.assertEqual(self.changelog('en-US').read_text(encoding='utf-8'), '\u2022 For phones.\n')

    def test_notes_assemble_without_german_and_ignore_a_left_over_german_section(self):
        # Release notes are English only; fragments written before still carry "## de".
        (self.notes / 'a-old.md').write_text('## de\n- Neues TV-Design.\n## en\n- A new TV design.\n',
                                             encoding='utf-8')
        (self.notes / 'b-new.md').write_text('## en\n- Only English.\n', encoding='utf-8')
        result = self.run_tool()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.changelog('en-US').read_text(encoding='utf-8'),
                         '• A new TV design.\n• Only English.\n')
        self.assertNotIn('Neues', self.out.read_text(encoding='utf-8'))
        self.assertFalse(self.changelog('de').exists())

    def test_mistakes_change_nothing(self):
        cases = {
            'needs a list': '## de\n- Nur Deutsch.\n',
            'unknown section': '## en\n- A.\n## fr\n- B.\n',
            'inside the comment': '<!-- Held back until the fix is in. -->\n## en\n- A.\n',
            "Google Play's 500": '## en\n' + '- A long sentence about streaming.\n' * 20,
        }
        for message, text in cases.items():
            with self.subTest(message=message):
                (self.notes / 'x.md').write_text(text, encoding='utf-8')
                result = self.run_tool()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
                self.assertFalse(self.out.exists())
                self.assertFalse(self.changelog('en-US').exists())
                self.assertTrue((self.notes / 'x.md').exists())

    def test_a_hand_written_changelog_replaces_long_bullets(self):
        # 4.0.0-alpha.1: the bullets of 40 fragments made a 19,000-character changelog.
        (self.notes / 'x.md').write_text('## en\n' + '- A long sentence about streaming.\n' * 20, encoding='utf-8')
        short = self.root / 'play-en.txt'
        short.write_text('• Streaming, shorter.\r\n\r\n', encoding='utf-8')
        result = self.run_tool('--changelog-en', str(short))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.changelog('en-US').read_text(encoding='utf-8'), '• Streaming, shorter.\n')
        self.assertEqual(self.out.read_text(encoding='utf-8').count('- A long sentence about streaming.'), 20)

    def test_a_hand_written_changelog_over_the_limit_changes_nothing(self):
        (self.notes / 'x.md').write_text('## en\n- A.\n', encoding='utf-8')
        long = self.root / 'play-en.txt'
        long.write_text('x' * 501 + '\n', encoding='utf-8')
        result = self.run_tool('--changelog-en', str(long))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Google Play's 500", result.stderr)
        self.assertIn('--changelog-en', result.stderr)
        self.assertFalse(self.out.exists())
        self.assertFalse(self.changelog('en-US').exists())
        self.assertTrue((self.notes / 'x.md').exists())

    def test_the_repository_fragments_are_well_formed(self):
        # A fragment with "## English" broke the release only at release time.
        spec = importlib.util.spec_from_file_location('nightjar_notes', ROOT / 'tools/nightjar_notes.py')
        notes = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(notes)
        bullets, files = notes.read(ROOT / 'client/notes.d')
        # Fragments with only desktop bullets are fine (no store changelog line).
        self.assertEqual(len(bullets['en']) + len(bullets['desktop']) > 0, len(files) > 0)

    def test_an_existing_changelog_needs_force_and_keep_keeps_the_fragments(self):
        (self.notes / 'x.md').write_text('## en\n- A.\n', encoding='utf-8')
        self.changelog('en-US').parent.mkdir(parents=True)
        self.changelog('en-US').write_text('published\n', encoding='utf-8')
        result = self.run_tool()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('exists', result.stderr)
        self.assertEqual(self.changelog('en-US').read_text(encoding='utf-8'), 'published\n')
        result = self.run_tool('--version-code', str(self.code + 1), '--keep')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.changelog('en-US', self.code + 1).read_text(encoding='utf-8'), '• A.\n')
        self.assertTrue((self.notes / 'x.md').exists())
        result = self.run_tool('--force')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.changelog('en-US').read_text(encoding='utf-8'), '• A.\n')
        self.assertFalse((self.notes / 'x.md').exists())


class ServiceInputs(unittest.TestCase):
    """service_inputs.py: a change to what goes into butterpollo-service.exe
    comes with a new version of the service."""

    def setUp(self):
        sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
        import service_inputs
        self.tool = service_inputs
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = pathlib.Path(self.temp.name)
        for name in ('rust/service/Cargo.toml', 'rust/service/src/main.rs', 'rust/core/src/update_recovery.rs',
                     'rust/assets/version_info.rs'):
            target = self.root / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, target)

    def bump(self, version):
        manifest = self.root / 'rust/service/Cargo.toml'
        text = manifest.read_text(encoding='utf-8')
        manifest.write_text(re.sub(r'(?m)^version = "[^"]+"', f'version = "{version}"', text, count=1),
                            encoding='utf-8', newline='')

    def test_the_repository_records_the_service_as_it_is(self):
        self.assertEqual(self.tool.problems(), [])

    def test_a_change_needs_a_new_version(self):
        current = self.tool.version(self.root)
        self.assertIsNone(self.tool.update(self.root))
        self.assertEqual(self.tool.problems(self.root), [])
        with open(self.root / 'rust/service/src/main.rs', 'a', encoding='utf-8', newline='') as file:
            file.write('// changed\n')
        problem, = self.tool.problems(self.root)
        self.assertIn('its version did not', problem)
        self.assertIn('already recorded', self.tool.update(self.root))
        self.bump('9.0.0')
        self.assertIn('9.0.0 of the service is not recorded', self.tool.problems(self.root)[0])
        self.assertIsNone(self.tool.update(self.root))
        self.assertEqual(self.tool.problems(self.root), [])
        self.assertEqual([entry[0] for entry in self.tool.recorded(self.root)], [current, '9.0.0'])
        # Back to the old files under the old version is a version recorded twice.
        record = self.root / 'rust/service/inputs.txt'
        with open(record, 'a', encoding='utf-8', newline='') as file:
            file.write(' '.join(self.tool.recorded(self.root)[0]) + '\n')
        self.assertIn('more than once', self.tool.problems(self.root)[0])

    def test_shared_inputs_count_and_build_output_line_ends_and_docs_do_not(self):
        before = self.tool.digest(self.root)
        main = self.root / 'rust/service/src/main.rs'
        main.write_bytes(main.read_bytes().replace(b'\r\n', b'\n').replace(b'\n', b'\r\n'))
        for name in ('rust/service/target/release/butterpollo-service.exe', 'rust/service/README.md',
                     'rust/service/inputs.txt'):
            (self.root / name).parent.mkdir(parents=True, exist_ok=True)
            (self.root / name).write_text('x', encoding='utf-8')
        self.assertEqual(self.tool.digest(self.root), before)
        with open(self.root / 'rust/assets/version_info.rs', 'a', encoding='utf-8') as file:
            file.write('// changed\n')
        self.assertNotEqual(self.tool.digest(self.root), before)

    def test_every_file_the_service_compiles_counts(self):
        # A core file the service includes with #[path] is the service's code.
        inputs = set(self.tool.files(ROOT))
        sources = (ROOT / 'rust/service/src').glob('*.rs')
        included = [(source.parent / path).resolve().relative_to(ROOT).as_posix()
                    for source in sources
                    for path in re.findall(r'#\[path = "([^"]+)"\]', source.read_text(encoding='utf-8'))]
        self.assertIn('rust/core/src/update_recovery.rs', included)
        self.assertLessEqual(set(included), inputs)
        with open(self.root / 'rust/core/src/update_recovery.rs', 'a', encoding='utf-8') as file:
            before = self.tool.digest(self.root)
            file.write('// changed\n')
        self.assertNotEqual(self.tool.digest(self.root), before)

    def test_the_release_build_and_the_rule_name_the_same_files(self):
        # rust/build.ps1 builds the service with its own script, and the
        # release README states the rule.
        build = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        self.assertIn(r"rust\service\build.ps1", build)
        readme = (ROOT / 'rust/release/README.md').read_text(encoding='utf-8')
        self.assertIn('service_inputs.py --update', readme)

    def test_the_packaged_pages_link_nothing_the_package_lacks(self):
        # The install folder has the notes and the measurements, not the pages they link to.
        build = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        pages = re.search(r"foreach \(\$page in ([^)]+)\)", build)[1].replace("'", '').split(', ')
        pattern, link = re.search(r"\$text -replace '([^']+)', '([^']+)'", build).groups()
        base = '](https://github.com/RamazanKara/Rubylight/blob/main/'
        self.assertEqual(link, base + 'rust/')
        for page in pages:
            source = (ROOT / 'rust' / page).read_text(encoding='utf-8')
            packaged = re.sub(pattern, lambda _: link, source)
            for target in re.findall(r'\]\((?!https?:|#)([^)#\s]+)', packaged):
                self.assertIn(target, pages, page)
            for target in re.findall(re.escape(link) + r'([^)#\s]+)', packaged):
                self.assertTrue((ROOT / 'rust' / target).exists(), f'{page}: {target}')

    def test_build_script_loops_never_reuse_a_parameter_name(self):
        # PowerShell names are case-insensitive: `foreach ($package ...)` in
        # rust/build.ps1 assigned to its [switch]$Package and stopped packaging.
        build = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        param = re.search(r'^param\s*\((.*?)^\)', build, re.S | re.M | re.I)
        self.assertIsNotNone(param)
        names = {n.lower() for n in re.findall(r'\$(\w+)', param.group(1))}
        loops = {n.lower() for n in re.findall(r'foreach\s*\(\s*\$(\w+)\s+in\b', build, re.I)}
        self.assertIn('package', names)
        self.assertEqual(loops & names, set())

    def test_the_build_script_counts_and_the_toolchain_and_cargo_configuration_do_not(self):
        inputs = self.tool.files(ROOT)
        self.assertIn('rust/service/build.ps1', inputs)
        self.assertNotIn('rust-toolchain.toml', inputs)
        self.assertNotIn('.cargo/config.toml', inputs)
        # build.ps1 names the toolchain and sets the linker and every flag, which
        # override those files; a setting it does not override (a [profile], say)
        # would change the file unnoticed.
        script = (ROOT / 'rust/service/build.ps1').read_text(encoding='utf-8')
        self.assertIn('& cargo $Toolchain build', script)
        self.assertIn('$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $linker', script)
        self.assertIn('$env:CARGO_ENCODED_RUSTFLAGS = ', script)
        config = (ROOT / '.cargo/config.toml').read_text(encoding='utf-8')
        self.assertLessEqual(self.tool.config_keys(config), self.tool.OVERRIDDEN_CONFIG)
        self.assertEqual(self.tool.config_keys('[profile.release]\nlto = false\n[target.x86_64-pc-windows-gnu]\n'
                                               'linker = "gcc"\n'),
                         {('profile', 'release', 'lto'), ('target', 'x86_64-pc-windows-gnu', 'linker')})
        self.assertFalse(list((ROOT / 'rust').glob('.cargo/config*')) + list((ROOT / 'rust/service').glob('.cargo/*')))

    def test_the_build_script_gives_the_callers_environment_back(self):
        # Run in the caller's shell, a failed build (a toolchain that does not
        # exist) leaves the flags it cleared as they were, and sets none.
        shell = shutil.which('pwsh') or shutil.which('powershell')
        if not shell:
            self.skipTest('no PowerShell')
        script = ROOT / 'rust/service/build.ps1'
        command = textwrap.dedent(f'''\
            $env:RUSTFLAGS = '-Clinker=lld'; $env:CARGO_PROFILE_RELEASE_LTO = 'false'
            Remove-Item Env:CARGO_ENCODED_RUSTFLAGS, Env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER -ErrorAction SilentlyContinue
            try {{ & '{script}' -TargetDirectory '{self.root}' -Toolchain '+rubylight-missing' *> $null }} catch {{ }}
            "$env:RUSTFLAGS|$env:CARGO_PROFILE_RELEASE_LTO|$env:CARGO_ENCODED_RUSTFLAGS|$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER|$((Get-Location).Path)"
            ''')
        result = subprocess.run([shell, '-NoProfile', '-NonInteractive', '-Command', command], cwd=self.root,
                                capture_output=True, text=True, timeout=120)
        # The location may come back as the long or the 8.3 form of the temp
        # folder (C:\Users\RUNNER~1 on GitHub's runners).
        flags, _, location = result.stdout.strip().rpartition('|')
        self.assertEqual(flags, '-Clinker=lld|false||', result.stderr)
        self.assertEqual(os.path.realpath(location), os.path.realpath(self.root), result.stderr)


def version_resource(version, padding=b''):
    """An executable's bytes with a version information String for
    ProductVersion, as the resource compiler lays it out."""
    key = 'ProductVersion\0'.encode('utf-16-le')
    value = f'{version}\0'.encode('utf-16-le')
    header = len(key) + 6
    pad = b'\0' * ((-header) % 4)
    string = (header + len(pad) + len(value)).to_bytes(2, 'little') + (len(value) // 2).to_bytes(2, 'little') + \
        (1).to_bytes(2, 'little') + key + pad + value
    return b'MZ' + b'\0' * 62 + padding + 'FileVersion\0'.encode('utf-16-le') + b'\0\0' + string + b'\0' * 16


class PreviousService(unittest.TestCase):
    """previous_service.py: a package ships the previous release's service
    while the service's version is unchanged."""

    def setUp(self):
        sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
        import previous_service
        self.tool = previous_service
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = pathlib.Path(self.temp.name)

    def previous(self, version, data=b'old'):
        return self.tool.Previous('v3.2.1', version, self.tool.sha256(data), data)

    def test_the_same_version_reuses_another_ships_the_fresh_build(self):
        fresh = self.tool.sha256(b'old')
        same = self.tool.choose('1.0.0', fresh, self.previous('1.0.0'))
        self.assertTrue(same.reuse)
        self.assertIsNone(same.warning)
        # A toolchain that changed a byte: the old file still ships, with both hashes said.
        drifted = self.tool.choose('1.0.0', self.tool.sha256(b'new'), self.previous('1.0.0'))
        self.assertTrue(drifted.reuse)
        self.assertIn(self.tool.sha256(b'new'), drifted.warning)
        self.assertIn(fresh, drifted.warning)
        self.assertFalse(self.tool.choose('1.1.0', fresh, self.previous('1.0.0')).reuse)
        # Releases before the service had its own version carry the release's.
        self.assertFalse(self.tool.choose('1.0.0', fresh, self.previous('3.2.1')).reuse)
        self.assertFalse(self.tool.choose('1.0.0', fresh, self.previous(None)).reuse)
        self.assertFalse(self.tool.choose('1.0.0', fresh, None).reuse)

    def test_the_previous_release_is_the_highest_version_below_this_one(self):
        releases = [{'tag_name': tag, 'draft': draft} for tag, draft in (
            ('v3.3.0', True), ('v2.6.9', False), ('v3.2.1', False), ('v3.3.0-rc.1', False), ('v3.3.0-beta.2', False),
            ('v3.2.0', False), ('nightjar-4.0.0', False))]
        tag = lambda current: (self.tool.previous_release(releases, current) or {}).get('tag_name')
        self.assertEqual(tag('3.3.0'), 'v3.3.0-rc.1')
        self.assertEqual(tag('3.3.0-rc.2'), 'v3.3.0-rc.1')
        # Never a beta, which may be deleted during the download.
        self.assertEqual(tag('3.3.0-rc.1'), 'v3.2.1')
        # A run again for a release already out takes the one before it.
        self.assertEqual(tag('3.2.1'), 'v3.2.0')
        self.assertEqual(tag('2.6.10'), 'v2.6.9')
        self.assertIsNone(tag('2.0.0'))
        # An old release candidate ships no windows-x64 zip and is passed over.
        releases.append({'tag_name': 'v3.3.0-rc.2', 'draft': False, 'prerelease': True,
                         'assets': [{'name': 'rubylight-rc-3.3.0-rc.2-x64.zip'}, {'name': 'SHA256SUMS'}]})
        self.assertEqual(tag('3.3.0'), 'v3.3.0-rc.1')
        self.assertEqual(self.tool.checksums('ab12  rubylight-3.2.1-windows-x64.zip\nCD34 *SHA\n'),
                         {'rubylight-3.2.1-windows-x64.zip': 'ab12', 'SHA': 'cd34'})

    def test_the_product_version_is_read_from_the_version_information(self):
        for padding in (b'', b'\0', b'\0\0', b'\0\0\0'):
            with self.subTest(padding=len(padding)):
                self.assertEqual(self.tool.product_version(version_resource('1.0.0', padding)), '1.0.0')
        self.assertEqual(self.tool.product_version(version_resource('3.3.0-rc.1')), '3.3.0-rc.1')
        self.assertIsNone(self.tool.product_version(b'MZ' + b'\0' * 100))

    def release(self, service=None, tamper=False):
        """A published release v3.2.1 in a folder, its zip holding `service`."""
        folder = self.root / 'published'
        folder.mkdir(exist_ok=True)
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, 'w') as package:
            package.writestr('butterpollo.exe', b'host')
            if service is not None:
                package.writestr('butterpollo-service.exe', service)
        data = archive.getvalue()
        name = 'rubylight-3.2.1-windows-x64.zip'
        (folder / name).write_bytes(data + (b'x' if tamper else b''))
        (folder / 'SHA256SUMS').write_text(f'{hashlib.sha256(data).hexdigest()}  {name}\n', encoding='utf-8')
        return [{'tag_name': 'v3.2.1', 'draft': False, 'assets': [
            {'name': file.name, 'browser_download_url': file.as_uri()} for file in folder.iterdir()]}]

    def run_tool(self, releases, *extra):
        exe = self.root / 'butterpollo-service.exe'
        exe.write_bytes(version_resource('1.0.0', b'fresh'))
        def fetch(repository):
            if isinstance(releases, Exception):
                raise releases
            return releases
        def download(url, path):
            shutil.copyfile(urllib.request.url2pathname(url.removeprefix('file:')), path)
        stderr = io.StringIO()
        with mock.patch.object(self.tool, 'fetch_releases', fetch), mock.patch.object(self.tool, 'download', download), \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(stderr):
            code = self.tool.main(['--exe', str(exe), '--cache', str(self.root / 'cache'), '--service-version', '1.0.0',
                                   '--release', '3.3.0', *extra])
        return code, exe.read_bytes(), stderr.getvalue()

    def test_a_package_takes_the_checked_service_of_the_previous_release(self):
        old = version_resource('1.0.0', b'old')
        code, shipped, warnings = self.run_tool(self.release(old))
        self.assertEqual((code, shipped), (0, old))
        self.assertIn(hashlib.sha256(old).hexdigest(), warnings)
        # Another version, no service in the zip, no earlier release: the fresh build.
        fresh = version_resource('1.0.0', b'fresh')
        for releases in (self.release(version_resource('3.2.1')), self.release(None), []):
            self.assertEqual(self.run_tool(releases)[:2], (0, fresh))
        # A zip that does not match SHA256SUMS fails the package.
        code, shipped, warnings = self.run_tool(self.release(old, tamper=True))
        self.assertEqual((code, shipped), (1, fresh))
        self.assertIn('SHA256SUMS says', warnings)
        # Without network, a local build keeps the fresh one; CI fails.
        offline = urllib.error.URLError('no network')
        self.assertEqual(self.run_tool(offline)[:2], (0, fresh))
        self.assertEqual(self.run_tool(offline, '--required')[:2], (1, fresh))

    def test_the_release_build_runs_it_and_ci_requires_it(self):
        build = (ROOT / 'rust/build.ps1').read_text(encoding='utf-8')
        self.assertIn(r"rust\release\previous_service.py", build)
        self.assertIn("if ($env:GITHUB_ACTIONS -eq 'true') { $previousService += '--required' }", build)
        self.assertIn("$previousService += '--releases', $env:BUTTERPOLLO_RELEASES_JSON", build)
        # CI reads the release list with the run's token before the build,
        # which gets no token.
        workflow = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        steps = dict(re.findall(r'(?ms)^      - name: ([^\n]+)\n(.*?)(?=^      - |\Z)', workflow))
        self.assertIn('GH_TOKEN: ${{ github.token }}', steps['List releases'])
        self.assertIn('BUTTERPOLLO_RELEASES_JSON=', steps['List releases'])
        self.assertNotIn('GH_TOKEN', steps['Build and package Rust'])
        self.assertLess(workflow.index('- name: List releases'), workflow.index('- name: Build and package Rust'))

    def test_a_release_list_read_before_is_used(self):
        old = version_resource('1.0.0', b'old')
        listing = self.root / 'releases.json'
        listing.write_text(json.dumps(self.release(old)), encoding='utf-8')
        self.assertEqual(self.run_tool(RuntimeError('fetched'), '--releases', str(listing))[:2], (0, old))

    def test_fetch_releases_paginates_past_100_and_required_fails_without_previous(self):
        pages = [
            [{'tag_name': f'v6.4.0-rc.{i}', 'prerelease': True} for i in range(100)],
            [{'tag_name': 'v6.3.9', 'draft': False}],
        ]
        seen_urls = []

        class Resp:
            def __init__(self, payload):
                self.payload = payload
            def __enter__(self):
                return self
            def __exit__(self, *_a):
                pass
            def read(self):
                return json.dumps(self.payload).encode()

        def fake_open(req, timeout=60):
            seen_urls.append(req.full_url)
            page = int(re.search(r'[?&]page=(\d+)', req.full_url)[1])
            return Resp(pages[page - 1])

        with mock.patch.object(urllib.request, 'urlopen', fake_open):
            got = self.tool.fetch_releases('owner/repo')
        self.assertEqual(len(got), 101)
        self.assertEqual(len(seen_urls), 2)

        fresh = version_resource('1.0.0', b'fresh')
        rc_only = [{'tag_name': 'v3.3.0-rc.1', 'draft': False, 'prerelease': True,
                    'assets': [{'name': 'rubylight-rc-3.3.0-rc.1-x64.zip'}]}]
        for empty in ([], rc_only):
            code, shipped, err = self.run_tool(empty, '--required')
            self.assertEqual((code, shipped), (1, fresh), err)
            self.assertIn('no earlier release', err)
        workflow = (ROOT / '.github/workflows/rust-windows.yml').read_text(encoding='utf-8')
        steps = dict(re.findall(r'(?ms)^      - name: ([^\n]+)\n(.*?)(?=^      - |\Z)', workflow))
        self.assertIn('--paginate --slurp', steps['List releases'])
        self.assertNotIn('--jq', steps['List releases'])
        self.assertIn('-windows-x64', steps['List releases'])
