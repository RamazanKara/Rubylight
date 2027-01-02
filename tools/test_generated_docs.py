"""Tests for the TOML host settings catalog and tools/generated_docs.py codegen."""
import pathlib, re, shutil, subprocess, sys, tempfile, tomllib, unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import generated_docs  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[1]
HOST_DOCS = [d for d in generated_docs.DOCS if d.render is not None]
NIGHTJAR_DOCS = [
    d for d in generated_docs.DOCS
    if d.render is None and generated_docs.NIGHTJAR_SETTINGS_TOML in d.inputs
]


class HostSettingsCodegen(unittest.TestCase):
    def test_catalog_parses_with_unique_keys_and_valid_references(self):
        cat = generated_docs.load_catalog(ROOT)
        settings = cat['setting']
        keys = [s['key'] for s in settings]
        self.assertEqual(len(keys), len(set(keys)), 'duplicate setting keys in settings.toml')
        self.assertGreaterEqual(len(keys), 200)
        by_key = cat['_by_key']
        for key in cat['rust']['override_order']:
            self.assertTrue(by_key[key].get('override_allowed'), key)
        for key in cat['rust']['restart_order']:
            self.assertTrue(by_key[key].get('restart'), key)
        for key in cat['rust']['settings_30_order']:
            self.assertTrue(by_key[key].get('settings_30'), key)
        for sec in cat['docs']['sections']:
            for key in sec['keys']:
                self.assertIn(key, by_key, key)
        generated_docs.validate_docs_sections(cat)

    def test_validate_docs_sections_rejects_missing_or_overlapping_keys(self):
        cat = generated_docs.load_catalog(ROOT)
        missing_cat = {
            '_by_key': cat['_by_key'],
            'docs': {
                'sections': cat['docs']['sections'],
                'outside_console': cat['docs']['outside_console'][:-1],
            },
        }
        with self.assertRaisesRegex(ValueError, 'missing from docs.sections'):
            generated_docs.validate_docs_sections(missing_cat)

        dup_key = cat['docs']['outside_console'][0]
        overlap_cat = {
            '_by_key': cat['_by_key'],
            'docs': {
                'sections': [
                    *cat['docs']['sections'],
                    {'heading': '### Extra', 'keys': [dup_key]},
                ],
                'outside_console': cat['docs']['outside_console'],
            },
        }
        with self.assertRaisesRegex(ValueError, 'both docs.sections and docs.outside_console'):
            generated_docs.validate_docs_sections(overlap_cat)

        self.assertNotIn('stream_mic', cat['rust']['restart_order'])
        self.assertFalse(cat['_by_key']['stream_mic'].get('restart', False))

    def test_pending_native_listener_is_absent_from_the_players_guide(self):
        cat = generated_docs.load_catalog(ROOT)
        guide = (ROOT / 'docs/settings.md').read_text(encoding='utf-8')
        self.assertNotIn('`native_connection`', generated_docs.render_config_doc(cat, guide))
        cat['_by_key']['native_connection']['pending'] = False
        self.assertIn('`native_connection`', generated_docs.render_config_doc(cat, guide))

    def test_generated_files_are_current_lf_and_headed(self):
        stale = generated_docs.run_all(check=True, docs=HOST_DOCS, root=ROOT)
        self.assertEqual(stale, [], f'stale generated files: {stale}')
        for doc in HOST_DOCS:
            raw = (ROOT / doc.path).read_bytes()
            self.assertNotIn(b'\r\n', raw, f'{doc.path} has CRLF line endings')
            text = raw.decode('utf-8')
            if doc.path.endswith('.rs'):
                self.assertTrue(text.startswith('//! '), f'{doc.path} missing //! module header')

    def test_check_detects_staleness_without_mutating_and_regen_fixes_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            # Copy both settings.toml files (+ settings.d/) and all generated targets into temp worktree.
            for toml in (generated_docs.SETTINGS_TOML, generated_docs.NIGHTJAR_SETTINGS_TOML):
                (root / toml).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / toml, root / toml)
                src_dir = (ROOT / toml).with_name('settings.d')
                if src_dir.is_dir():
                    shutil.copytree(src_dir, (root / toml).with_name('settings.d'))
            for doc in HOST_DOCS:
                dst = root / doc.path
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / doc.path, dst)

            self.assertEqual(generated_docs.run_all(check=True, docs=HOST_DOCS, root=root), [])

            # Tamper with one generated web schema file and docs/settings.md.
            tampered_ts = root / 'rust/web/src/lib/schema/tiers.gen.ts'
            bad_ts = tampered_ts.read_text(encoding='utf-8') + '// drift\n'
            tampered_ts.write_text(bad_ts, encoding='utf-8', newline='\n')

            tampered_md = root / 'docs/settings.md'
            bad_md = tampered_md.read_text(encoding='utf-8').replace('### This PC', '### Stale PC', 1)
            tampered_md.write_text(bad_md, encoding='utf-8', newline='\n')

            stale = generated_docs.run_all(check=True, docs=HOST_DOCS, root=root)
            self.assertEqual(sorted(stale), ['docs/settings.md', 'rust/web/src/lib/schema/tiers.gen.ts'])
            # --check must leave files untouched.
            self.assertEqual(tampered_ts.read_text(encoding='utf-8'), bad_ts)
            self.assertEqual(tampered_md.read_text(encoding='utf-8'), bad_md)

            # Regenerating restores exact parity and is idempotent.
            fixed = generated_docs.run_all(check=False, docs=HOST_DOCS, root=root)
            self.assertEqual(sorted(fixed), ['docs/settings.md', 'rust/web/src/lib/schema/tiers.gen.ts'])
            self.assertEqual(generated_docs.run_all(check=True, docs=HOST_DOCS, root=root), [])
            self.assertEqual(tampered_ts.read_bytes(), (ROOT / 'rust/web/src/lib/schema/tiers.gen.ts').read_bytes())
            self.assertEqual(tampered_md.read_bytes(), (ROOT / 'docs/settings.md').read_bytes())

    def test_every_setting_is_read_by_the_host(self):
        """A key only the console, a list or a test knows is a switch that does nothing."""
        files = subprocess.run(
            ['git', 'ls-files', 'rust'], cwd=ROOT, capture_output=True, text=True, check=True,
        ).stdout.split()
        sources = []
        for name in files:
            if (not name.endswith('.rs') or '/tests/' in name or name.endswith('tests.rs')
                    or name.startswith('rust/probes/') or name.endswith(('_gen.rs', 'retired/fold.rs'))):
                continue
            text = (ROOT / name).read_text(encoding='utf-8')
            text = re.split(r'#\[cfg\(test\)\]\s*(?:pub(?:\(\w+\))? )?mod \w+ \{', text)[0]
            # The lists of keys name settings without reading them.
            text = re.sub(r'const (?:RESTART_KEYS|CLAMPED|AFTER_STREAM)\b.*?\];', '', text, flags=re.S)
            sources.append(re.sub(r'^\s*//.*$', '', text, flags=re.M))
        host = '\n'.join(sources)
        literals = set(re.findall(r'"([a-z][a-z0-9_]*)"', host))
        calls = set(re.findall(r'\.(\w+)\(\)', host))
        cat = generated_docs.load_catalog(ROOT)
        read = set(literals)
        for entry in cat['setting']:
            acc = entry.get('rust_accessor')
            if acc and acc['method'] in calls:
                read.add(entry['key'])
        # The folded settings are read by the name of their constant.
        folds = (ROOT / 'rust/core/config/src/config/retired/fold.rs').read_text(encoding='utf-8')
        for constant, key in re.findall(r'const (\w+): &str = "(\w+)";', folds):
            if re.search(rf'(?:get|integer|boolean|contains_key)\((?:\w+::)*{constant}\b', host):
                read.add(key)
        # rust/core/session/src/library.rs builds a launcher's two keys from its prefix.
        self.assertIn('format!("library_{prefix}_enabled")', host)
        self.assertIn('name("exclude_games")', host)
        for launcher in ('epic', 'battlenet', 'microsoft', 'ea', 'ubisoft', 'gog'):
            self.assertIn(launcher, literals)
            read |= {f'library_{launcher}_enabled', f'{launcher}_exclude_games'}
        keys = {s['key'] for s in generated_docs.load_catalog(ROOT)['setting']}
        self.assertEqual(sorted(keys - read), [], 'settings no host code reads')

    def test_every_choice_and_bounded_number_is_checked_on_save(self):
        """Unchecked, a value out of range is stored and the host silently uses another one."""
        cat = generated_docs.load_catalog(ROOT)
        checks = (ROOT / 'rust/core/session/src/config_ext.rs').read_text(encoding='utf-8')
        checks += (ROOT / 'rust/core/input-policy/src/couch_menu/chord.rs').read_text(encoding='utf-8')
        checks += (ROOT / 'rust/core/input-policy/src/audio_haptics.rs').read_text(encoding='utf-8')
        checks += (ROOT / 'rust/core/media-policy/src/encoder_policy.rs').read_text(encoding='utf-8')
        # Named by a constant there.
        named = {'stream_preset', 'background_mode'}
        for setting in cat['setting']:
            key, control = setting['key'], setting.get('control', {})
            if control.get('kind') not in ('select', 'number', 'flags'):
                continue
            with self.subTest(key=key):
                self.assertIn('validate', setting, 'add validate to the catalog entry')
                validate = setting['validate']
                if validate['kind'] == 'host':
                    self.assertTrue(key in named or f'"{key}"' in checks, 'nothing checks it')
                elif validate['kind'] in ('int_range', 'zero_or_range') and control['kind'] == 'number':
                    # The control offers what a save accepts; an open end has no maximum.
                    self.assertGreaterEqual(control['min'], 0 if validate['kind'] == 'zero_or_range' else validate['min'])
                    if 'max' in control:
                        self.assertEqual(control['max'], validate['max'])
                elif validate['kind'] == 'select':
                    self.assertEqual(control['kind'], 'select')
                    default = str(setting['default'])
                    choices, _ = generated_docs.select_choices(cat, setting)
                    self.assertTrue(default == '' or default in choices, 'the default is no choice')

    def test_catalog_parses_with_stdlib_tomllib_directly(self):
        parsed = generated_docs.read_split_toml(ROOT / generated_docs.SETTINGS_TOML)
        self.assertIn('setting', parsed)
        self.assertIn('retired', parsed)
        self.assertIn('web', parsed)
        self.assertIn('docs', parsed)


