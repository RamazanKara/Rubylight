"""Send a wish that was filed as an issue to the ideas players vote on, and close it (wishes.yml).

A wish is an open issue whose title says so (`[Feature request]: …`) or that has the label `wish`. Issues of
maintainers and issues labelled `bug` are left alone. Each issue is answered once, ever: the comment's marker
keeps an issue open that a maintainer opened again.

usage: wishes.py     needs gh, GITHUB_REPOSITORY, ISSUE (a number) and a token with issues: write
"""
import json, os, re, subprocess
from urllib.parse import quote

MARKER = '<!-- wish -->'
BOT = 'github-actions[bot]'
IDEAS = 'https://github.com/RamazanKara/Rubylight/discussions'
# GitHub refuses addresses above 8 KB, and its sign-in page encodes this one a second time.
URL_MAX = 4000
# "Feature: the menu crashes" and "Feature request form is empty" are faults.
TITLE = re.compile(r'[\s\[(]*feature[\s-]+(?:request|wish|idea|suggestion)s?\s*(?:[\])]+\s*[:\-–—]*|[:\-–—]+|$)\s*', re.I)


def is_wish(issue):
    labels = {label['name'] for label in issue['labels']}
    if issue['state'] != 'open' or issue.get('locked') or 'pull_request' in issue:
        return False
    if issue['author_association'] in ('OWNER', 'MEMBER', 'COLLABORATOR') or 'bug' in labels:
        return False
    return 'wish' in labels or bool(TITLE.match(issue['title']))


def encoded(text):
    return quote(text, safe='', errors='replace')


def idea(issue, repo):
    """The address of a new idea with this issue's title and text filled in, and whether all of the text fits."""
    # The issue's author posts this text, and nobody else should hear of it.
    title, text = (re.sub(r'@(?=\w)', '@\u200b', part) for part in (TITLE.sub('', issue['title'], count=1), issue['body'] or ''))
    text = re.sub(r'<!--.*?-->', '', text, flags=re.S).strip()
    # A category with a form ignores `body`: `want` is the field's id in .github/DISCUSSION_TEMPLATE/ideas.yml.
    start = f'{IDEAS}/new?category=ideas&title={encoded(title)}&want='
    end = encoded(f'\n\nFrom {repo}#{issue["number"]}')
    room, kept = URL_MAX - len(start) - len(end) - len(encoded(' …')), []
    for letter in text:
        room -= len(encoded(letter))
        if room < 0:
            return start + ''.join(kept) + encoded(' …') + end, False
        kept.append(encoded(letter))
    return start + ''.join(kept) + end, True


def comment(issue, repo):
    url, whole = idea(issue, repo)
    rest = '' if whole else ' Your text was too long for the link, so please copy the rest from above.'
    return f"""{MARKER}
Thanks for the idea! Wishes for Rubylight and Nightjar are collected in one place, where players vote for what they'd like most.

**[Post yours there]({url})**: your text is already filled in.{rest} Have a quick look at [the other ideas]({IDEAS}/categories/ideas) first. If somebody had the same one, give it your vote instead.

Votes help choose what comes next, but they are no promise. I'm closing this issue because issues are only for things that don't work. If yours is one of those, just say so here."""


def gh(path, *options, body=None):
    if body is not None:
        options += ('--input', '-')
    return subprocess.run(['gh', 'api', f"repos/{os.environ['GITHUB_REPOSITORY']}/issues/{path}", *options], check=True,
                          input=None if body is None else json.dumps(body), stdout=subprocess.PIPE, text=True, encoding='utf-8').stdout


def main():
    number = int(os.environ['ISSUE'])
    issue = json.loads(gh(str(number)))
    if not is_wish(issue):
        return f'#{number} is left alone'
    # Anyone can write the marker, so only the workflow's own comment counts.
    answers = gh(f'{number}/comments?per_page=100', '--paginate', '--jq', '.[] | [.user.login, .body[:20]] | tojson')
    if any(login == BOT and text.startswith(MARKER) for login, text in map(json.loads, answers.splitlines())):
        return f'#{number} was answered before'
    gh(f'{number}/comments', body={'body': comment(issue, os.environ['GITHUB_REPOSITORY'])})
    # Not `not_planned`: the wish isn't refused, it lives on as an idea.
    gh(str(number), '-X', 'PATCH', body={'state': 'closed', 'state_reason': 'duplicate'})
    return f'#{number} is a wish: answered and closed'


if __name__ == '__main__':
    print(main())
