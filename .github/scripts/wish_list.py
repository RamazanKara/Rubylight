"""Write the pinned list of all wishes, with their votes, into its issue (wish-list.yml).

The list holds the open ideas that have one of the labels in GROUPS. So an idea is on it once a maintainer gave it its
group, and leaves it when it is closed.

usage: wish_list.py     needs gh, GITHUB_REPOSITORY and a token with issues: write
"""
import html, json, os, subprocess

LISTS = {'RamazanKara/Rubylight': 555, 'RamazanKara/nightjar': 547}
# Left column, right column.
GROUPS = (('Play together', 'While you play', 'Phone and tablet'),
          ('New devices and stores', 'TV and start page', 'Mac as your PC', 'Setup for pros'))
IDEAS = """query($endCursor: String) { repository(owner: "RamazanKara", name: "Rubylight") {
  discussions(first: 100, after: $endCursor, states: [OPEN]) { pageInfo { hasNextPage endCursor }
    nodes { number title url upvoteCount category { slug } labels(first: 20) { nodes { name } } } } } }"""


def page(nodes, repo):
    def group(name):
        ideas = [idea for idea in nodes if idea['category']['slug'] == 'ideas' and name in [label['name'] for label in idea['labels']['nodes']]]
        # All on one line: the table is raw HTML for GitHub, so nothing in a title counts as Markdown.
        rows = [f'▲&nbsp;{idea["upvoteCount"]}&nbsp; <a href="{idea["url"]}">{html.escape(" ".join(idea["title"].split()), quote=False)}</a>'
                for idea in sorted(ideas, key=lambda idea: (-idea['upvoteCount'], idea['number']))]
        return [f'<b>{name}</b><br>' + '<br>'.join(rows)] if rows else []

    columns = ['<br><br>'.join(part for name in names for part in group(name)) for names in GROUPS]
    if not any(columns):
        raise SystemExit('no ideas found: the list stays as it is')
    cells = ''.join(f'<td valign="top" width="50%">{column}</td>' for column in columns)
    return f"""**Which feature should come next?** Click a wish, then press the arrow next to its title. **Yours is missing?** [Add it](https://github.com/RamazanKara/Rubylight/discussions/new?category=ideas).

<table><tr>{cells}</tr></table>

Votes help us choose, they aren't a promise. Something doesn't work? [Report a problem](https://github.com/{repo}/issues/new/choose).
"""


def gh(*command, body=None):
    return subprocess.run(['gh', 'api', *command], check=True, input=body, stdout=subprocess.PIPE, text=True, encoding='utf-8').stdout


def main():
    repo = os.environ['GITHUB_REPOSITORY']
    issue = f'repos/{repo}/issues/{LISTS[repo]}'
    ideas = gh('graphql', '--paginate', '-f', f'query={IDEAS}', '--jq', '.data.repository.discussions.nodes[] | tojson')
    text = page([json.loads(line) for line in ideas.splitlines()], repo)
    # GitHub may give the text back with other line ends.
    if json.loads(gh(issue))['body'].split() == text.split():
        return 'nothing changed'
    gh(issue, '-X', 'PATCH', '--input', '-', body=json.dumps({'body': text}))
    return f'https://github.com/{repo}/issues/{LISTS[repo]} is up to date'


if __name__ == '__main__':
    print(main())