class NightjarSettingsCodegen(unittest.TestCase):
    def test_nightjar_targets_are_registered_current_lf_and_headed(self):
        expected = {
            'client/docs/settings.md',
            'client/app/src/main/java/com/limelight/preferences/SettingsCatalogGen.java',
        }
        self.assertEqual({d.path for d in NIGHTJAR_DOCS}, expected)
        stale = generated_docs.run_all(check=True, docs=NIGHTJAR_DOCS, root=ROOT)
        self.assertEqual(stale, [], f'stale Nightjar generated targets: {stale}')
        for doc in NIGHTJAR_DOCS:
            raw = (ROOT / doc.path).read_bytes()
            self.assertNotIn(b'\r\n', raw, f'{doc.path} has CRLF line endings')
            text = raw.decode('utf-8')
            if doc.path.endswith('.rs'):
                self.assertTrue(text.startswith('//! '), f'{doc.path} missing //! module header')
            if doc.path.endswith('.java'):
                self.assertIn('/**\n', text.split('public class', 1)[0], f'{doc.path} missing Javadoc header')

    def test_nightjar_token_check_reports_only_actually_stale_target(self):
        token_docs = [d for d in generated_docs.DOCS if generated_docs._is_nightjar_tokens_doc(d)]
        self.assertEqual(len(token_docs), 2)
        self.assertIn('client/app/src/main/res/drawable/ic_home_nightjar.xml', [d.path for d in token_docs])
        fake_out = subprocess.CompletedProcess(
            args=[],
            returncode=1,
            stdout='stale: app/src/main/res/values/design_tokens.xml (run python scripts/gen_design_tokens.py)\n',
            stderr='',
        )
        with mock.patch.object(generated_docs.subprocess, 'run', return_value=fake_out) as run_mock:
            stale = generated_docs.run_all(check=True, docs=token_docs, root=ROOT)
        self.assertEqual(run_mock.call_count, 1)
        self.assertEqual(stale, ['client/app/src/main/res/values/design_tokens.xml'])


