"""Release regression tests: isolated fake REST API, no network/token."""
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location("pm_release", Path(__file__).resolve().parents[1] / "release.py")
pm = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pm)
SHA = "a" * 40
OTHER = "b" * 40


class FakeGitHub:
    repo = "test/process-monitor"

    def __init__(self):
        self.main = SHA
        self.tags = {}
        self.objects = {}
        self.releases = {}
        self.assets = {}
        self.calls = []
        self.prior = []
        self.comparison = "ahead"
        self.fail_upload = False
        self.bad_digest = False
        self.fail_after_publish = False
        self.advance_after_upload = False

    def get(self, path, *, missing=False):
        if path == "git/ref/heads/main":
            return {"object": {"sha": self.main}}
        if path.startswith("git/ref/tags/"):
            value = self.tags.get(path.split("/")[-1])
            if value is None and not missing:
                raise pm.ReleaseError("Not found")
            return copy.deepcopy(value)
        if path.startswith("git/tags/"):
            return copy.deepcopy(self.objects[path.split("/")[-1]])
        if path.startswith("compare/"):
            self.calls.append(("COMPARE", path))
            return {"status": self.comparison}
        if path == "releases/latest":
            return copy.deepcopy(self.releases[1])
        if path.startswith("releases/"):
            return copy.deepcopy(self.releases[int(path.split("/")[1])])
        raise AssertionError(path)

    def pages(self, path):
        if path == "releases":
            return copy.deepcopy(self.prior + list(self.releases.values()))
        if path == "tags":
            return [{"name": t} for t in self.tags]
        if path == "releases/1/assets":
            return copy.deepcopy(list(self.assets.values()))
        raise AssertionError(path)

    def request(self, method, path, payload=None, *, asset=None):
        self.calls.append((method, path))
        if (method, path) == ("POST", "git/tags"):
            self.objects["c" * 40] = {
                "tag": payload["tag"], "message": payload["message"],
                "object": {"type": "commit", "sha": payload["object"]}}
            return {"sha": "c" * 40}
        if (method, path) == ("POST", "git/refs"):
            tag = payload["ref"].split("/")[-1]
            if tag in self.tags:
                raise pm.ReleaseError("duplicate ref")
            self.tags[tag] = {"object": {"type": "tag", "sha": payload["sha"]}}
            return self.tags[tag]
        if path == "releases/generate-notes":
            self.calls.append(("NOTES", payload.get("previous_tag_name")))
            return {"body": "Generated notes"}
        if (method, path) == ("POST", "releases"):
            self.releases[1] = {**payload, "id": 1, "html_url": "https://github.com/test/process-monitor/releases/1"}
            return copy.deepcopy(self.releases[1])
        if path.startswith("releases/1/assets?name="):
            name = asset.name
            data = asset.read_bytes()
            if self.fail_upload:
                self.fail_upload = False
                self.assets[name] = {"id": 1, "name": name, "state": "starter", "size": 0}
                raise pm.ReleaseError("upstream 502")
            value = {"id": len(self.assets) + 1, "name": name, "state": "uploaded",
                     "size": len(data), "digest": "sha256:" + hashlib.sha256(data).hexdigest()}
            if self.bad_digest:
                value["digest"] = "sha256:" + "0" * 64
            self.assets[name] = value
            if self.advance_after_upload:
                self.main = OTHER
            return copy.deepcopy(value)
        if method == "DELETE" and path.startswith("releases/assets/"):
            asset_id = int(path.split("/")[-1])
            name = next(n for n, a in self.assets.items() if a["id"] == asset_id)
            del self.assets[name]
            return None
        if (method, path) == ("PATCH", "releases/1"):
            self.releases[1].update(payload)
            self.releases[1]["immutable"] = True
            if self.fail_after_publish:
                self.fail_after_publish = False
                raise pm.ReleaseError("response lost")
            return copy.deepcopy(self.releases[1])
        raise AssertionError((method, path))

    def writes(self):
        return [c for c in self.calls if c[0] in ("POST", "PATCH", "DELETE")]


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.dist = self.root / "dist"
        self.dist.mkdir()
        self.api = FakeGitHub()
        (self.root / "docs" / "releases").mkdir(parents=True)
        (self.root / "docs" / "releases" / "first-release.md").write_text("First release overview")
        self.prepare("0.1.0")

    def prepare(self, version, preview=True):
        self.expected = pm.identity(version, SHA, "1234", preview)
        (self.root / "Cargo.toml").write_text(f'[package]\nname = "process-monitor"\nversion = "{version}"\n')
        (self.root / "Cargo.lock").write_text(f'[[package]]\nname = "process-monitor"\nversion = "{version}"\n')
        self.name = f"process-monitor-{version}-windows-x64.exe"
        self.zip = self.dist / self.name
        self.zip.write_bytes(b"tested exe")
        self.checksum()
        (self.dist / "build-info.json").write_text(json.dumps({
            "sha": SHA, "version": version, "cargo_inputs": pm.input_hashes(self.root, version),
            "arch": "X64", "os": "Windows", "rustc": "rustc 1.99.0 (test)"}))

    def checksum(self):
        (self.dist / "SHA256SUMS.txt").write_bytes(
            (hashlib.sha256(self.zip.read_bytes()).hexdigest() + "  " + self.name + "\n").encode("ascii"))

    def publish(self, dry_run=False):
        pm.publish(self.api, self.expected, self.root, self.dist, dry_run=dry_run)

    def select(self):
        return pm.select_version(self.api, self.root, SHA, "1234", True)

    def prior_release(self, tag, sha=OTHER):
        self.api.tags[tag] = {"object": {"type": "commit", "sha": sha}}
        self.api.prior.append({"tag_name": tag, "draft": False, "prerelease": True})

    def test_automatic_first_release_uses_cargo_baseline(self):
        self.prepare("0.2.0")
        self.assertEqual(self.select(), "0.2.0")
        self.assertEqual(self.api.writes(), [])

    def test_next_version_numeric_order_and_baseline_floor(self):
        self.prior_release("v0.9.9")
        self.prior_release("v0.10.9")
        self.assertEqual(self.select(), "0.10.10")
        self.prepare("0.11.0")
        self.assertEqual(self.select(), "0.11.0")

    def test_followup_publication_uses_versioned_source_inputs(self):
        self.prepare("0.2.0")
        self.prior_release("v0.2.0")
        baseline = {name: (self.root / name).read_text() for name in ("Cargo.toml", "Cargo.lock")}
        chosen = self.select()
        self.assertEqual(chosen, "0.2.1")
        self.prepare(chosen)
        for name, content in baseline.items():
            (self.root / name).write_text(content)
        self.publish()
        self.assertEqual(self.api.releases[1]["tag_name"], "v0.2.1")
        self.assertEqual(pm.read_version(self.root), "0.2.0")
        self.assertIn(self.name, self.api.assets)
        self.assertNotIn("First release overview", self.api.releases[1]["body"])
        self.assertIn("Generated notes", self.api.releases[1]["body"])

    def test_selection_rejects_missing_published_tag(self):
        self.api.prior.append({"tag_name": "v0.1.0", "draft": False})
        with self.assertRaisesRegex(pm.ReleaseError, "missing its version tag"):
            self.select()

    def test_first_release_notes_explain_download_and_preview(self):
        self.publish()
        body = self.api.releases[1]["body"]
        self.assertIn("First release overview", body)
        self.assertIn("No installer is needed", body)
        self.assertIn("Preview:", body)
        self.assertIn("Generated notes", body)

    def test_same_commit_is_noop(self):
        self.prior_release("v0.1.0", SHA)
        self.assertIsNone(self.select())
        self.assertEqual(self.api.writes(), [])

    def test_pending_release_can_only_resume_its_owner(self):
        _, manifest = pm.assets_for(self.dist, self.expected)
        pm.create_tag(self.api, "v0.1.0", manifest)
        self.assertEqual(self.select(), "0.1.0")
        with self.assertRaisesRegex(pm.ReleaseError, "original release run"):
            pm.select_version(self.api, self.root, SHA, "9999", True)

    def test_selection_rejects_stale_main_and_diverged_history(self):
        self.api.main = OTHER
        with self.assertRaisesRegex(pm.ReleaseError, "main moved"):
            self.select()
        self.api.main = SHA
        self.prior_release("v0.1.0")
        self.api.comparison = "diverged"
        with self.assertRaisesRegex(pm.ReleaseError, "not an ancestor"):
            self.select()

    def test_version_assignment_preserves_locked_dependencies(self):
        lock = self.root / "Cargo.lock"
        with lock.open("a", encoding="utf-8") as output:
            output.write('\n[[package]]\nname = "dependency"\nversion = "0.1.0"\nsource = "registry+https://example.invalid"\n')
        hashes = pm.input_hashes(self.root, "0.1.1")
        pm.apply_version(self.root, "0.1.1")
        self.assertEqual(pm.read_version(self.root), "0.1.1")
        self.assertIn('name = "dependency"\nversion = "0.1.0"', lock.read_text())
        self.assertEqual(pm.input_hashes(self.root, "0.1.1"), hashes)

    def test_build_version_inputs_mismatch_blocks_publication(self):
        path = self.dist / "build-info.json"
        info = json.loads(path.read_text())
        info["cargo_inputs"]["Cargo.lock"] = "0" * 64
        path.write_text(json.dumps(info))
        with self.assertRaisesRegex(pm.ReleaseError, "Cargo inputs"):
            self.publish()
        self.assertEqual(self.api.writes(), [])

    def test_numeric_version_order_and_initial_preview(self):
        self.assertGreater(pm.version("0.10.0"), pm.version("0.9.9"))
        for bad in ["v0.1.0", "0.01.0", "0.1", "0.1.0-rc.1"]:
            with self.assertRaises(pm.ReleaseError):
                pm.version(bad)
        with self.assertRaises(pm.ReleaseError):
            pm.identity("0.1.0", SHA, "1234", False)
        with self.assertRaises(pm.ReleaseError):
            pm.identity("0.2.0", SHA, "1234", False)

    def test_cargo_lock_mismatch(self):
        (self.root / "Cargo.lock").write_text('[[package]]\nname="process-monitor"\nversion="0.0.0"\n')
        with self.assertRaisesRegex(pm.ReleaseError, "versions differ"):
            pm.preflight(self.api, self.expected, self.root)
        self.assertEqual(self.api.writes(), [])

    def test_dry_run_no_mutation(self):
        self.publish(dry_run=True)
        self.assertEqual(self.api.writes(), [])
        self.assertEqual(self.api.tags, {})

    def test_stale_main_and_higher_version(self):
        self.api.main = OTHER
        with self.assertRaisesRegex(pm.ReleaseError, "main moved"):
            self.publish()
        self.api.main = SHA
        self.api.tags["v0.10.0"] = {}
        with self.assertRaisesRegex(pm.ReleaseError, "Higher version"):
            self.publish()
        self.assertEqual(self.api.writes(), [])

    def test_unowned_tag_is_rejected(self):
        self.api.tags["v0.1.0"] = {"object": {"type": "commit", "sha": SHA}}
        with self.assertRaisesRegex(pm.ReleaseError, "not an owned"):
            self.publish()
        self.assertEqual(self.api.writes(), [])

    def test_wrong_build_commit_no_writes(self):
        path = self.dist / "build-info.json"
        info = json.loads(path.read_text())
        info["sha"] = OTHER
        path.write_text(json.dumps(info))
        with self.assertRaisesRegex(pm.ReleaseError, "metadata"):
            self.publish()
        self.assertEqual(self.api.writes(), [])

    def test_previous_missing_tag_refuses_publish(self):
        self.prepare("0.2.0")
        self.api.prior = [{"tag_name": "v0.1.0", "draft": False, "prerelease": True}]
        with self.assertRaises(pm.ReleaseError):
            self.publish()
        self.assertEqual(self.api.writes(), [])

    def test_bad_checksum_no_writes(self):
        self.zip.write_bytes(b"tampered")
        with self.assertRaisesRegex(pm.ReleaseError, "Checksum"):
            self.publish()
        self.assertEqual(self.api.writes(), [])

    def test_preview_publication_and_idempotent_verification(self):
        self.publish()
        self.assertFalse(self.api.releases[1]["draft"])
        self.assertTrue(self.api.releases[1]["prerelease"])
        self.assertEqual(self.api.releases[1]["make_latest"], "false")
        self.assertEqual(set(self.api.assets), {self.name, "SHA256SUMS.txt"})
        writes = self.api.writes().copy()
        self.publish()
        self.assertEqual(self.api.writes(), writes)
        self.expected["run"] = "9999"
        with self.assertRaisesRegex(pm.ReleaseError, "another release run"):
            self.publish()

    def test_resume_failed_upload_same_run(self):
        self.api.fail_upload = True
        with self.assertRaisesRegex(pm.ReleaseError, "502"):
            self.publish()
        self.assertTrue(self.api.releases[1]["draft"])
        self.assertEqual(self.api.assets[self.name]["state"], "starter")
        self.publish()
        self.assertFalse(self.api.releases[1]["draft"])
        self.assertIn(("DELETE", "releases/assets/1"), self.api.writes())
        self.assertEqual(self.api.writes().count(("POST", "git/refs")), 1)

    def test_tag_only_resume_and_wrong_bytes(self):
        paths, manifest = pm.assets_for(self.dist, self.expected)
        pm.create_tag(self.api, "v0.1.0", manifest)
        self.zip.write_bytes(b"rebuilt bytes")
        self.checksum()
        with self.assertRaisesRegex(pm.ReleaseError, "different artifact bytes"):
            self.publish()
        self.zip.write_bytes(b"tested exe")
        self.checksum()
        self.publish()
        self.assertFalse(self.api.releases[1]["draft"])
        self.assertEqual(self.api.writes().count(("POST", "git/refs")), 1)

    def test_resume_reuses_matching_asset_without_overwrite(self):
        paths, manifest = pm.assets_for(self.dist, self.expected)
        pm.create_tag(self.api, "v0.1.0", manifest)
        pm.create_draft(self.api, "v0.1.0", manifest, None, self.root)
        self.api.request("POST", "releases/1/assets?name=" + self.name, asset=paths[self.name])
        writes = self.api.writes().copy()
        self.publish(dry_run=True)
        self.assertEqual(self.api.writes(), writes)
        self.publish()
        self.assertEqual(self.api.writes().count(("POST", "releases/1/assets?name=" + self.name)), 1)
        self.assertFalse(self.api.releases[1]["draft"])

    def test_unexpected_asset_is_not_deleted(self):
        paths, manifest = pm.assets_for(self.dist, self.expected)
        pm.create_tag(self.api, "v0.1.0", manifest)
        pm.create_draft(self.api, "v0.1.0", manifest, None, self.root)
        self.api.assets["foreign.zip"] = {"id": 99, "name": "foreign.zip", "state": "starter", "size": 0}
        writes = self.api.writes().copy()
        with self.assertRaisesRegex(pm.ReleaseError, "Unexpected or duplicate"):
            self.publish()
        self.assertEqual(self.api.writes(), writes)
        self.assertTrue(self.api.releases[1]["draft"])

    def test_wrong_remote_digest_prevents_publication(self):
        self.api.bad_digest = True
        with self.assertRaises(pm.ReleaseError):
            self.publish()
        self.assertTrue(self.api.releases[1]["draft"])
        writes = self.api.writes().copy()
        self.api.bad_digest = False
        with self.assertRaisesRegex(pm.ReleaseError, "digest mismatch"):
            self.publish()
        self.assertEqual(self.api.writes(), writes)

    def test_main_moves_after_upload(self):
        self.api.advance_after_upload = True
        with self.assertRaisesRegex(pm.ReleaseError, "main moved"):
            self.publish()
        self.assertTrue(self.api.releases[1]["draft"])
        self.assertNotIn(("PATCH", "releases/1"), self.api.writes())

    def test_previous_preview_and_regular_latest(self):
        self.prepare("0.11.0", False)
        self.api.tags["v0.10.0"] = {"object": {"type": "tag", "sha": "d" * 40}}
        self.api.objects["d" * 40] = {"object": {"type": "commit", "sha": OTHER}}
        self.api.prior = [
            {"tag_name": "v0.2.0", "draft": False, "prerelease": False},
            {"tag_name": "v0.10.0", "draft": False, "prerelease": True},
        ]
        self.publish()
        self.assertIn(("NOTES", "v0.10.0"), self.api.calls)
        self.assertIn(("COMPARE", f"compare/{OTHER}...{SHA}"), self.api.calls)
        self.assertEqual(self.api.releases[1]["make_latest"], "true")

    def test_previous_must_be_ancestor(self):
        self.prepare("0.2.0")
        self.api.prior = [{"tag_name": "v0.1.0", "draft": False, "prerelease": True}]
        self.api.tags["v0.1.0"] = {"object": {"type": "commit", "sha": OTHER}}
        self.api.comparison = "diverged"
        with self.assertRaisesRegex(pm.ReleaseError, "not an ancestor"):
            self.publish()
        self.assertEqual(self.api.writes(), [])

    def test_lost_publish_response_verifies_without_writes(self):
        self.api.fail_after_publish = True
        with self.assertRaisesRegex(pm.ReleaseError, "response lost"):
            self.publish()
        self.assertFalse(self.api.releases[1]["draft"])
        writes = self.api.writes().copy()
        self.publish()
        self.assertEqual(self.api.writes(), writes)


if __name__ == "__main__":
    unittest.main()
