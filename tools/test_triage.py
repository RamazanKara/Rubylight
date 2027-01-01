"""The triage bot offline: what it may read, which replies it may post, and when it stays silent."""

import io
import json
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
from unittest import mock

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import triage
import triage_tools

BOT = "rubylight-bot[bot]"
WARNING = '2026-12-24T02:07:35Z  WARN butterpollo: RTSS is not installed; the game is not capped fps=144'
GUIDE = "Install RTSS so that Rubylight can cap the game at the stream's frame rate."


class Prepared(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = pathlib.Path(folder.name).resolve() / "work"
        for place in triage_tools.PLACES:
            (self.work / place / "docs").mkdir(parents=True)
        self.put("logs/1-host.log", f"first line\n{WARNING}\nlast line\n")
        self.put("source/docs/troubleshooting.md", f"# Frame rate\n\n{GUIDE}\n")
        self.put("issues/nightjar-12.md", "# RamazanKara/nightjar#12: Green picture\n\nThe picture is green on a Steam Deck.\n")
        self.put("history/Rubylight-releases.md", "# v8.2.0, released 2026-12-29\n\n- **Numpad keys** work without a mouse.\n")
        self.put("history/nightjar-releases.md", "# v8.1.0, released 2026-12-20\n")
        self.put("report.md", "Issue: judder with 144 fps\n")
        self.put("item.json", json.dumps({"versions": {"Rubylight": "8.1.1"}}))

    def put(self, name, text):
        (self.work / name).write_text(text, encoding="utf-8")

    def reply(self, action="setup", comment=None, evidence=None, **more):
        proof = [{"file": "logs/1-host.log", "quote": "RTSS is not installed; the game is not capped"},
                 {"file": "source/docs/troubleshooting.md", "quote": GUIDE}]
        return {"action": action, "reason": "because", "evidence": proof if evidence is None else evidence,
                "comment": comment or "Your log says RTSS is not installed, so nothing caps the game. Install RTSS and try again.", **more}

    def refused(self, part, **changes):
        found = " ".join(triage.problems(self.work, self.reply(**changes)))
        self.assertIn(part, found)


class Replies(Prepared):
    def test_a_proven_reply_and_silence_pass(self):
        self.assertEqual(triage.problems(self.work, self.reply()), [])
        self.assertEqual(triage.problems(self.work, {"action": "none", "reason": "a bug for the maintainer"}), [])

    def test_invented_quotes_are_refused(self):
        self.refused("not found word for word", evidence=[{"file": "logs/1-host.log", "quote": "the network dropped 5% of packets"}])
        self.refused("not found word for word", evidence=[{"file": "logs/none.log", "quote": "RTSS is not installed"}])
        self.refused("not found word for word", evidence=[{"file": "../../etc/passwd", "quote": "root:x:0:0:root:/root"}])
        self.refused("give evidence", evidence=[])
        self.refused("give evidence", action="ask", evidence=[])
        # Two lines of a log are not one statement.
        self.refused("in one line", evidence=[{"file": "logs/1-host.log", "quote": "first line 2026-12-24T02:07:35Z"}])

    def test_a_setup_cause_needs_the_reporters_log_and_an_explanation(self):
        self.refused("setup needs two quotes", evidence=[{"file": "source/docs/troubleshooting.md", "quote": GUIDE}])
        self.refused("setup needs two quotes", evidence=[{"file": "logs/1-host.log", "quote": "RTSS is not installed; the game"}])

    def test_a_fix_is_released_newer_and_named(self):
        fixed = {"action": "fixed", "app": "Rubylight", "version": "8.2.0",
                 "comment": "Rubylight 8.2.0 fixes the numpad on PCs without a mouse. Please update and try it again.",
                 "evidence": [{"file": "history/Rubylight-releases.md", "quote": "**Numpad keys** work without a mouse."}]}
        self.assertEqual(triage.problems(self.work, self.reply(**fixed)), [])
        self.refused("published release", **{**fixed, "version": "9.0.0"})
        self.refused("published release", **{**fixed, "app": "nightjar"})
        self.refused("app is the one", **{**fixed, "app": None})
        self.refused("name the release", **{**fixed, "comment": fixed["comment"].replace("8.2.0", "The update")})
        # An old Nightjar says nothing about a fix in Rubylight.
        self.put("item.json", json.dumps({"versions": {"Rubylight": "8.2.0", "nightjar": "8.1.0"}}))
        self.refused("already runs Rubylight 8.2.0", **fixed)

    def test_a_known_issue_exists_and_is_quoted(self):
        known = {"action": "known", "issue": "nightjar#12",
                 "comment": "This is the same problem as nightjar#12, where you can follow it and find what helps until then.",
                 "evidence": [{"file": "issues/nightjar-12.md", "quote": "The picture is green on a Steam Deck."}]}
        self.assertEqual(triage.problems(self.work, self.reply(**known)), [])
        self.refused("names an earlier issue", **{**known, "issue": "nightjar#99"})
        self.refused("quote the line", **{**known, "evidence": None})
        for other in ("nightjar#123", "Rubylight#12", "#12"):
            self.refused("with its repository", **{**known, "comment": known["comment"].replace("nightjar#12", other)})

    def test_the_text_stays_short_plain_and_on_our_pages(self):
        good = self.reply()["comment"]
        for text, part in [("word " * 121, "121 words"), (f"## Cause\n{good}", "headings"), (f"{good} <img src=x>", "HTML"),
                           (f"{good} @someone", "@-mention"), (f"{good} See https://example.com/fix.exe", "link only"),
                           (f"{good} See https://github.com/RamazanKara/Rubylight/actions/runs/1", "link only"),
                           (f"{good} Your PC is 192.168.1.20.", "addresses"), (f"{good} Like #12.", "with its repository")]:
            self.refused(part, comment=text)
        self.refused("none takes no comment", action="none")
        link = "https://github.com/RamazanKara/Rubylight/releases/tag/v8.2.0"
        self.assertEqual(triage.problems(self.work, self.reply(comment=f"{good} [Rubylight 8.2.0]({link})")), [])

    def test_a_wish_quotes_the_report_and_says_nothing(self):
        wish = {"action": "wish", "reason": "new", "evidence": [{"file": "report.md", "quote": "Issue: judder with 144 fps"}]}
        self.assertEqual(triage.problems(self.work, wish), [])
        self.assertIn("give evidence", " ".join(triage.problems(self.work, {**wish, "evidence": []})))
        self.assertEqual(triage.problems(self.work, {**wish, "comment": "Vote for it."}), ["wish takes no comment"])

    def test_an_issue_of_the_other_app_becomes_a_link(self):
        for text in ("Same as nightjar#12.", "Same as RamazanKara/nightjar#12."):
            self.assertIn("Same as RamazanKara/nightjar#12.", triage.render(self.reply(comment=text)))


class Tools(Prepared):
    def call(self, name, second=False, looks=0, **arguments):
        request = {"id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}
        result = triage_tools.answer(self.work, triage_tools.tools(second), request, looks)
        return result["content"][0]["text"], result["isError"]

    def test_nothing_outside_the_four_places_is_read(self):
        for name in ("/etc/hostname", "/proc/self/environ", "logs/../item.json", "../secret", "item.json", "source/../../secret"):
            self.assertTrue(self.call("read", file=name)[1], name)
        for folder in ("..", "../..", "/etc"):
            text, failed = self.call("search", pattern="a", place="source", folder=folder)
            self.assertTrue(failed or text.startswith("There is no"), folder)

    @unittest.skipIf(sys.platform == "win32", "needs the right to make links")
    def test_a_link_in_a_checkout_leads_nowhere(self):
        (self.work.parent / "secret").write_text("key", encoding="utf-8")
        (self.work / "source/link").symlink_to(self.work.parent / "secret")
        self.assertTrue(self.call("read", file="source/link")[1])

    @unittest.skipUnless(shutil.which("grep"), "needs grep")
    def test_search_names_the_line_read_takes(self):
        text, failed = self.call("search", pattern="rtss is NOT", place="logs")
        self.assertFalse(failed)
        self.assertIn("1 matching lines\nlogs/1-host.log:2:", text)
        self.assertIn("docs/troubleshooting.md:3:", self.call("search", pattern="RTSS", place="source", folder="docs/troubleshooting.md")[0])
        self.assertIn(WARNING, self.call("read", file="logs/1-host.log", start=2, count=1)[0])

    def test_a_refused_reply_says_why_and_leaves_no_result(self):
        self.assertIn("Refused", self.call("reply", **self.reply(evidence=[]))[0])
        self.assertFalse((self.work / "reply.json").exists())
        self.assertIn("Accepted", self.call("reply", **self.reply())[0])
        self.assertTrue((self.work / "reply.json").exists())

    def test_a_run_ends(self):
        most = triage_tools.LOOKS_MAX
        self.assertIn("1 looks left", self.call("read", file="logs/1-host.log", looks=most - 1)[0])
        self.assertTrue(self.call("read", file="logs/1-host.log", looks=most + 1)[1])
        self.assertIn("Accepted", self.call("reply", looks=most + 1, **self.reply())[0])

    def test_the_second_look_can_only_judge(self):
        self.assertEqual(set(triage_tools.tools(True)), {"search", "read", "verdict"})
        self.assertTrue(self.call("reply", second=True, **self.reply())[1])

    def test_the_server_speaks_mcp(self):
        asked = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
                 {"jsonrpc": "2.0", "method": "notifications/initialized"},
                 {"jsonrpc": "2.0", "id": 2, "method": "tools/list"}]
        done = subprocess.run([sys.executable, "-B", str(ROOT / "tools/triage_tools.py"), str(self.work)], text=True,
                              input="".join(json.dumps(line) + "\n" for line in asked), capture_output=True, timeout=30, check=True)
        answers = [json.loads(line) for line in done.stdout.splitlines()]
        self.assertEqual([entry["id"] for entry in answers], [1, 2])
        self.assertEqual([tool["name"] for tool in answers[1]["result"]["tools"]], ["search", "read", "reply"])


class Look(Prepared):
    def setUp(self):
        super().setUp()
        self.put("overview.md", "Today: 2026-12-30")
        self.put("item.json", json.dumps({"repo": "Rubylight", "number": 7, "versions": {"Rubylight": "8.1.1"}}))
        self.asked = []

    def look(self, reply, verdict=None, codes=(0, 0)):
        """A look whose model runs hand in these results and end with these exit codes."""
        def run(command, cwd, **_):
            second = cwd.name == "run-second"
            self.asked.append(second)
            if (result := verdict if second else reply) is not None:
                (self.work / ("verdict.json" if second else "reply.json")).write_text(json.dumps(result), encoding="utf-8")
            return subprocess.CompletedProcess(command, codes[second])

        with mock.patch.object(triage.subprocess, "run", run):
            return triage.look(self.work)

    def test_a_reply_needs_the_second_looks_yes(self):
        result = self.look(self.reply(), {"post": True, "reason": "holds"})
        self.assertEqual((result["action"], triage.approved(result, "Rubylight#7")), ("setup", None))
        self.assertIsNotNone(triage.approved(result, "nightjar#7"))
        result = self.look(self.reply(), {"post": False, "reason": "it is a bug"})
        self.assertEqual((result["action"], result["drafted"], result["comment"]), ("none", "setup", ""))
        self.assertIn("RTSS", triage.summary(result))

    def test_silence_needs_no_second_look(self):
        self.look({"action": "none", "reason": "a new feature"})
        self.assertEqual(self.asked, [False])

    def test_a_failed_run_has_no_result(self):
        yes = {"post": True, "reason": "holds"}
        for given, codes in (([None], (0, 0)), ([self.reply()], (0, 0)), ([self.reply(), yes], (1, 0)), ([self.reply(), yes], (0, 1))):
            with self.assertRaises(RuntimeError):
                self.look(*given, codes=codes)
            self.assertFalse((self.work / "result.json").exists())

    def test_a_failed_run_says_why_without_the_key_or_the_account(self):
        limit = {"type": "provider.go-limit", "status": 429, "message": "monthly usage limit reached", "retryAfterMs": 86_400_000,
                 "response": {"body": "turn on Use balance at https://opencode.ai/console/org_01ABC/go"}}
        said = "\n".join(["not json", '"text"', json.dumps({"type": "text", "part": {"text": "a line of a log"}}),
                          json.dumps({"type": "error", "error": limit}), json.dumps({"type": "error", "error": "plain"})])

        def run(command, cwd, stdout, stderr, timeout, **_):
            stdout.write(said.encode())
            stderr.write(b"key-123 of org_01ABC\n::error::refused for alice@example.com\n")
            stdout.flush(), stderr.flush()
            if late:
                raise subprocess.TimeoutExpired(command, timeout)
            return subprocess.CompletedProcess(command, 1)

        for late in (False, True):
            with mock.patch.object(triage.subprocess, "run", run), mock.patch.dict(triage.os.environ, OPENCODE_API_KEY="key-123"), \
                    self.assertRaises(RuntimeError) as failed:
                triage.look(self.work)
            text = str(failed.exception)
            self.assertIn("stopped after 660 s" if late else "opencode exit 1", text)
            self.assertRegex(text, r"\nopencode: provider\.go-limit 429 monthly usage limit reached \(again from \d{4}-\d\d-\d\d ")
            self.assertIn("\nopencode: plain\nopencode: [key] of [account]\nopencode: ::error::refused for [removed]", text)
            for part in ("key-123", "org_01ABC", "alice", "a line of a log"):
                self.assertNotIn(part, text)

    def test_the_public_result_holds_no_quotes_and_nothing_personal(self):
        reason = r"The log at C:\Users\Alice\x and /home/bob/x names alice@example.com, 10.0.0.7 and 0a:1b:2c:3d:4e:5f."
        text = json.dumps(self.look({**self.reply(), "reason": reason}, {"post": False, "reason": reason}))
        for part in ("Alice", "alice", "bob", "10.0.0.7", "0a:1b", "the game is not capped"):
            self.assertNotIn(part, text)
        self.assertIn("logs/1-host.log", text)


class Posting(unittest.TestCase):
    TEXT = "Your log says RTSS is not installed, so nothing caps the game. Install RTSS and try again."

    def result(self, action="setup", **more):
        return {"action": action, "reason": "because", "comment": "" if action in triage.SILENT else self.TEXT, "for": "Rubylight#7",
                "files": ["logs/1-host.log"], "verdict": {"post": True, "reason": "holds"}, **more}

    def comment(self, login, body="text", at=1, role="NONE"):
        return {"user": {"login": login}, "body": body, "author_association": role, "created_at": f"2026-12-30T08:0{at}:00Z"}

    def bot(self, action, at=1):
        return self.comment(BOT, f"{triage.MARKER}{action} -->", at)

    def post(self, result, comments=(), dry_run=False, labels=(), **issue):
        sent = []

        def gh(path, *options):
            if options:
                sent.append((path.rsplit("/", 1)[1], *options))
            return json.dumps({"state": "open", "locked": False, "labels": [{"name": label} for label in labels],
                               "user": {"login": "author"}, **issue})

        with mock.patch.object(triage, "gh", gh), mock.patch.object(triage, "pages", lambda path: list(comments)):
            return triage.post(result, "Rubylight", 7, BOT, dry_run), sent

    def silent(self, *arguments, **more):
        said, sent = self.post(*arguments, **more)
        self.assertEqual(sent, [], said)
        return said

    def test_a_person_who_answered_wins(self):
        for role in ("OWNER", "MEMBER", "COLLABORATOR"):
            self.assertIn("a maintainer", self.silent(self.result(), [self.comment("someone", role=role)]))

    def test_only_open_issues(self):
        for issue in ({"state": "closed"}, {"locked": True}, {"pull_request": {}}):
            self.assertIn("not an open issue", self.silent(self.result(), **issue))

    def test_only_what_the_second_look_approved_for_this_issue(self):
        for change in ({"verdict": {"post": False}}, {"verdict": None}, {"files": []}, {"for": "nightjar#7"}):
            self.silent(self.result(**change))

    def test_one_reply_and_one_more_after_the_author_answered(self):
        answer = self.comment("author", "here", 2)
        self.assertEqual(self.post(self.result())[0], "posted")
        self.assertEqual(self.post(self.result(), [self.bot("ask"), answer])[0], "posted")
        self.silent(self.result(), [self.bot("ask")])
        self.silent(self.result(), [self.bot("ask", 3), answer])
        self.silent(self.result(), [self.bot("ask"), self.comment("someone", "me too", 2)])
        self.silent(self.result(), [self.bot("setup"), answer])
        self.silent(self.result(), [self.bot("ask"), answer, self.bot("ask", 3), self.comment("author", "again", 4)])
        self.assertEqual(self.post(self.result(), [self.comment("someone", f"{triage.MARKER}setup -->")])[0], "posted")

    def test_the_label_waits_for_the_file(self):
        waiting = ["needs info"]
        self.assertEqual(self.post(self.result("ask"))[1][-1], ("labels", "-f", "labels[]=needs info"))
        file = self.comment("author", "[log](https://github.com/user-attachments/files/1/butterpollo.log)", 2)
        self.assertEqual(self.post(self.result("none"), [self.bot("ask"), file], labels=waiting)[1],
                         [("needs%20info", "-X", "DELETE")])
        self.silent(self.result("none"), [self.bot("ask"), self.comment("author", "tomorrow", 2)], labels=waiting)
        self.silent(self.result("none"), [file], labels=waiting)

    def test_a_wish_loses_the_forms_label_before_it_gets_its_own(self):
        self.assertEqual(self.post(self.result("wish"), labels=["bug"])[1], [("bug", "-X", "DELETE"), ("labels", "-f", "labels[]=wish")])
        self.assertEqual(self.post(self.result("wish"))[1], [("labels", "-f", "labels[]=wish")])
        self.silent(self.result("wish", verdict={"post": False}))
        self.silent(self.result("wish"), [self.comment("someone", role="OWNER")])

    def test_a_dry_run_and_bad_wording_send_nothing(self):
        self.silent(self.result(), dry_run=True)
        self.silent(self.result(comment="Download https://example.com/fix.exe and run it to repair your stream."))


class Gather(unittest.TestCase):
    def test_versions_come_from_the_form(self):
        body = "### Nightjar version\n\n8.0.1\n\n### Host software and version\n\nRubylight 8.1\n\n### What happens\n\n1.2.3"
        self.assertEqual(triage.reported_versions(body), {"Rubylight": "8.1", "nightjar": "8.0.1"})
        self.assertEqual(triage.reported_versions(body.replace("Rubylight 8.1", "Sunshine 2026.1")), {"nightjar": "8.0.1"})
        self.assertLess(triage.number("8.2"), triage.number("v8.2.1"))
        self.assertLess(triage.number("8.9.0"), triage.number("8.10.0"))

    def test_an_archive_gives_only_text_and_only_names(self):
        packed = io.BytesIO()
        with zipfile.ZipFile(packed, "w") as archive:
            archive.writestr("logs/../../../butterpollo.log", "line")
            archive.writestr("crash.dmp", "dump")
        self.assertEqual(triage.unpack("b.zip", packed.getvalue()), [("b.zip-butterpollo.log", b"line")])
        self.assertEqual(triage.unpack("a.log", b"text"), [("a.log", b"text")])
        self.assertEqual(triage.unpack("a.log", b"\0\1"), [])

    def test_a_digest_counts_kinds_and_finds_starts(self):
        with tempfile.TemporaryDirectory() as folder:
            log = pathlib.Path(folder) / "host.log"
            log.write_text('2026-12-24T02:07:35Z  INFO host started version="8.1.1"\n' + "".join(
                f"2026-12-24T02:07:{second}Z  WARN slow frame ms={second}\n" for second in range(10, 40)), encoding="utf-8")
            text = triage.digest(log)
        self.assertIn('1: 2026-12-24T02:07:35Z  INFO host started version="8.1.1"', text)
        self.assertIn("1 kinds of warnings", text)
        self.assertIn("30 × 2: ", text)

    def test_a_folder_with_something_else_stays(self):
        with tempfile.TemporaryDirectory() as folder:
            mine = pathlib.Path(folder) / "mine.txt"
            mine.write_text("keep", encoding="utf-8")
            with self.assertRaises(SystemExit):
                triage.gather("Rubylight", 1, pathlib.Path(folder))
            self.assertTrue(mine.exists())

    def test_a_replay_starts_from_the_original_text(self):
        def edits(*nodes):
            answer = {"data": {"repository": {"issue": {"userContentEdits": {"nodes": list(nodes)}}}}}
            return mock.patch.object(triage, "gh", lambda *_: json.dumps(answer))

        with edits({"createdAt": "2026-12-02", "diff": "solved"}, {"createdAt": "2026-12-01", "diff": "first"}):
            self.assertEqual(triage.original_body("nightjar", 1, "solved"), "first")
        with edits():
            self.assertEqual(triage.original_body("nightjar", 1, "never edited"), "never edited")

    def test_a_replay_sees_only_the_past(self):
        def entry(number, created, **more):
            return {"number": number, "title": f"Issue {number}", "created_at": created, "closed_at": None, "body": "text",
                    "user": {"login": "someone", "type": "User"}, **more}

        answer = {"issue_url": "https://api.github.com/repos/RamazanKara/nightjar/issues/1", "body": "Fixed.",
                  "author_association": "OWNER", "user": {"login": "RamazanKara", "type": "User"}}
        data = {(repo, kind): [] for repo in triage.REPOS for kind in ("issues", "comments", "releases")}
        data["nightjar", "issues"] = [entry(1, "2026-12-01", closed_at="2026-12-09"), entry(2, "2026-12-05"), entry(3, "2026-12-08")]
        data["nightjar", "comments"] = [{**answer, "created_at": "2026-12-02"}, {**answer, "created_at": "2026-12-09", "body": "Later."}]
        with tempfile.TemporaryDirectory() as folder:
            issues = pathlib.Path(folder) / "issues"
            triage.write_issues(issues, data, "nightjar-2", "2026-12-05")
            self.assertEqual({file.name for file in issues.iterdir()}, {"nightjar-1.md", "index.md"})
            text = (issues / "nightjar-1.md").read_text(encoding="utf-8")
            index = (issues / "index.md").read_text(encoding="utf-8")
        self.assertIn("## RamazanKara (maintainer), 2026-12-02\nFixed.", text)
        self.assertNotIn("Later.", text)
        self.assertIn("issue by someone, opened 2026-12-01, open", text)
        self.assertIn("[issue by someone, opened 2026-12-01, open]", index)


class Workflow(unittest.TestCase):
    def setUp(self):
        self.jobs = yaml.safe_load((ROOT / ".github/workflows/triage.yml").read_text(encoding="utf-8"))["jobs"]

    def test_the_model_and_the_right_to_write_never_meet(self):
        look, post = (json.dumps(self.jobs[name]) for name in ("look", "post"))
        self.assertIn("OPENCODE_API_KEY", look)
        self.assertNotIn("PRETRIAGE_APP_KEY", look)
        self.assertNotIn("OPENCODE_API_KEY", post)
        self.assertEqual(self.jobs["look"]["permissions"], {"contents": "read", "issues": "read"})

    def test_only_a_run_that_posts_may_write(self):
        *_, app, post = self.jobs["post"]["steps"]

        def value(text, variable):
            """What GitHub makes of `${{ vars.TRIAGE_POST == 'true' && 'a' || 'b' }}`."""
            same, yes, no = re.fullmatch(r"\$\{\{ vars\.TRIAGE_POST (==|!=) 'true' && '([^']+)' \|\| '([^']*)' \}\}", text).groups()
            return yes if (variable == "true") == (same == "==") else no

        for variable, right, mode in (("true", "write", ""), ("false", "read", "--dry-run"), ("", "read", "--dry-run")):
            self.assertEqual(value(app["with"]["permission-issues"], variable), right)
            self.assertEqual(value(post["env"]["MODE"], variable), mode)
        self.assertEqual([name for name in app["with"] if name.startswith("permission-")], ["permission-issues"])
        self.assertEqual(self.jobs["post"]["permissions"], {"contents": "read"})

    def test_text_from_an_issue_never_becomes_a_command(self):
        for job in self.jobs.values():
            for step in job["steps"]:
                self.assertNotIn("${{", step.get("run", ""))

    def test_nightjar_calls_the_same_file(self):
        client = yaml.safe_load((ROOT / "client/.github/workflows/triage.yml").read_text(encoding="utf-8"))
        self.assertEqual(client["jobs"]["triage"]["uses"], "RamazanKara/Rubylight/.github/workflows/triage.yml@main")


if __name__ == "__main__":
    unittest.main()
