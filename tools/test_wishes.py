"""Which issues count as wishes, and what their authors get."""
import importlib.util, json, os, pathlib, subprocess, unittest
from unittest import mock
from urllib.parse import parse_qs, urlsplit

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('wishes', ROOT / '.github/scripts/wishes.py')
wishes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(wishes)
spec = importlib.util.spec_from_file_location('wish_list', ROOT / '.github/scripts/wish_list.py')
wish_list = importlib.util.module_from_spec(spec)
spec.loader.exec_module(wish_list)
REPO = 'RamazanKara/nightjar'


def issue(title='[Feature request]: Dark mode', body='Please.', labels=(), role='NONE', **more):
    return {'number': 7, 'title': title, 'body': body, 'state': 'open', 'author_association': role,
            'labels': [{'name': name} for name in labels], **more}


def load(path):
    return yaml.safe_load((ROOT / path).read_text(encoding='utf-8'))


class Wishes(unittest.TestCase):
    def filled(self, **changes):
        url, whole = wishes.idea(issue(**changes), REPO)
        self.assertLessEqual(len(url), wishes.URL_MAX)
        return {name: value[0] for name, value in parse_qs(urlsplit(url).query).items()}, whole

    def test_titles_that_say_so(self):
        for title, rest in (('[Feature request]: Dark mode', 'Dark mode'), ('[Feature Request] Dark mode', 'Dark mode'),
                            ('Feature request: Dark mode', 'Dark mode'), ('FEATURE REQUEST - Dark mode', 'Dark mode'),
                            ('(feature-request) Dark mode', 'Dark mode'), ('[Feature request]: [TV] Dark mode', '[TV] Dark mode')):
            self.assertTrue(wishes.is_wish(issue(title)), title)
            self.assertEqual(self.filled(title=title)[0]['title'], rest)
        self.assertTrue(wishes.is_wish(issue('Feature request')))

    def test_titles_that_do_not(self):
        for title in ('Feature: the menu crashes', 'Feature request form is empty', '[Issue]: black picture', 'RTX features error',
                      'The new feature request: broken', 'Dark mode', ''):
            self.assertFalse(wishes.is_wish(issue(title)), title)

    def test_the_label_counts_and_bugs_and_maintainers_are_left_alone(self):
        self.assertTrue(wishes.is_wish(issue('Dark mode', labels=['wish'])))
        self.assertFalse(wishes.is_wish(issue(labels=['bug', 'wish'])))
        for role in ('OWNER', 'MEMBER', 'COLLABORATOR'):
            self.assertFalse(wishes.is_wish(issue(labels=['wish'], role=role)))
        for more in ({'state': 'closed'}, {'locked': True}, {'pull_request': {}}):
            self.assertFalse(wishes.is_wish(issue(**more)))

    def test_the_text_of_a_stranger_stays_inside_the_link(self):
        body = 'a) b](https://example.com) & "c" #1 @someone\n\n<!-- hidden -->$(id) `x` 100% 🎮'
        fields, whole = self.filled(body=body)
        self.assertTrue(whole)
        self.assertEqual(set(fields), {'category', 'title', 'want'})
        self.assertEqual(fields['want'], 'a) b](https://example.com) & "c" #1 @\u200bsomeone\n\n$(id) `x` 100% 🎮\n\nFrom RamazanKara/nightjar#7')
        text = wishes.comment(issue(body=body), REPO)
        self.assertNotIn('someone', text.replace('%40%E2%80%8Bsomeone', ''))
        self.assertNotIn('example.com)', text)

    def test_a_long_text_is_cut_and_the_comment_says_so(self):
        for body in ('word ' * 3000, '🎮' * 3000):
            fields, whole = self.filled(title='Feature request: ' + '🎮' * 239, body=body)
            self.assertFalse(whole)
            self.assertTrue(fields['want'].endswith(' …\n\nFrom RamazanKara/nightjar#7'))
            self.assertNotIn('\ufffd', fields['want'])
        self.assertIn('copy the rest', wishes.comment(issue(body='word ' * 3000), REPO))
        self.assertNotIn('copy the rest', wishes.comment(issue(body=None), REPO))

    def run_on(self, found, *comments):
        sent = []

        def run(command, input=None, **_):
            if input:
                sent.append((command[2], json.loads(input)))
            out = json.dumps(found) if command[2].endswith('/7') else '\n'.join(map(json.dumps, comments))
            return subprocess.CompletedProcess(command, 0, out)

        with mock.patch.object(wishes.subprocess, 'run', run), mock.patch.dict(os.environ, GITHUB_REPOSITORY=REPO, ISSUE='7'):
            wishes.main()
        return sent

    def test_an_issue_is_answered_and_closed_once(self):
        answer, closed = self.run_on(issue(), ['someone', wishes.MARKER])
        self.assertTrue(answer[0].endswith('/7/comments') and answer[1]['body'].startswith(wishes.MARKER))
        self.assertEqual(closed[1], {'state': 'closed', 'state_reason': 'duplicate'})
        self.assertEqual(self.run_on(issue(), [wishes.BOT, wishes.MARKER]), [])
        self.assertEqual(self.run_on(issue('Black picture')), [])


