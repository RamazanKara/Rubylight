"""The triage bot's only tools: search and read one prepared folder, and hand in a result (MCP over stdio).

The model reads text written by strangers, so it gets no shell, no network and no path outside
the folder `triage.py gather` prepared. `reply` and `verdict` check what they are given and tell
the model what is wrong, so it can correct itself before anything reaches GitHub.
"""

import json
import pathlib
import subprocess
import sys

import triage

PLACES = ("logs", "source", "issues", "history")
LINE_MAX = 600
READ_MAX = 400
ANSWER_MAX = 24_000
LOOKS_MAX = 45  # searches and reads in one run; from three quarters on, each answer says how many are left

TEXT = {"type": "string"}
SEARCH = {
    "name": "search",
    "description": "Search files with an extended regular expression, ignoring case. Answers with the number of "
                   "matching lines, then `file:line: text`. In logs you get the first and the last matches.",
    "inputSchema": {"type": "object", "required": ["pattern", "place"], "properties": {
        "pattern": TEXT,
        "place": {"type": "string", "enum": list(PLACES), "description": "logs: the reporter's files. source: both "
                  "apps' code and guides (client/ is Nightjar). issues: every earlier issue with its answers. "
                  "history: release notes and commits."},
        "files": {"type": "string", "description": "Only file names matching this glob, such as *.rs or *.md"},
        "folder": {"type": "string", "description": "Only below this folder of the place, such as docs or client/docs"},
        "limit": {"type": "integer", "description": "Most lines to return, 40 unless given, at most 120"}}},
}
READ = {
    "name": "read",
    "description": "Read lines of one file, named as search names it (logs/…, source/…, issues/…, history/…).",
    "inputSchema": {"type": "object", "required": ["file"], "properties": {
        "file": TEXT, "start": {"type": "integer", "description": "First line, from 1"},
        "count": {"type": "integer", "description": f"Lines, 120 unless given, at most {READ_MAX}"}}},
}
REPLY = {
    "name": "reply",
    "description": "Hand in your result, once. If it is refused, correct what is named and hand it in again.",
    "inputSchema": {"type": "object", "required": ["action", "reason"], "properties": {
        "action": {"type": "string", "enum": list(triage.ACTIONS)},
        "reason": {"type": "string", "description": "For the run's log: why this action, in one or two sentences"},
        "comment": {"type": "string", "description": "What the reporter reads. Empty for wish and none"},
        "evidence": {"type": "array", "description": "What proves the comment; for ask, the guide or code that says where to get it or what it shows; for wish, the sentence of report.md that asks for it. Empty for none", "items": {
            "type": "object", "required": ["file", "quote"], "properties": {
                "file": TEXT, "quote": {"type": "string", "description": "Copied exactly from one line of the file"}}}},
        "app": {"type": "string", "enum": list(triage.REPOS), "description": "fixed: the app that has the fix"},
        "version": {"type": "string", "description": "fixed: the release of that app that has it, or next"},
        "issue": {"type": "string", "description": "known: the earlier issue, as Rubylight#12 or nightjar#12"}}},
}
VERDICT = {
    "name": "verdict",
    "description": "Hand in your verdict on the drafted reply, once.",
    "inputSchema": {"type": "object", "required": ["post", "reason"], "properties": {
        "post": {"type": "boolean"}, "reason": TEXT}},
}


def clip(line, limit=LINE_MAX):
    return line if len(line) <= limit else f"{line[:limit]} [… {len(line) - limit} more characters]"


def placed(work, name):
    """A path in one of the places, so a run never reads its own configuration or records."""
    place = name.split("/")[0]
    path = triage.inside(work, name)
    if place not in PLACES or not path.is_relative_to((work / place).resolve()):
        raise ValueError(f"{name} is not in {', '.join(PLACES)}")
    return path


