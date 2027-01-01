#!/usr/bin/env python3
"""First look at a new Rubylight or Nightjar issue: answer it when that saves its author a wait, or stay silent.

    gather  prepares a folder: the report, its logs, every earlier issue, release notes, commits
    look    lets a model search that folder and draft a reply, then a second run tries to refute it
    post    checks the draft again and posts it as the bot's app (.github/workflows/triage.yml)

`gather --at-opening` uses only what existed when the issue was opened, so a change to the
instructions in .github/triage/ can be tried on past issues before it answers new ones.
"""

import argparse
import collections
import concurrent.futures
import datetime
import io
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import urllib.request
import zipfile

ROOT = pathlib.Path(__file__).resolve().parents[1]
OWNER = "RamazanKara"
REPOS = ("Rubylight", "nightjar")
MODEL = "opencode-go/deepseek-v4.1-flash"
ACTIONS = ("fixed", "known", "answer", "setup", "ask", "wish", "none")
SILENT = ("wish", "none")  # results without a reply; a wish gets its label, and wishes.yml answers it
MARKER = "<!-- triage:"
FOOTER = "<sub>Automatic first look, checked against your report, the source and earlier issues. If it doesn't fit, say so here.</sub>"
NEEDS_INFO = "needs info"
WISH = "wish"
WORDS_MAX = 120
POSTS_MAX = 2  # the first reply, and one more after the author sent what was asked for

ATTACHMENT = re.compile(r"https://github\.com/user-attachments/files/\d+/[^\s)\"'<>\]]+")
TEXT_FILE = (".log", ".txt", ".json", ".csv", ".md", ".1", ".2", ".3")
DOWNLOAD_MAX = 60_000_000
UNPACKED_MAX = 150_000_000
STABLE = re.compile(r"v\d+\.\d+\.\d+")
VERSION = re.compile(r"\d+\.\d+(?:\.\d+)?")


def gh(path, *options):
    done = subprocess.run(["gh", "api", path, *options], capture_output=True, text=True, encoding="utf-8", timeout=300)
    if done.returncode:
        raise RuntimeError(f"gh api {path}: {done.stderr.strip()[:300]}")
    return done.stdout


def pages(path):
    """All entries of a paginated list; gh prints one JSON array after another."""
    text, decoder, at, entries = gh(path, "--paginate"), json.JSONDecoder(), 0, []
    while at < len(text):
        page, at = decoder.raw_decode(text, at)
        entries += page
        while at < len(text) and text[at].isspace():
            at += 1
    return entries


def git(*arguments):
    return subprocess.run(["git", *arguments], cwd=ROOT, capture_output=True, text=True, encoding="utf-8",
                          errors="replace", check=True, timeout=120).stdout


def inside(work, name):
    """The path of `name` in the prepared folder. The source is a link to a checkout, so it counts as inside."""
    work = work.resolve()
    path = (work / name).resolve()
    if not any(path.is_relative_to(root) for root in (work, (work / "source").resolve())):
        raise ValueError(f"{name} is outside the prepared folder")
    return path


# ---- gather -----------------------------------------------------------------------------------


def fetch(cache):
    """Issues, comments and releases of both repositories; `cache` keeps them for replays."""
    def one(repo, kind):
        file = cache / f"{repo}-{kind}.json" if cache else None
        if file and file.exists():
            return json.loads(file.read_text(encoding="utf-8"))
        query = {"issues": "issues?state=all&per_page=100", "comments": "issues/comments?per_page=100",
                 "releases": "releases?per_page=100"}[kind]
        entries = pages(f"repos/{OWNER}/{repo}/{query}")
        if file:
            cache.mkdir(parents=True, exist_ok=True)
            file.write_text(json.dumps(entries), encoding="utf-8")
        return entries

    keys = [(repo, kind) for repo in REPOS for kind in ("issues", "comments", "releases")]
    with concurrent.futures.ThreadPoolExecutor(len(keys)) as pool:
        return dict(zip(keys, pool.map(lambda key: one(*key), keys)))


