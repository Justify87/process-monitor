"""Main-only release policy and resumable publication; stdlib only.

All writes are confined to publish(). A run may resume its own tag/draft
only with the same commit, run ID, preview intent and exact asset hashes.
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request


class ReleaseError(RuntimeError):
    pass


def require(condition, message):
    if not condition:
        raise ReleaseError(message)


def version(value):
    require(isinstance(value, str) and len(value) <= 64 and
            re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", value),
            "Expected numeric SemVer X.Y.Z without v")
    return tuple(map(int, value.split(".")))


def tag_version(tag):
    if isinstance(tag, str) and tag.startswith("v"):
        try:
            return version(tag[1:])
        except ReleaseError:
            pass
    return None


def read_version(root):
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))
    name = manifest["package"]["name"]
    value = manifest["package"]["version"]
    require(name == "process-monitor", "Unexpected Cargo package")
    version(value)
    locked = [p for p in lock["package"] if p["name"] == name and "source" not in p]
    require(len(locked) == 1 and locked[0]["version"] == value,
            "Cargo.toml and Cargo.lock versions differ")
    return value


class NoRedirect(urllib.request.HTTPRedirectHandler):
    # Never forward a bearer token to a redirected origin.
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class GitHub:
    def __init__(self, repo, token):
        require(re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo), "Invalid repository")
        require(bool(token), "GH_TOKEN is required")
        self.repo = repo
        self.token = token
        self.opener = urllib.request.build_opener(NoRedirect())

    def request(self, method, path, payload=None, *, missing=False, asset=None):
        host = "uploads.github.com" if asset is not None else "api.github.com"
        url = f"https://{host}/repos/{self.repo}/{path}"
        headers = {"Accept": "application/vnd.github+json",
                   "Authorization": "Bearer " + self.token,
                   "X-GitHub-Api-Version": "2022-11-28",
                   "User-Agent": "process-monitor-release"}
        data = None
        if asset is not None:
            data = asset.read_bytes()
            headers["Content-Type"] = "application/octet-stream"
        elif payload is not None:
            data = json.dumps(payload).encode("utf-8")
            headers["Content-Type"] = "application/json"
        request = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with self.opener.open(request, timeout=60) as response:
                raw = response.read()
                return json.loads(raw) if raw else None
        except urllib.error.HTTPError as error:
            if missing and method == "GET" and error.code == 404:
                return None
            # Do not log request headers, payloads, or remote error bodies.
            raise ReleaseError(f"GitHub {method} {path}: HTTP {error.code}") from None
        except (urllib.error.URLError, TimeoutError) as error:
            raise ReleaseError(f"GitHub {method} {path}: {type(error).__name__}; retry failed job") from None

    def get(self, path, *, missing=False):
        return self.request("GET", path, missing=missing)

    def pages(self, path):
        page = 1
        while True:
            sep = "&" if "?" in path else "?"
            values = self.get(f"{path}{sep}per_page=100&page={page}")
            require(isinstance(values, list), f"Unexpected response for {path}")
            yield from values
            if len(values) < 100:
                return
            page += 1


def identity(value, sha, run_id, preview):
    version(value)
    require(re.fullmatch(r"[a-f0-9]{40}", sha), "Invalid source commit")
    require(re.fullmatch(r"[0-9]+", run_id), "Invalid workflow run ID")
    require(value not in ("0.1.0", "0.2.0") or preview, "v0.1.0 and v0.2.0 are previews until target-PC acceptance")
    return {"version": value, "sha": sha, "run": run_id, "prerelease": preview}


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"))


TAG_MARKER = "\n\nprocess-monitor-release: "


def tag_commit(api, tag):
    ref = api.get(f"git/ref/tags/{tag}")["object"]
    # Resolve the tag itself, not an ambiguous branch/tag name in compare().
    if ref["type"] == "tag":
        ref = api.get("git/tags/" + ref["sha"])["object"]
    require(ref["type"] == "commit" and re.fullmatch(r"[a-f0-9]{40}", ref["sha"]),
            "Previous release tag does not resolve directly to a commit")
    return ref["sha"]


def tag_manifest(api, tag):
    ref = api.get(f"git/ref/tags/{tag}", missing=True)
    if ref is None:
        return None
    require(ref["object"]["type"] == "tag", "Existing release tag is not an owned annotated tag")
    annotated = api.get("git/tags/" + ref["object"]["sha"])
    try:
        manifest = json.loads(annotated["message"].split(TAG_MARKER, 1)[1])
    except (ValueError, IndexError, KeyError) as error:
        raise ReleaseError("Existing tag has no release-run identity; refusing to reuse") from error
    require(isinstance(manifest, dict) and annotated["tag"] == tag
            and annotated["object"]["type"] == "commit"
            and annotated["object"]["sha"] == manifest.get("sha"),
            "Existing tag target does not match release identity")
    return manifest


def same_identity(manifest, expected):
    return all(manifest.get(key) == value for key, value in expected.items())


def release_marker(manifest):
    return "<!-- process-monitor-release: " + canonical(manifest) + " -->"


def check_release(release, tag, manifest, *, draft=None):
    require(release["tag_name"] == tag and release["prerelease"] == manifest["prerelease"]
            and release_marker(manifest) in (release.get("body") or ""),
            "Release is not owned by this exact run and artifact")
    if draft is not None:
        require(release["draft"] == draft, "Unexpected release publication state")


def preflight(api, expected, root):
    require(read_version(root) == expected["version"], "Requested version differs from Cargo version")
    require(api.get("git/ref/heads/main")["object"]["sha"] == expected["sha"],
            "main moved; start a new release from current main (recover an unpublished draft first)")
    tag = "v" + expected["version"]
    wanted = version(expected["version"])
    releases = list(api.pages("releases"))
    tags = list(api.pages("tags"))
    higher = [name for name in [r["tag_name"] for r in releases] + [t["name"] for t in tags]
              if tag_version(name) is not None and tag_version(name) > wanted]
    require(not higher, "Higher version already reserved or released: " + ", ".join(sorted(set(higher))))
    existing = [r for r in releases if r["tag_name"] == tag]
    require(len(existing) <= 1, "Multiple releases for this tag")
    owned = tag_manifest(api, tag)
    if owned is not None:
        require(same_identity(owned, expected), "Tag already belongs to another release run or commit")
    if existing:
        require(owned is not None, "Release exists without an owned tag")
        check_release(existing[0], tag, owned)
    previous = [r for r in releases if not r["draft"] and tag_version(r["tag_name"]) is not None
                and tag_version(r["tag_name"]) < wanted]
    previous_tag = max(previous, key=lambda r: tag_version(r["tag_name"]))["tag_name"] if previous else None
    if previous_tag:
        previous_sha = tag_commit(api, previous_tag)
        comparison = api.get(f"compare/{previous_sha}...{expected['sha']}")
        require(comparison["status"] == "ahead", "Previous published version is not an ancestor with new commits")
    print(f"Preflight passed: {tag}; previous={previous_tag or '(first release)'}; "
          f"resume={owned is not None}")
    return owned, existing[0] if existing else None, previous_tag


def assets_for(dist, expected):
    name = "process-monitor-" + expected["version"] + "-windows-x64.exe"
    paths = {name: dist / name, "SHA256SUMS.txt": dist / "SHA256SUMS.txt"}
    records = {}
    for filename, path in paths.items():
        data = path.read_bytes()
        require(bool(data), f"Empty asset: {filename}")
        records[filename] = {"size": len(data), "digest": "sha256:" + hashlib.sha256(data).hexdigest()}
    require(paths["SHA256SUMS.txt"].read_bytes() ==
            (records[name]["digest"][7:] + "  " + name + "\n").encode("ascii"),
            "Checksum file does not describe exactly the versioned EXE")
    build_info = json.loads((dist / "build-info.json").read_text(encoding="utf-8-sig"))
    require(build_info["sha"] == expected["sha"] and build_info["arch"] == "X64"
            and build_info["os"] == "Windows" and isinstance(build_info["rustc"], str)
            and re.fullmatch(r"rustc [^\r\n]+", build_info["rustc"]),
            "Build metadata does not match the release commit/platform")
    return paths, {**expected, "assets": records, "build": build_info}


def create_tag(api, tag, manifest):
    annotated = api.request("POST", "git/tags", {
        "tag": tag, "message": "Process Monitor " + tag + TAG_MARKER + canonical(manifest),
        "object": manifest["sha"], "type": "commit",
        "tagger": {"name": "github-actions[bot]",
                   "email": "41898282+github-actions[bot]@users.noreply.github.com",
                   "date": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")},
    })
    api.request("POST", "git/refs", {"ref": "refs/tags/" + tag, "sha": annotated["sha"]})
    require(tag_manifest(api, tag) == manifest, "Created tag failed verification")


def create_draft(api, tag, manifest, previous, root):
    params = {"tag_name": tag, "target_commitish": manifest["sha"]}
    if previous:
        params["previous_tag_name"] = previous
    generated = api.request("POST", "releases/generate-notes", params)
    path = root / "docs" / "releases" / (tag + ".md")
    curated = path.read_text(encoding="utf-8").strip() if path.is_file() else ""
    body = "\n\n".join(filter(None, [curated, generated["body"],
        f"Build: {manifest['sha']} · {manifest['build']['rustc']} · Windows x64 · "
        f"[Workflow run](https://github.com/{api.repo}/actions/runs/{manifest['run']})",
        release_marker(manifest)]))
    release = api.request("POST", "releases", {
        "tag_name": tag, "target_commitish": manifest["sha"], "name": "Process Monitor " + tag,
        "body": body, "draft": True, "prerelease": manifest["prerelease"], "make_latest": "false"})
    check_release(release, tag, manifest, draft=True)
    return release


def check_asset(asset, record):
    require(asset["state"] == "uploaded" and asset["size"] == record["size"]
            and asset.get("digest") == record["digest"],
            "Remote asset state, size or digest mismatch: " + asset["name"])


def remote_assets(api, release_id, manifest):
    result = {}
    for asset in api.pages(f"releases/{release_id}/assets"):
        name = asset["name"]
        require(name in manifest["assets"] and name not in result,
                "Unexpected or duplicate remote asset: " + name)
        result[name] = asset
    return result


def verify_assets(api, release_id, manifest):
    # Allow a short read-only delay for GitHub to calculate an uploaded digest.
    for attempt in range(5):
        assets = remote_assets(api, release_id, manifest)
        require(assets.keys() == manifest["assets"].keys(), "Release is missing expected assets")
        pending = False
        for name, asset in assets.items():
            record = manifest["assets"][name]
            if asset["state"] == "uploaded" and asset["size"] == record["size"] and not asset.get("digest"):
                pending = True
            else:
                check_asset(asset, record)
        if not pending:
            return
        if attempt < 4:
            time.sleep(2)
    raise ReleaseError("Remote asset digest unavailable; retry failed job")


def verify_published(api, rid, tag, manifest):
    confirmed = api.get(f"releases/{rid}")
    check_release(confirmed, tag, manifest, draft=False)
    require(tag_manifest(api, tag) == manifest, "Published tag verification failed")
    verify_assets(api, rid, manifest)
    if not manifest["prerelease"]:
        require(api.get("releases/latest")["id"] == rid, "Latest release verification failed")
    if not confirmed.get("immutable"):
        print("::warning::GitHub did not report this release as immutable; enable repository protection before future releases.")
    print("Published and verified:", confirmed["html_url"])


def publish(api, expected, root, dist, *, dry_run=False):
    paths, manifest = assets_for(dist, expected)
    tag = "v" + expected["version"]
    owned, release, previous = preflight(api, expected, root)
    if owned is not None:
        require(owned == manifest, "Existing tag belongs to different artifact bytes; use original run artifact")
    if release is not None:
        check_release(release, tag, manifest)
        if not release["draft"]:
            # Lost response after publication: verify only; never edit a public release.
            verify_published(api, release["id"], tag, manifest)
            return
    if dry_run:
        if release is not None:
            for name, asset in remote_assets(api, release["id"], manifest).items():
                if not (asset["state"] == "starter" and asset["size"] == 0):
                    check_asset(asset, manifest["assets"][name])
        print("Dry run: version, main, previous tag and local artifact hashes verified; no writes.")
        return

    if owned is None:
        create_tag(api, tag, manifest)
    if release is None:
        release = create_draft(api, tag, manifest, previous, root)
    rid = release["id"]
    existing = remote_assets(api, rid, manifest)
    for name, record in manifest["assets"].items():
        # Check the draft immediately before a mutation, not just at initial lookup.
        check_release(api.get(f"releases/{rid}"), tag, manifest, draft=True)
        if name in existing:
            asset = existing[name]
            if asset["state"] == "starter" and asset["size"] == 0:
                # GitHub can leave this empty placeholder after an upstream 502.
                api.request("DELETE", f"releases/assets/{asset['id']}")
            else:
                if not (asset["state"] == "uploaded" and asset["size"] == record["size"] and not asset.get("digest")):
                    check_asset(asset, record)
                continue
        uploaded = api.request("POST", f"releases/{rid}/assets?name=" + urllib.parse.quote(name, safe=""),
                               asset=paths[name])
        require(uploaded["name"] == name, "Unexpected uploaded asset name")
        require(uploaded["state"] == "uploaded" and uploaded["size"] == record["size"]
                and (not uploaded.get("digest") or uploaded["digest"] == record["digest"]),
                "Upload response does not match expected asset")

    # Wait for asset digests first, then re-check main and ownership as close
    # to publication as practical. GitHub does not offer a multi-resource CAS.
    verify_assets(api, rid, manifest)
    latest_tag, latest_release, _ = preflight(api, expected, root)
    require(latest_tag == manifest and latest_release is not None
            and latest_release["id"] == rid, "Release changed during upload")
    check_release(latest_release, tag, manifest, draft=True)
    result = api.request("PATCH", f"releases/{rid}", {
        "draft": False, "prerelease": manifest["prerelease"],
        "make_latest": "false" if manifest["prerelease"] else "true"})
    check_release(result, tag, manifest, draft=False)
    verify_published(api, rid, tag, manifest)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["preflight", "dry-run", "publish"])
    parser.add_argument("--dist", type=Path, default=Path("dist"))
    args = parser.parse_args()
    require(os.environ.get("GITHUB_REF") == "refs/heads/main", "Release must run from main")
    preview = os.environ.get("PRERELEASE")
    require(preview in ("true", "false"), "Invalid preview flag")
    expected = identity(os.environ["RELEASE_VERSION"], os.environ["GITHUB_SHA"],
                        os.environ["GITHUB_RUN_ID"], preview == "true")
    api = GitHub(os.environ["GITHUB_REPOSITORY"], os.environ["GH_TOKEN"])
    root = Path(__file__).resolve().parent.parent
    if args.mode == "preflight":
        preflight(api, expected, root)
    else:
        publish(api, expected, root, args.dist, dry_run=args.mode == "dry-run")


if __name__ == "__main__":
    try:
        main()
    except (ReleaseError, OSError, KeyError, ValueError) as error:
        print(f"Release stopped: {error}", file=sys.stderr)
        sys.exit(1)