def idea(number, votes, title, *labels, category='ideas'):
    return {'number': number, 'title': title, 'url': f'https://example.com/{number}', 'upvoteCount': votes,
            'category': {'slug': category}, 'labels': {'nodes': [{'name': name} for name in labels]}}


class List(unittest.TestCase):
    def test_groups_are_sorted_by_votes(self):
        text = wish_list.page([idea(1, 2, 'Zoom', 'Phone and tablet'), idea(2, 5, 'Pencil', 'Phone and tablet'), idea(3, 9, 'No group yet'),
                               idea(4, 9, 'A question', 'Phone and tablet', category='q-a'), idea(5, 1, 'Sound', 'Mac as your PC')], REPO)
        left, right = text.split('<td')[1:]
        self.assertLess(left.index('Pencil'), left.index('Zoom'))
        self.assertIn('▲&nbsp;1&nbsp; <a href="https://example.com/5">Sound</a>', right)
        for missing in ('No group yet', 'A question', 'While you play'):
            self.assertNotIn(missing, text)
        self.assertIn(f'{REPO}/issues/new/choose', text)

    def test_a_title_stays_text(self):
        text = wish_list.page([idea(1, 1, '<img src=x>\n\n**a** & </td>', 'While you play')], REPO)
        self.assertIn('>&lt;img src=x&gt; **a** &amp; &lt;/td&gt;</a>', text)

    def test_it_writes_only_a_change_and_never_an_empty_list(self):
        def run(nodes, body):
            sent = []

            def answer(command, input=None, **_):
                sent.extend([json.loads(input)['body']] if input else [])
                out = '\n'.join(map(json.dumps, nodes)) if command[2] == 'graphql' else json.dumps({'body': body})
                return subprocess.CompletedProcess(command, 0, out)

            with mock.patch.object(wish_list.subprocess, 'run', answer), mock.patch.dict(os.environ, GITHUB_REPOSITORY=REPO):
                wish_list.main()
            return sent

        nodes = [idea(1, 1, 'Zoom', 'Phone and tablet')]
        text, = run(nodes, 'old')
        self.assertEqual(run(nodes, text.replace('\n', '\r\n')), [])
        self.assertRaises(SystemExit, run, [], 'old')


class Files(unittest.TestCase):
    def test_the_link_fills_in_a_field_of_the_form(self):
        fields = {field['id']: field for field in load('.github/DISCUSSION_TEMPLATE/ideas.yml')['body'] if 'id' in field}
        self.assertEqual(fields['want']['type'], 'textarea')

    def test_the_workflow_may_only_write_issues(self):
        workflow, client = load('.github/workflows/wishes.yml'), load('client/.github/workflows/wishes.yml')
        for data, job in ((workflow, workflow['jobs']['wish']), (client, client['jobs']['wishes'])):
            self.assertEqual((data['permissions'], job['permissions']), ({}, {'issues': 'write'}))
            self.assertEqual(data[True]['issues'], {'types': ['opened', 'labeled']})
        self.assertEqual(client['jobs']['wishes']['uses'], 'RamazanKara/Rubylight/.github/workflows/wishes.yml@main')
        checkout, run = workflow['jobs']['wish']['steps']
        self.assertEqual((checkout['with']['repository'], checkout['with']['ref']), ('RamazanKara/Rubylight', 'main'))
        self.assertNotIn('${{', run['run'])

    def test_the_list_runs_in_both_repositories(self):
        workflow, client = load('.github/workflows/wish-list.yml'), load('client/.github/workflows/wish-list.yml')
        for data in (workflow, client):
            self.assertEqual((data['permissions'], data['jobs']['list']['permissions']), ({}, {'issues': 'write', 'discussions': 'read'}))
            self.assertIn('schedule', data[True])
        self.assertEqual(client['jobs']['list']['uses'], 'RamazanKara/Rubylight/.github/workflows/wish-list.yml@main')
        self.assertEqual(workflow['jobs']['list']['steps'][0]['with']['ref'], 'main')

    def test_no_form_asks_for_wishes(self):
        for folder in ('.github/ISSUE_TEMPLATE', 'client/.github/ISSUE_TEMPLATE'):
            config = load(f'{folder}/config.yml')
            self.assertFalse(config['blank_issues_enabled'])
            self.assertEqual(config['contact_links'][0]['url'], f'{wishes.IDEAS}/categories/ideas')
            for form in (ROOT / folder).glob('*.yml'):
                self.assertNotIn('enhancement', form.read_text(encoding='utf-8'), form)


if __name__ == '__main__':
    unittest.main()