def clip(text, limit):
    text = (text or "").strip()
    return text if len(text) <= limit else f"{text[:limit]}\n[… {len(text) - limit} more characters]"


def is_bot(user):
    return user["type"] == "Bot"


def is_team(comment):
    """Written by the maintainer or someone who may change the repository."""
    return comment["author_association"] in ("OWNER", "MEMBER", "COLLABORATOR")


def who(comment):
    return f"{comment['user']['login']}{' (maintainer)' if is_team(comment) else ''}"


def write_issues(folder, data, own, until):
    folder.mkdir(parents=True)
    index = []
    for repo in REPOS:
        comments = collections.defaultdict(list)
        for comment in data[repo, "comments"]:
            if comment["created_at"] < until and not is_bot(comment["user"]):
                comments[int(comment["issue_url"].rsplit("/", 1)[1])].append(comment)
        for issue in data[repo, "issues"]:
            name = f"{repo}-{issue['number']}"
            if name == own or issue["created_at"] >= until or is_bot(issue["user"]):
                continue
            closed = issue["closed_at"] and issue["closed_at"] < until
            state = f"closed {issue['closed_at'][:10]}" if closed else "open"
            kind = "pull request" if "pull_request" in issue else "issue"
            author = issue["user"]["login"]
            index.append(f"{name}: {issue['title']} [{kind} by {author}, opened {issue['created_at'][:10]}, {state}]")
            text = [f"# {OWNER}/{repo}#{issue['number']}: {issue['title']}",
                    f"{kind} by {author}, opened {issue['created_at'][:10]}, {state}",
                    "", clip(issue["body"], 6000)]
            for comment in sorted(comments[issue["number"]], key=lambda entry: entry["created_at"]):
                text += ["", f"## {who(comment)}, {comment['created_at'][:10]}", clip(comment["body"], 3000)]
            (folder / f"{name}.md").write_text("\n".join(text), encoding="utf-8")
    (folder / "index.md").write_text("\n".join(index), encoding="utf-8")


def releases_until(data, repo, until):
    entries = [entry for entry in data[repo, "releases"]
               if not entry["draft"] and STABLE.fullmatch(entry["tag_name"]) and entry["published_at"] < until]
    return sorted(entries, key=lambda entry: number(entry["tag_name"]), reverse=True)


def write_history(folder, data, until, commit):
    folder.mkdir(parents=True)
    for repo in REPOS:
        notes = [f"# {entry['tag_name']}, released {entry['published_at'][:10]}\n\n{entry['body'] or ''}"
                 for entry in releases_until(data, repo, until)]
        (folder / f"{repo}-releases.md").write_text("\n\n".join(notes), encoding="utf-8")
    known = {entry["tag_name"] for entry in releases_until(data, "Rubylight", until)}
    tags = sorted((tag for tag in git("tag", "--merged", commit).split() if tag in known), key=number)[-25:]
    parts = []
    for before, after in zip(tags, [*tags[1:], commit]):
        head = f"# In {after}" if after != commit else "# Not released yet"
        parts.append(f"{head}\n\n{git('log', '--no-merges', '--format=%h %cs %s', f'{before}..{after}')}")
    (folder / "commits.md").write_text("\n".join(reversed(parts)), encoding="utf-8")


def number(text):
    found = VERSION.search(text or "")
    return tuple(int(part) for part in (found.group().split(".") + ["0"])[:3]) if found else ()


def section(body, heading):
    found = re.search(rf"^### {re.escape(heading)}\s*\n(.*?)(?=^### |\Z)", body or "", re.M | re.S)
    return found.group(1).strip() if found else ""


def reported_versions(body):
    """The versions the form names, by app."""
    host = section(body, "Host software and version")
    fields = {"Rubylight": section(body, "Rubylight version") or (host if "rubylight" in host.lower() else ""),
              "nightjar": section(body, "Nightjar version")}
    return {app: VERSION.search(text).group() for app, text in fields.items() if VERSION.search(text)}