def search(work, pattern, place, files=None, folder=None, limit=40):
    if place not in PLACES:
        raise ValueError(f"place is one of {', '.join(PLACES)}")
    base = placed(work, f"{place}/{folder or ''}")
    if not base.exists():
        return f"There is no {place}/{folder or ''}."
    limit = max(1, min(int(limit), 120))
    target = "."
    if base.is_file():
        base, target, folder = base.parent, f"./{base.name}", str(pathlib.PurePosixPath(folder).parent)
    command = ["grep", "-rnHIiE", "--exclude-dir=.git", "--exclude-dir=node_modules"]
    if files:
        command.append(f"--include={files}")
    # grep's matching has no runaway patterns, unlike Python's `re` with a pattern from outside.
    found = subprocess.run([*command, "-e", pattern, "--", target], cwd=base, capture_output=True, timeout=60)
    if found.returncode > 1:
        raise ValueError(found.stderr.decode("utf-8", "replace").strip()[:300])
    lines = found.stdout.decode("utf-8", "replace").splitlines()
    prefix = pathlib.PurePosixPath(place, folder or "")
    lines = [f"{prefix}/{line.removeprefix('./')}" for line in lines]
    shown = lines
    if len(lines) > limit:
        half = limit // 2 if place == "logs" else 0
        shown = lines[:limit - half] + ["…"] + (lines[-half:] if half else [])
    return "\n".join([f"{len(lines)} matching lines", *(clip(line) for line in shown)])


def read(work, file, start=1, count=120):
    path = placed(work, file)
    if not path.is_file():
        raise ValueError(f"no file {file}")
    start, count = max(1, int(start)), max(1, min(int(count), READ_MAX))
    out, total = [], 0
    with path.open(encoding="utf-8", errors="replace") as lines:
        for total, line in enumerate(lines, 1):
            if start <= total < start + count:
                out.append(f"{total}: {clip(line.rstrip(), 1500)}")
    return "\n".join([f"{file}, {total} lines", *out])


def reply(work, **result):
    problems = triage.problems(work, result)
    if problems:
        return "Refused:\n" + "\n".join(f"- {problem}" for problem in problems)
    (work / "reply.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    return "Accepted. You are done."


def verdict(work, post, reason):
    (work / "verdict.json").write_text(json.dumps({"post": post is True, "reason": reason}, indent=1), encoding="utf-8")
    return "Accepted. You are done."


def tools(second):
    return {tool["name"]: (tool, run) for tool, run in
            ((SEARCH, search), (READ, read), (VERDICT, verdict) if second else (REPLY, reply))}


def answer(work, offered, request, looks=0):
    """The result of one JSON-RPC request; `looks` counts the searches and reads so far, this one included."""
    method, params = request.get("method"), request.get("params") or {}
    if method == "initialize":
        return {"protocolVersion": params.get("protocolVersion", "2025-06-18"), "capabilities": {"tools": {}},
                "serverInfo": {"name": "triage", "version": "1"}}
    if method == "tools/list":
        return {"tools": [tool for tool, _ in offered.values()]}
    if method == "tools/call":
        last = "verdict" if "verdict" in offered else "reply"
        if looks > LOOKS_MAX and params.get("name") != last:
            return {"content": [{"type": "text", "text": f"No looks left. Hand in your result with {last} now."}], "isError": True}
        try:
            text = offered[params["name"]][1](work, **(params.get("arguments") or {}))
            failed = False
        except (KeyError, TypeError, ValueError, OSError, subprocess.TimeoutExpired) as error:
            text, failed = f"{type(error).__name__}: {error}", True
        if len(text) > ANSWER_MAX:
            text = f"{text[:ANSWER_MAX]}\n[… cut; ask for less]"
        if looks > LOOKS_MAX * 3 // 4 and params.get("name") != last:
            text += f"\n\n{LOOKS_MAX - looks} looks left, then hand in your result with {last}."
        return {"content": [{"type": "text", "text": text}], "isError": failed}
    return {}


def main(argv):
    work = pathlib.Path(argv[0]).resolve()
    offered = tools(second="--second" in argv)
    looks = 0
    with (work / "calls.jsonl").open("a", encoding="utf-8") as calls:
        for line in sys.stdin:
            request = json.loads(line)
            if "id" not in request:
                continue
            looks += request.get("method") == "tools/call" and request["params"].get("name") in ("search", "read")
            result = answer(work, offered, request, looks)
            if request.get("method") == "tools/call":
                calls.write(json.dumps({"call": request["params"], "answer": result["content"][0]["text"][:400]}) + "\n")
                calls.flush()
            print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)


if __name__ == "__main__":
    main(sys.argv[1:])