class ListMergeAndFragmentFolding(unittest.TestCase):
    def test_list_merge_merges_prepended_credits_and_table_rows_without_conflict(self):
        import list_merge  # noqa: E402

        with tempfile.TemporaryDirectory() as tmp:
            tdir = pathlib.Path(tmp)
            # 1. Prepend-only NOTICE / THIRD_PARTY.md merge.
            base = tdir / 'base.md'
            ours = tdir / 'ours.md'
            theirs = tdir / 'theirs.md'
            base.write_text('# Third-party code\n\nExisting entry.\n', encoding='utf-8', newline='\n')
            ours.write_text('# Third-party code\n\n2027-01-02 Ours credit.\n\nExisting entry.\n', encoding='utf-8', newline='\n')
            theirs.write_text('# Third-party code\n\n2027-01-02 Theirs credit.\n\nExisting entry.\n', encoding='utf-8', newline='\n')
            self.assertEqual(list_merge.merge_files(str(base), str(ours), str(theirs), name='rust/THIRD_PARTY.md'), 0)
            merged = ours.read_text(encoding='utf-8')
            self.assertIn('2027-01-02 Ours credit.', merged)
            self.assertIn('2027-01-02 Theirs credit.', merged)
            self.assertTrue(merged.endswith('Existing entry.\n'))

            # Two different credits that both link back to this project are still two credits.
            own = 'for Rubylight (https://github.com/RamazanKara/Rubylight).'
            base.write_text('Existing notice.\n', encoding='utf-8', newline='\n')
            ours.write_text(f'2027-01-01 — `a.rs` from https://example.org/one {own}\n\nExisting notice.\n', encoding='utf-8', newline='\n')
            theirs.write_text(f'2027-01-02 — `b.rs` from https://example.org/two {own}\n\nExisting notice.\n', encoding='utf-8', newline='\n')
            self.assertEqual(list_merge.merge_files(str(base), str(ours), str(theirs), name='NOTICE'), 0)
            self.assertIn('/one', ours.read_text(encoding='utf-8'))
            self.assertIn('/two', ours.read_text(encoding='utf-8'))

            # 2. Markdown table row merge in code-map.md (both sides append different rows).
            base.write_text('## Where to start\n\n| Area | Start |\n| --- | --- |\n| Audio | audio.rs |\n', encoding='utf-8', newline='\n')
            ours.write_text('## Where to start\n\n| Area | Start |\n| --- | --- |\n| Audio | audio.rs |\n| Feature A | a.rs |\n', encoding='utf-8', newline='\n')
            theirs.write_text('## Where to start\n\n| Area | Start |\n| --- | --- |\n| Audio | audio.rs |\n| Feature B | b.rs |\n', encoding='utf-8', newline='\n')
            self.assertEqual(list_merge.merge_files(str(base), str(ours), str(theirs), name='docs/code-map.md'), 0)
            merged = ours.read_text(encoding='utf-8')
            self.assertIn('| Feature A | a.rs |', merged)
            self.assertIn('| Feature B | b.rs |', merged)

            # 3. Conflicting edit to the exact same row returns exit 1 with conflict markers.
            ours.write_text('## Where to start\n\n| Area | Start |\n| --- | --- |\n| Audio | audio_a.rs |\n', encoding='utf-8', newline='\n')
            theirs.write_text('## Where to start\n\n| Area | Start |\n| --- | --- |\n| Audio | audio_b.rs |\n', encoding='utf-8', newline='\n')
            self.assertEqual(list_merge.merge_files(str(base), str(ours), str(theirs), name='docs/code-map.md'), 1)
            self.assertIn('<<<<<<< ours', ours.read_text(encoding='utf-8'))

            # 4. Overlapping credit edit (same URL/path, different date) conflicts instead of silently duplicating.
            base.write_text('Existing notice.\n', encoding='utf-8', newline='\n')
            ours.write_text('2027-01-01 — Port from https://example.org/proj (`a.rs`).\n\nExisting notice.\n', encoding='utf-8', newline='\n')
            theirs.write_text('2027-01-02 — Port from https://example.org/proj (`a.rs`).\n\nExisting notice.\n', encoding='utf-8', newline='\n')
            self.assertEqual(list_merge.merge_files(str(base), str(ours), str(theirs), name='NOTICE'), 1)
            self.assertIn('<<<<<<< ours', ours.read_text(encoding='utf-8'))

            # 5. Escaped pipe in first column is not split by _row_key.
            self.assertEqual(list_merge._row_key('| `a\\|b` | summary |'), '`a\\|b`')

    def test_fold_fragments_check_is_read_only_and_deduplicates_credits(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / 'NOTICE').write_text('Old notice.\n', encoding='utf-8', newline='\n')
            (root / 'rust').mkdir(parents=True)
            (root / 'rust/THIRD_PARTY.md').write_text('# Third-party code\n\nOld credit.\n', encoding='utf-8', newline='\n')
            (root / 'docs').mkdir(parents=True)
            (root / 'docs/code-map.md').write_text(
                '## Where to start\n\n| Area | Start |\n| --- | --- |\n| Audio | a.rs |\n',
                encoding='utf-8',
                newline='\n',
            )
            (root / 'docs/credits.d').mkdir(parents=True)
            (root / 'docs/credits.d/feat.toml').write_text(
                'date = "2027-01-02"\nnotice = "2027-01-02 — New notice."\nthird_party = "On 2027-01-02 new credit."\n',
                encoding='utf-8',
                newline='\n',
            )
            (root / 'docs/code-map.d').mkdir(parents=True)
            (root / 'docs/code-map.d/feat.toml').write_text(
                'target = "docs/code-map.md"\nsection = "## Where to start"\nrow = "| New | new.rs |"\n',
                encoding='utf-8',
                newline='\n',
            )
            self.assertEqual(generated_docs.validate_fragments(root), [])
            self.assertEqual(len(generated_docs.unfolded_fragments(root)), 2)

            # `fold-fragments --check` MUST fail when unfolded fragments exist AND MUST NOT write to NOTICE!
            with mock.patch.object(generated_docs, 'ROOT', root):
                rc = generated_docs.main(['fold-fragments', '--check'])
            self.assertEqual(rc, 1)
            self.assertEqual((root / 'NOTICE').read_text(encoding='utf-8'), 'Old notice.\n')
            self.assertEqual((root / 'rust/THIRD_PARTY.md').read_text(encoding='utf-8'), '# Third-party code\n\nOld credit.\n')

            # Folding writes once and deletes fragments; folding a duplicate credit skips it cleanly.
            changed, consumed = generated_docs.fold_fragments(root, remove=True)
            self.assertEqual(sorted(changed), ['NOTICE', 'docs/code-map.md', 'rust/THIRD_PARTY.md'])
            self.assertEqual(len(consumed), 2)
            self.assertIn('2027-01-02 — New notice.', (root / 'NOTICE').read_text(encoding='utf-8'))
            self.assertIn('On 2027-01-02 new credit.', (root / 'rust/THIRD_PARTY.md').read_text(encoding='utf-8'))
            self.assertIn('| New | new.rs |', (root / 'docs/code-map.md').read_text(encoding='utf-8'))
            self.assertFalse((root / 'docs/credits.d/feat.toml').exists())

            # Re-adding the same credit block does not duplicate it in NOTICE.
            (root / 'docs/credits.d/dup.toml').write_text(
                'date = "2027-01-02"\nnotice = "2027-01-02 — New notice."\n',
                encoding='utf-8',
                newline='\n',
            )
            changed2, _ = generated_docs.fold_fragments(root, remove=True)
            self.assertEqual(changed2, [])
            self.assertEqual((root / 'NOTICE').read_text(encoding='utf-8').count('2027-01-02 — New notice.'), 1)

            # Now `--check` passes with exit 0.
            with mock.patch.object(generated_docs, 'ROOT', root):
                self.assertEqual(generated_docs.main(['fold-fragments', '--check']), 0)

    def test_single_topic_file_setting_needs_no_base_settings_toml_edit(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            for toml in (generated_docs.SETTINGS_TOML, generated_docs.NIGHTJAR_SETTINGS_TOML):
                (root / toml).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / toml, root / toml)
                src_dir = (ROOT / toml).with_name('settings.d')
                if src_dir.is_dir():
                    shutil.copytree(src_dir, (root / toml).with_name('settings.d'))
            topic = root / 'rust/core/config/settings.d/03-video-stream.toml'
            topic.write_text(
                topic.read_text(encoding='utf-8')
                + '\n[[setting]]\n'
                'key = "demo_single_file_setting"\n'
                'part = "video_stream"\n'
                'category = "video"\n'
                'group = "Picture"\n'
                'type = "bool"\n'
                'default = false\n'
                'label = "Demo setting"\n'
                'description = "Added in one topic file."\n'
                'override_allowed = true\n'
                'restart = true\n'
                'doc_section = "### Picture"\n'
                '[setting.control]\n'
                'kind = "toggle"\n',
                encoding='utf-8',
                newline='\n',
            )
            cat = generated_docs.load_catalog(root)
            self.assertIn('demo_single_file_setting', generated_docs.ordered_flagged_keys(cat, 'override_order', 'override_allowed'))
            self.assertIn('demo_single_file_setting', generated_docs.ordered_flagged_keys(cat, 'restart_order', 'restart'))
            overrides_ts = generated_docs.render_web_overrides(cat, None)
            self.assertIn("'demo_single_file_setting'", overrides_ts)
            doc_md = generated_docs.render_config_doc(cat, (ROOT / 'docs/settings.md').read_text(encoding='utf-8'))
            self.assertIn('`demo_single_file_setting`', doc_md)


if __name__ == '__main__':
    unittest.main()