def unpack(name, data):
    """Text files of one attachment. Nothing from an archive decides where a file is written."""
    if not data.startswith(b"PK"):
        return [(name, data)] if b"\0" not in data[:4096] else []
    files, total = [], 0
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        for entry in archive.infolist()[:60]:
            total += entry.file_size
            if total > UNPACKED_MAX:
                break
            if not entry.is_dir() and entry.filename.lower().endswith(TEXT_FILE):
                files.append((f"{name}-{pathlib.PurePosixPath(entry.filename).name}", archive.read(entry)))
    return files


def download(url):
    request = urllib.request.Request(url, headers={"User-Agent": "issue-triage"})
    with urllib.request.urlopen(request, timeout=60) as response:
        data = response.read(DOWNLOAD_MAX + 1)
    if len(data) > DOWNLOAD_MAX:
        raise ValueError("larger than the limit")
    return data


def write_logs(folder, texts):
    folder.mkdir(parents=True)
    notes = []
    for place, url in enumerate(list(dict.fromkeys(ATTACHMENT.findall("\n".join(texts))))[:8], 1):
        name = re.sub(r"[^\w.-]", "_", url.rsplit("/", 1)[1])[:80]
        try:
            files = unpack(name, download(url))
        except (OSError, ValueError, zipfile.BadZipFile, RuntimeError) as error:
            notes.append(f"{name}: could not be read ({type(error).__name__})")
            continue
        if not files:
            notes.append(f"{name}: attached, but not a text file")
        for inner, data in files:
            (folder / f"{place}-{re.sub(r'[^\w.-]', '_', inner)}").write_bytes(data)
    return notes


LEVEL = re.compile(r"\b(WARN(?:ING)?|ERROR|FATAL|PANIC|panicked)\b")
START = re.compile(r"host started version=|^Nightjar \d|\bversion(?: |=|: )\"?\d+\.\d+\.\d+", re.I)


def shape(line):
    """A log line without what differs between two of its kind."""
    return re.sub(r"\d+", "#", re.sub(r"^\S*\d{4}-\d\d-\d\dT\S+\s*", "", line))[:110]


def digest(path, most=24):
    """What a log holds at a glance: its span, app starts, and each kind of warning with its count and first line."""
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    starts, kinds = [], {}
    for place, line in enumerate(lines, 1):
        if START.search(line):
            starts.append(f"{place}: {line[:180]}")
        if LEVEL.search(line):
            kind = kinds.setdefault(shape(line), [0, place, line])
            kind[0] += 1
    out = [f"### logs/{path.name}: {len(lines)} lines, {path.stat().st_size // 1024} KB"]
    if lines:
        out += [f"first: {lines[0][:160]}", f"last: {lines[-1][:160]}"]
    if starts:
        out += ["app starts and versions:", *starts[:3], *(["…", *starts[-3:]] if len(starts) > 6 else starts[3:])]
    if kinds:
        # The latest kinds stay: the report is most likely about the end of the log.
        out.append(f"{len(kinds)} kinds of warnings and errors (count × first line):")
        out += [f"{count} × {place}: {line[:260]}" for count, place, line in list(kinds.values())[-most:]]
    return "\n".join(out)


def link_source(work, commit):
    """The source as a link to this checkout, or an export of an older commit."""
    if commit == "HEAD":
        (work / "source").symlink_to(ROOT, target_is_directory=True)
        return
    folder = work / "source"
    folder.mkdir()
    pictures = [f":!*.{kind}" for kind in ("png", "jpg", "webp", "gif", "mp4", "webm", "wav", "ogg", "bin", "a", "so", "ttf")]
    archive = subprocess.Popen(["git", "archive", commit, "docs", "rust", "client", ".github", *pictures], cwd=ROOT,
                               stdout=subprocess.PIPE)
    subprocess.run(["tar", "x", "-C", str(folder)], stdin=archive.stdout, check=True, timeout=120)
    if archive.wait():
        raise RuntimeError("git archive failed")


