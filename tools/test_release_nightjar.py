"""Replay Nightjar's dry-run metadata without contacting GitHub."""
import datetime as dt
import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import release_nightjar as nj  # noqa: E402


HOST, TREE, SHA = "a" * 40, "b" * 40, "c" * 40


class NightjarEvidence(unittest.TestCase):
    def setUp(self):
        self.tag = None
        self.main = {"sha": SHA, "commit": {"tree": {"sha": TREE}}}
        self.run = dict(id=45, run_attempt=2, head_sha=SHA, head_branch="main", event="workflow_dispatch",
                        display_title="Release dry run", path=".github/workflows/release.yml",
                        head_repository=dict(full_name=nj.REPO), status="completed", conclusion="success")
        self.jobs = [dict(name=name, run_id=45, run_attempt=2, head_sha=SHA, conclusion="success") for name in (
            "preflight", "desktop-windows (x86_64, windows-latest, rust)", "desktop-windows (arm64, windows-11-arm, rust)",
            "desktop-linux (x86_64, ubuntu-22.04, ...)", "android", "webos (standard)", "webos (root)",
            "tv-packages", "sign-windows", "release")]
        self.jobs[-1]["steps"] = [dict(name=f"{verb} release provenance", conclusion="success")
                                  for verb in ("Generate", "Upload")]
        names = ("release-provenance", "desktop-linux-x86_64", "windows-release", "android-release", "webos-release")
        self.items = [dict(name=name, id=index, workflow_run=dict(id=45, head_sha=SHA), expired=False,
                           size_in_bytes=100, expires_at="2099-01-01T10:00:00Z") for index, name in enumerate(names, 1)]

    def get(self, repo, path):
        self.assertEqual(repo, "RamazanKara/nightjar")
        return {
            "git/matching-refs/tags/v8.1.3": [dict(ref="refs/tags/v8.1.3", object=dict(type="commit", sha=SHA))]
            if self.tag else [dict(ref="refs/tags/v8.1.3-rc.2")],
            f"commits/{SHA}": self.tag,
            "commits/main": self.main,
            "actions/workflows/release.yml/runs": {"workflow_runs": [self.run]},
            "actions/runs/45": self.run,
            "actions/runs/45/jobs": {"jobs": self.jobs},
            "actions/runs/45/artifacts": {"artifacts": self.items, "total_count": len(self.items)},
        }[path.split("?")[0]]

    def dry_run(self):
        return nj.inspect(HOST, TREE, "8.1.3", self.get)["checks"][1]["status"]

    def test_both_tv_variants_and_the_combined_package_must_pass(self):
        self.assertEqual(self.dry_run(), "passed")
        for name in ("webos (standard)", "webos (root)", "tv-packages"):
            job = next(item for item in self.jobs if item["name"] == name)
            job["conclusion"] = "skipped"
            self.assertEqual(self.dry_run(), "unverified", name)
            job["conclusion"] = "success"

    def test_exact_tag_after_main_advanced_still_needs_provenance(self):
        self.tag, self.main = self.main, None
        result = nj.inspect(HOST, TREE, "8.1.3", self.get)
        self.assertEqual(result["mirror_sha"], SHA)
        self.assertTrue(result["tagged"])
        self.assertEqual([x["status"] for x in result["checks"]], ["passed", "passed", "manual"])
        self.assertEqual(result["checks"][-1]["evidence_id"], "45:2:4:2:1:5:3")
        self.assertEqual([x["id"] for x in result["follow_up"]], ["nightjar_apple", "nightjar_play"])

    def test_exact_ref_annotated_tag_and_unknown_lookup(self):
        self.assertEqual(nj.tagged_commit(self.get, nj.REPO, "8.1.3"), (False, None))
        self.assertEqual(nj.tagged_commit(lambda *_: None, nj.REPO, "8.1.3"), (None, None))

        def get(repo, path):
            return {
                "git/matching-refs/tags/v8.1.3": [dict(ref="refs/tags/v8.1.3", object=dict(type="tag", sha=HOST))],
                f"git/tags/{HOST}": dict(object=dict(type="commit", sha=SHA)),
            }[path]

        self.assertEqual(nj.tagged_commit(get, nj.REPO, "8.1.3"), (True, SHA))

    def test_new_attempt_or_provenance_invalidates_review(self):
        def evidence():
            return nj.inspect(HOST, TREE, "8.1.3", self.get)["checks"][-1]["evidence_id"]

        original = evidence()
        self.run["run_attempt"] += 1
        rerun = evidence()
        self.assertNotEqual(original, rerun)
        self.items[0]["id"] += 900
        self.assertNotEqual(rerun, evidence())
        changed = evidence()
        self.items[2]["id"] += 800
        self.assertNotEqual(changed, evidence())
        self.jobs[0]["run_attempt"] = 4
        self.assertEqual(self.dry_run(), "unverified")

    def test_attempt_changed_after_listing_jobs(self):
        def get(repo, path):
            return dict(self.run, run_attempt=3) if path == "actions/runs/45" else self.get(repo, path)

        result = nj.inspect(HOST, TREE, "8.1.3", get)
        self.assertEqual(result["checks"][-1]["status"], "unverified")
        self.assertNotIn("evidence_id", result["checks"][-1])

    def test_conflicting_tag_cannot_borrow_from_main(self):
        self.tag = {"sha": SHA, "commit": {"tree": {"sha": HOST}}}
        result = nj.inspect(HOST, TREE, "8.1.3", self.get)
        self.assertIsNone(result["mirror_sha"])
        self.assertEqual(result["checks"][0]["status"], "stale")

    def test_other_revision_fork_workflow_branch_event_or_title_is_not_evidence(self):
        for field, value in (("head_sha", HOST), ("head_repository", {"full_name": "fork/nightjar"}),
                             ("path", "other.yml"), ("head_branch", "other"), ("event", "push"),
                             ("display_title", "Refresh the feeds")):
            with self.subTest(field=field):
                old, self.run[field] = self.run[field], value
                self.assertEqual(self.dry_run(), "missing")
                self.run[field] = old

    def test_pending_failed_skipped_or_no_evidence(self):
        self.run["status"] = "in_progress"
        self.assertEqual(self.dry_run(), "pending")
        self.run.update(status="completed", conclusion="failure")
        self.assertEqual(self.dry_run(), "failed")
        self.run.update(conclusion="success")
        self.jobs[2]["conclusion"] = "skipped"
        self.assertEqual(self.dry_run(), "unverified")
        self.jobs[2]["conclusion"] = "success"
        self.jobs[-1]["steps"].pop()
        self.assertEqual(self.dry_run(), "unverified")
        self.assertIsNone(nj.inspect(HOST, TREE, "8.1.3", lambda *_: None)["mirror_sha"])

    def test_artifacts_belong_to_one_run_and_must_last_through_promotion(self):
        self.assertEqual(self.dry_run(), "passed")
        self.items[0]["expired"] = True
        self.assertEqual(self.dry_run(), "expired")
        self.items[0]["expired"] = False
        soon = dt.datetime.now(dt.timezone.utc) + dt.timedelta(minutes=28)
        self.items.append(dict(self.items[0]))
        self.assertEqual(self.dry_run(), "unverified")
        self.items.pop()
        self.items[0]["workflow_run"]["id"] = 44
        self.assertEqual(self.dry_run(), "stale")
        self.items[0]["workflow_run"]["id"] = 45
        self.items[0]["expires_at"] = soon.isoformat()
        self.assertEqual(self.dry_run(), "expired")
        self.items.pop(0)
        self.assertEqual(self.dry_run(), "missing")
