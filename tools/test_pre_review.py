"""Tests for tools/pre_review.py."""
import pathlib, subprocess, sys, tempfile, unittest
from unittest import mock

TOOLS = pathlib.Path(__file__).resolve().parent
if str(TOOLS) not in sys.path:
    sys.path.insert(0, str(TOOLS))

import pre_review


class PreReviewTests(unittest.TestCase):
    def test_hints_never_block_exit_code(self):
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            changed = [
                'rust/host/stream/src/stream/video.rs',
                'client/protocol/desktop/src/usb.rs',
            ]
            additions = [
                ('rust/host/stream/src/stream/video.rs', 42, 'let _ = std::fs::read("x");'),
            ]
            with mock.patch.object(pre_review, 'resolve_base', return_value='origin/main'), \
                    mock.patch.object(pre_review, 'changed_files', return_value=changed), \
                    mock.patch.object(pre_review, 'added_lines', return_value=additions), \
                    mock.patch.object(pre_review, 'select_commands', return_value=[]), \
                    mock.patch.object(pre_review, '_merge_conflict_count', return_value=2):
                code, lines = pre_review.run_pre_review(root=root, base='origin/main')
        self.assertEqual(code, 0)
        self.assertTrue(lines[0].startswith('PRE-REVIEW PASS'))
        joined = '\n'.join(lines)
        self.assertIn('HINT hot-path:', joined)
        self.assertIn('HINT ios-twins:', joined)
        self.assertIn('HINT win-host-tests:', joined)
        self.assertIn('HINT merge-conflict:', joined)
        self.assertLessEqual(len(lines), pre_review.MAX_LINES)

    def test_certain_faults_fail_with_exit_one(self):
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            bad = root / 'tools/sample.py'
            bad.parent.mkdir(parents=True)
            bad.write_bytes(b'print("hi")\r\n')
            changed = ['tools/sample.py', 'rust/web/src/App.svelte']
            additions = [
                ('rust/web/src/App.svelte', 12, '<p>Experimental mode</p>'),
            ]
            faults = pre_review.scan_diff_faults(root, changed, additions)
            tags = [tag for tag, _ in faults]
            self.assertEqual(tags, ['crlf', 'no-experimental'])

            with mock.patch.object(pre_review, 'resolve_base', return_value='main'), \
                    mock.patch.object(pre_review, 'changed_files', return_value=changed), \
                    mock.patch.object(pre_review, 'added_lines', return_value=additions), \
                    mock.patch.object(pre_review, 'select_commands', return_value=[]), \
                    mock.patch.object(pre_review, '_merge_conflict_count', return_value=0):
                code, lines = pre_review.run_pre_review(root=root, base='main')
        self.assertEqual(code, 1)
        self.assertTrue(lines[0].startswith('PRE-REVIEW FAIL'))
        self.assertLessEqual(len(lines), pre_review.MAX_LINES)

    def test_experimental_in_comment_or_test_is_not_a_fault(self):
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            additions = [
                ('rust/web/src/App.svelte', 5, '// not experimental'),
                ('rust/web/src/App.test.ts', 9, 'expect("experimental")'),
                ('tools/pre_review.py', 10, 'experimental'),
            ]
            self.assertEqual(pre_review.scan_diff_faults(root, [], additions), [])

    def test_direct_release_notes_edit_fails_on_feature_branch_but_not_release_cut(self):
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            with mock.patch.object(
                pre_review, '_git',
                return_value=subprocess.CompletedProcess(['git'], 0, 'feat: add option\n', ''),
            ):
                faults = pre_review.scan_diff_faults(root, ['rust/RELEASE_NOTES.md', 'client/RELEASE_NOTES.md'], [])
            self.assertEqual([t for t, _ in faults], ['release-notes', 'release-notes'])
            self.assertIn('rust/release/notes.d/', faults[0][1])
            self.assertIn('client/notes.d/', faults[1][1])

            with mock.patch.object(
                pre_review, '_git',
                return_value=subprocess.CompletedProcess(['git'], 0, 'release(8.4.0): fold release notes\n', ''),
            ):
                self.assertEqual(pre_review.scan_diff_faults(root, ['rust/RELEASE_NOTES.md'], []), [])

    def test_format_report_caps_output_at_ten_lines_and_prioritizes_faults(self):
        faults = [(f'f{i}', f'fault {i}') for i in range(4)]
        hints = [(f'h{i}', f'hint {i}') for i in range(10)]
        lines = pre_review.format_report(faults, hints, check_count=3, elapsed=1.2)
        self.assertEqual(len(lines), 10)
        self.assertTrue(lines[0].startswith('PRE-REVIEW FAIL'))
        for i in range(4):
            self.assertIn(f'FAULT f{i}:', lines[1 + i])
        self.assertTrue(lines[-1].startswith('... +'))

    def test_select_commands_scopes_subchecks_to_touched_areas(self):
        cmds_docs = [name for name, _, _ in pre_review.select_commands(['docs/code-map.md'])]
        self.assertEqual(cmds_docs, ['code-map'])

        cmds_rust = [name for name, _, _ in pre_review.select_commands(['rust/host/src/lib.rs'])]
        self.assertIn('code-map', cmds_rust)
        self.assertIn('arch-check', cmds_rust)
        self.assertNotIn('i18n', cmds_rust)

        cmds_locale = [name for name, _, _ in pre_review.select_commands(['rust/assets/locale/en.json'])]
        self.assertIn('i18n', cmds_locale)
        self.assertNotIn('arch-check', cmds_locale)

        cmds_gen = [name for name, _, _ in pre_review.select_commands(['rust/core/config/settings.toml'])]
        self.assertIn('generated-docs', cmds_gen)
        cmds_split = [name for name, _, _ in pre_review.select_commands(['rust/core/config/settings.d/03-video-stream.toml'])]
        self.assertIn('generated-docs', cmds_split)

    def test_run_commands_reports_nonzero_and_timeout(self):
        def fake_run(cmd, **kwargs):
            if 'slow' in cmd:
                raise subprocess.TimeoutExpired(cmd, 1)
            return subprocess.CompletedProcess(cmd, 1, '', 'bad entry\nsecond line')

        with mock.patch.object(pre_review.subprocess, 'run', side_effect=fake_run):
            faults = pre_review.run_commands([
                ('a', ['fail'], pathlib.Path('.')),
                ('b', ['slow'], pathlib.Path('.')),
            ], timeout=1)
        self.assertEqual(faults, [('a', 'bad entry'), ('b', 'timed out after 1s')])

    def test_parse_added_diff_extracts_file_and_line_numbers(self):
        sample = (
            'diff --git a/rust/host/stream/src/a.rs b/rust/host/stream/src/a.rs\n'
            '--- a/rust/host/stream/src/a.rs\n'
            '+++ b/rust/host/stream/src/a.rs\n'
            '@@ -10,0 +11,2 @@\n'
            '+line eleven\n'
            '+line twelve\n'
        )
        self.assertEqual(
            pre_review._parse_added_diff(sample),
            [('rust/host/stream/src/a.rs', 11, 'line eleven'),
             ('rust/host/stream/src/a.rs', 12, 'line twelve')],
        )


if __name__ == '__main__':
    unittest.main()