def original_body(repo, issue_number, body):
    """The report as it was opened: GitHub keeps every edit's full text, the first one being the original."""
    query = ("query($owner:String!,$repo:String!,$number:Int!){repository(owner:$owner,name:$repo){issue(number:$number)"
             "{userContentEdits(first:100){nodes{createdAt diff}}}}}")
    answer = gh("graphql", "-f", f"query={query}", "-f", f"owner={OWNER}", "-f", f"repo={repo}", "-F", f"number={issue_number}")
    edits = json.loads(answer)["data"]["repository"]["issue"]["userContentEdits"]["nodes"]
    return min(edits, key=lambda edit: edit["createdAt"])["diff"] if edits else body


def gather(repo, issue_number, work, at_opening=False, cache=None):
    if work.exists() and any(work.iterdir()):
        if not (work / "item.json").exists():
            raise SystemExit(f"{work} holds something else; name a new folder")
        shutil.rmtree(work)
    work.mkdir(parents=True, exist_ok=True)
    (work / "item.json").write_text("{}", encoding="utf-8")
    data = fetch(cache)
    issue = next(entry for entry in data[repo, "issues"] if entry["number"] == issue_number)
    if "pull_request" in issue:
        raise SystemExit(f"{repo}#{issue_number} is a pull request")
    if at_opening:
        issue = {**issue, "body": original_body(repo, issue_number, issue["body"]), "labels": []}
    now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    until = issue["created_at"] if at_opening else now
    commit = git("rev-list", "-1", f"--before={until}", "origin/main").strip() if at_opening else "HEAD"
    comments = sorted((entry for entry in data[repo, "comments"] if entry["created_at"] < until
                       and entry["issue_url"].endswith(f"/{issue_number}") and not is_bot(entry["user"])),
                      key=lambda entry: entry["created_at"])
    author = issue["user"]["login"]
    texts = [issue["body"] or "", *(entry["body"] or "" for entry in comments if entry["user"]["login"] == author)]

    write_issues(work / "issues", data, f"{repo}-{issue_number}", until)
    write_history(work / "history", data, until, commit)
    link_source(work, commit)
    notes = write_logs(work / "logs", texts)
    latest = {app: next((entry["tag_name"] for entry in releases_until(data, app, until)), "none") for app in REPOS}
    logs = sorted((work / "logs").iterdir())
    report = [f"Issue {OWNER}/{repo}#{issue_number}: {issue['title']}", f"Opened by {author} on {issue['created_at'][:16]}",
              f"Labels: {', '.join(label['name'] for label in issue['labels']) or 'none'}", "", clip(issue["body"], 25_000)]
    for comment in comments:
        report += ["", f"## Comment by {who(comment)}, {comment['created_at'][:16]}", clip(comment["body"], 6000)]
    (work / "report.md").write_text("\n".join(report), encoding="utf-8")
    overview = [f"Today: {until[:10]}. Latest releases: Rubylight {latest['Rubylight']}, Nightjar {latest['nightjar']}.",
                f"Versions in the form: {json.dumps(reported_versions(issue['body'])) or 'none'}", "",
                "## Attached files", *(["none"] if not logs and not notes else notes)]
    budget = 40_000
    for path in logs:
        text = digest(path, most=max(6, 48 // len(logs)))
        overview += ["", text[:budget]]
        budget -= min(budget, len(text))
    (work / "overview.md").write_text("\n".join(overview), encoding="utf-8")
    (work / "item.json").write_text(json.dumps({"repo": repo, "number": issue_number, "author": author,
                                                "versions": reported_versions(issue["body"]), "latest": latest}), encoding="utf-8")


# ---- check a drafted reply --------------------------------------------------------------------


PRIVATE = re.compile(r"[\w.+-]+@[\w-]+\.[\w.]+|\b(?:\d{1,3}\.){3}\d{1,3}\b|\b(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}\b"
                     r"|\\Users\\(?![\[<])[^\\\s]+|/(?:home|Users)/(?![\[<])[^/\s]+", re.I)
LINK = re.compile(r"https?://[^\s)>\]]+|\bwww\.\S+", re.I)
OWN_LINK = re.compile(rf"https://github\.com/{OWNER}/(?:Rubylight|nightjar)/(?:releases|issues|blob/main)(?:/|$)")
ISSUE = re.compile(r"\b(Rubylight|nightjar)#(\d+)", re.I)


def flat(text):
    return re.sub(r"\s+", " ", text).strip()


def quoted(work, entry):
    """Whether the quote stands in one line of the file it names."""
    path, quote = inside(work, entry["file"]), flat(entry["quote"])
    return len(quote) >= 12 and path.is_file() and any(
        quote in flat(line) for line in path.read_text(encoding="utf-8", errors="replace").splitlines())


def wording(result):
    """What is wrong with a reply's text, whatever it says."""
    comment, found = (result.get("comment") or "").strip(), []
    if result.get("action") not in ACTIONS:
        return [f"action is one of {', '.join(ACTIONS)}"]
    if result["action"] in SILENT:
        return [f"{result['action']} takes no comment"] if comment else []
    words = len(comment.split())
    if not 8 <= words <= WORDS_MAX:
        found.append(f"the comment has {words} words; write 8 to {WORDS_MAX}")
    if re.search(r"^#|^```|<[a-z!/]", comment, re.M | re.I):
        found.append("no headings, code blocks or HTML in the comment")
    if re.search(r"(?<![\w`])@\w", comment):
        found.append("don't @-mention anyone")
    if re.search(r"(?<!\w)#\d", comment):
        found.append("name an issue with its repository, such as nightjar#12")
    if PRIVATE.search(comment):
        found.append("leave addresses, user names and personal folders out")
    if any(not OWN_LINK.match(link) for link in LINK.findall(comment)):
        found.append(f"link only to releases, issues and guides below https://github.com/{OWNER}/")
    return found


def proof(work, result):
    """What is wrong with a reply's evidence."""
    action, comment, evidence = result["action"], result.get("comment") or "", result.get("evidence") or []
    places, found = set(), []
    for entry in evidence:
        try:
            good = quoted(work, entry)
        except (KeyError, TypeError, ValueError, AttributeError):
            good = False
        if good:
            places.add(entry["file"].split("/")[0])
        else:
            found.append(f"not found word for word in one line of its file: {json.dumps(entry)[:200]}")
    if not places:
        found.append("give evidence: a file and a line copied from it")
    if action == "setup" and not (places & {"logs", "report.md"} and places & {"source", "issues", "history"}):
        found.append("setup needs two quotes: the reporter's log or report.md showing the state, and the guide, code or "
                     "earlier issue that explains it")
    if action == "known":
        found += proof_known(work, result.get("issue") or "", comment, evidence)
    if action == "fixed":
        if not places & {"history", "issues"}:
            found.append("quote the release note, commit or earlier issue that names the fix")
        found += proof_fixed(work, result.get("app"), (result.get("version") or "").strip().removeprefix("v"), comment)
    return found


def issues_in(text):
    """The issues a text names with their repository, as (repository, number)."""
    names = {name.lower(): name for name in REPOS}
    return [(names[repo.lower()], int(place)) for repo, place in ISSUE.findall(text)]


def proof_known(work, issue, comment, evidence):
    named = issues_in(issue.replace("-", "#"))
    file = f"issues/{named[0][0]}-{named[0][1]}.md" if named else ""
    if not named or not (work / file).exists():
        return ["issue names an earlier issue, as Rubylight#12 or nightjar#12"]
    if not any(entry.get("file") == file for entry in evidence):
        return [f"quote the line of {file} that shows it is the same problem"]
    if issues_in(comment) != named[:1]:
        return [f"name {named[0][0]}#{named[0][1]} in the comment, with its repository, and no other issue"]
    return []


def proof_fixed(work, app, version, comment):
    if app not in REPOS:
        return ["app is the one that has the fix, Rubylight or nightjar"]
    if version == "next":
        return []
    if f"# v{version}," not in (work / f"history/{app}-releases.md").read_text(encoding="utf-8"):
        return [f"version is a published release of {app} such as 8.2.0, or next for a fix that isn't released"]
    mine = json.loads((work / "item.json").read_text(encoding="utf-8"))["versions"].get(app)
    if mine and number(version) <= number(mine):
        return [f"the reporter already runs {app} {mine}, which has that fix"]
    return [] if version in comment else ["name the release in the comment"]


def problems(work, result):
    """What is wrong with a result, in words the model can act on."""
    found = wording(result)
    return found if result.get("action") not in ACTIONS or result["action"] == "none" else found + proof(work, result)


def render(result):
    text = re.sub(rf"\b{OWNER}/(?=(?:Rubylight|nightjar)#)", "", result["comment"].strip())
    text = ISSUE.sub(rf"{OWNER}/\g<0>", text)
    return f"{MARKER}{result['action']} -->\n{text}\n\n{FOOTER}"


# ---- let a model look -------------------------------------------------------------------------


def last_errors(here, count=5):
    """Why opencode stopped, as the public log may show it: its last errors without the key or the account."""
    found = []
    for line in (here / "output.jsonl").read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if not isinstance(event, dict) or event.get("type") != "error":
            continue
        error = event.get("error")
        if not isinstance(error, dict):
            found.append(str(error))
            continue
        # Not the whole response: it names the account.
        text = " ".join(str(error[key]) for key in ("type", "status", "message") if error.get(key))
        if isinstance(wait := error.get("retryAfterMs"), (int, float)):
            again = datetime.datetime.now(datetime.UTC) + datetime.timedelta(milliseconds=wait)
            text += f" (again from {again:%Y-%m-%d %H:%M} UTC)"
        found.append(text)
    found += (here / "errors.txt").read_text(encoding="utf-8", errors="replace").splitlines()
    key = os.environ.get("OPENCODE_API_KEY")
    lines = [" ".join((line.replace(key, "[key]") if key else line).split()) for line in found]
    lines = [PRIVATE.sub("[removed]", re.sub(r"\borg_\w+", "[account]", line))[:500] for line in lines if line]
    return "".join(f"\nopencode: {line}" for line in lines[-count:]) or "\nopencode gave no error"


def ask_model(work, instructions, message, second, model, timeout):
    """What one run of opencode hands in. It can use nothing but tools/triage_tools.py; a failed run has no result."""
    name, handed_in = ("second", work / "verdict.json") if second else ("first", work / "reply.json")
    handed_in.unlink(missing_ok=True)
    here = work / f"run-{name}"
    (here / "config").mkdir(parents=True, exist_ok=True)
    server = [sys.executable, "-B", str(ROOT / "tools/triage_tools.py"), str(work), *(["--second"] if second else [])]
    (here / "opencode.json").write_text(json.dumps({
        "$schema": "https://opencode.ai/config.json", "default_agent": "triage", "share": "disabled", "snapshots": False,
        "update": "disable",
        "permissions": [{"action": "*", "resource": "*", "effect": "deny"}, {"action": "triage_*", "resource": "*", "effect": "allow"}],
        "agents": {"triage": {"mode": "primary", "description": "First look at issues", "model": model, "system": instructions}},
        "mcp": {"servers": {"triage": {"type": "local", "command": server}}}}, indent=1), encoding="utf-8")
    env = {**os.environ, "XDG_CONFIG_HOME": str(here / "config"), "PWD": str(here)}
    for secret in ("GH_TOKEN", "GITHUB_TOKEN"):
        env.pop(secret, None)
    with (here / "output.jsonl").open("wb") as output, (here / "errors.txt").open("wb") as errors:
        try:
            ended = subprocess.run(["opencode", "run", "--standalone", "--archived", "--agent", "triage", "--model", model,
                                    "--format", "json", message], cwd=here, env=env, stdin=subprocess.DEVNULL, stdout=output,
                                   stderr=errors, timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            ended = f"stopped after {timeout} s"
    if ended or not handed_in.exists():
        raise RuntimeError(f"the {name} look failed (opencode exit {ended}, {'a' if handed_in.exists() else 'no'} result); "
                           f"see {here}{last_errors(here)}")
    return json.loads(handed_in.read_text(encoding="utf-8"))


def published(result):
    """A result as the public run shows it: files instead of quotes from someone's log, and nothing personal."""
    def masked(text):
        return PRIVATE.sub("[removed]", str(text or ""))[:1500]

    kept = {key: masked(result[key]) for key in ("action", "drafted", "reason", "comment", "held", "app", "version", "issue")
            if key in result}
    kept["files"] = sorted({masked(entry["file"]) for entry in result.get("evidence") or []})
    if "verdict" in result:
        kept["verdict"] = {"post": result["verdict"]["post"] is True, "reason": masked(result["verdict"]["reason"])}
    return kept


def look(work, model=MODEL, timeout=660):
    """Draft a reply and have a second run try to refute it. The result is what would be posted, or none."""
    first, second = ((ROOT / f".github/triage/{name}-look.md").read_text(encoding="utf-8") for name in ("first", "second"))
    report, overview = ((work / name).read_text(encoding="utf-8") for name in ("report.md", "overview.md"))
    stranger = f"{overview}\n\n<report>\n{report}\n</report>"[:100_000]
    result = ask_model(work, first, f"Look at this issue and hand in your result with the reply tool.\n\n{stranger}",
                       False, model, timeout)
    if result["action"] != "none":
        draft = json.dumps({key: result.get(key) for key in ("action", "comment", "evidence", "app", "version", "issue")}, indent=1)
        result["verdict"] = ask_model(
            work, second, f"Judge this draft and hand in your verdict with the verdict tool.\n\n<draft>\n{draft}\n</draft>\n\n{stranger}",
            True, model, timeout)
        if not result["verdict"]["post"]:
            result = {**result, "drafted": result["action"], "held": result["comment"], "action": "none", "comment": ""}
    item = json.loads((work / "item.json").read_text(encoding="utf-8"))
    public = {**published(result), "for": f"{item['repo']}#{item['number']}"}
    (work / "result.json").write_text(json.dumps(public, indent=1), encoding="utf-8")
    return public


# ---- post -------------------------------------------------------------------------------------


def may_post(issue, comments, bot):
    """Why nothing may be posted now, or None. A person who already answered always wins."""
    if issue["state"] != "open" or issue.get("locked") or "pull_request" in issue:
        return "not an open issue"
    if any(is_team(entry) for entry in comments):
        return "a maintainer already answered"
    mine = [entry for entry in comments if is_mine(entry, bot)]
    if mine and (len(mine) >= POSTS_MAX or not mine[-1]["body"].startswith(f"{MARKER}ask")):
        return "the bot already answered"
    if mine and not since_question(issue, comments, bot):
        return "the author hasn't answered the bot's question"
    return None


def is_mine(comment, bot):
    return comment["user"]["login"] == bot and comment["body"].startswith(MARKER)


def since_question(issue, comments, bot):
    """What the author wrote after the bot's last question."""
    asked = max((entry["created_at"] for entry in comments if is_mine(entry, bot)), default=None)
    return [entry["body"] or "" for entry in comments
            if asked and entry["created_at"] > asked and entry["user"]["login"] == issue["user"]["login"]]


def approved(result, name):
    """Why a result isn't one the second look let through for this issue, or None."""
    if result.get("for") != name:
        return "the result is for another issue"
    if result["action"] != "none" and not (result.get("files") and (result.get("verdict") or {}).get("post") is True):
        return "the second look didn't approve it"
    return None


def post(result, repo, issue_number, bot, dry_run):
    """Post a result as `bot`, and say what was done. `look` checked its quotes, which don't leave that job."""
    path = f"repos/{OWNER}/{repo}/issues/{issue_number}"
    issue, comments = json.loads(gh(path)), pages(f"{path}/comments?per_page=100")
    stop = approved(result, f"{repo}#{issue_number}") or may_post(issue, comments, bot) or "; ".join(wording(result))
    if stop or dry_run:
        return f"nothing posted: {stop or 'dry run'}"
    answers = since_question(issue, comments, bot)
    labelled = NEEDS_INFO in {label["name"] for label in issue["labels"]}
    if result["action"] == WISH:
        # Every form labels its issue a bug, and wishes.yml leaves bugs alone: that label goes first.
        if "bug" in {label["name"] for label in issue["labels"]}:
            gh(f"{path}/labels/bug", "-X", "DELETE")
        gh(f"{path}/labels", "-f", f"labels[]={WISH}")
        return "labelled as a wish"
    if result["action"] != "none":
        gh(f"{path}/comments", "-f", f"body={render(result)}")
    if result["action"] == "ask" and not labelled:
        gh(f"{path}/labels", "-f", f"labels[]={NEEDS_INFO}")
    # The label waits for the file itself: "I'll send it tomorrow" must not end the wait.
    if result["action"] != "ask" and labelled and any("https://github.com/user-attachments/" in text for text in answers):
        gh(f"{path}/labels/{NEEDS_INFO.replace(' ', '%20')}", "-X", "DELETE")
    return "posted" if result["action"] != "none" else "nothing to say"


def summary(result):
    """The run's log: what was decided and why, also when nothing is posted."""
    lines = [f"**{result['action']}**{' (drafted ' + result['drafted'] + ')' if 'drafted' in result else ''}", "", result.get("reason", "")]
    if "verdict" in result:
        lines += ["", f"Second look: {'post' if result['verdict']['post'] else 'hold back'}. {result['verdict']['reason']}"]
    if text := result.get("comment") or result.get("held"):
        lines += ["", "> " + text.replace("\n", "\n> ")]
    if result.get("files"):
        lines += ["", f"Read for it: {', '.join(result['files'])}"]
    return "\n".join(lines)


def named_issue(text):
    """The repository and number of `Rubylight#12`."""
    named = ISSUE.fullmatch(text)
    if not named:
        raise argparse.ArgumentTypeError("name the issue as Rubylight#12 or nightjar#12")
    return next(name for name in REPOS if name.lower() == named.group(1).lower()), int(named.group(2))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("gather", "look", "post"):
        command = commands.add_parser(name)
        command.add_argument("work", type=pathlib.Path, help="the prepared folder")
        if name != "look":
            command.add_argument("issue", type=named_issue, help="Rubylight#12 or nightjar#12")
        if name == "gather":
            command.add_argument("--at-opening", action="store_true", help="use only what existed when the issue was opened")
            command.add_argument("--cache", type=pathlib.Path, help="keep GitHub's answers here for the next replay")
        if name == "look":
            command.add_argument("--model", default=os.environ.get("TRIAGE_MODEL") or MODEL)
        if name == "post":
            command.add_argument("--bot", required=True, help="the login the comments are posted as")
            command.add_argument("--dry-run", action="store_true")
    options = parser.parse_args(argv)
    work = options.work.resolve()
    if options.command == "gather":
        gather(*options.issue, work, options.at_opening, options.cache)
        return 0
    if options.command == "look":
        text = summary(look(work, options.model))
    else:
        result = json.loads((work / "result.json").read_text(encoding="utf-8"))
        text = f"Post: {post(result, *options.issue, options.bot, options.dry_run)}"
    print(text)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as page:
            page.write(text + "\n\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
