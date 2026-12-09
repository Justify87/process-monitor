# Releasing Process Monitor

## Version policy

Cargo.toml is the source of truth; Cargo.lock must match. Use numeric X.Y.Z (SemVer) and annotated tags vX.Y.Z. In initial development, increment PATCH for compatible fixes, MINOR for features or breaking changes, and use 1.0.0 only after the public configuration/CLI/API contract is stable. GitHub's preview flag is separate from the numeric version. v0.1.0 must be a preview pending target-PC acceptance. v0.2.0 is also required to be a preview until the redesigned application is tested on the target PC. Only increasing numeric versions on current main are supported; maintenance branches, out-of-order releases and arbitrary prerelease suffixes are deliberately not supported. Never reuse a published version.

## Release procedure

1. Open a PR changing Cargo.toml and Cargo.lock together (cargo update --workspace, inspect the lockfile diff). Add optional curated notes at docs/releases/vX.Y.Z.md; label PRs using .github/release.yml categories. Merge only after green CI and review.
2. Open Actions → Release → Run workflow, choose main, enter the exact version without v. Leave prerelease checked for 0.1.0. Leave dry_run checked for the first run. This exercises the real GitHub read-only preflight, all release logic unit tests, Windows tests, standalone EXE creation, actual Chromium UI smoke test, artifact transfer and hashes without creating a tag or draft. The dry-run job has read-only contents permission.
3. Review the dry-run outcome. Run again from main with dry_run unchecked to publish. The workflow revalidates the current main SHA, Cargo versions and all numeric tags/releases; it refuses lower versions and stale main snapshots. It builds once, verifies the standalone executable, uploads the exact tested EXE and checksum, creates an annotated tag with run/commit/asset identity and creates a draft. GitHub generates notes against the highest preceding published numeric tag (including previews); its exact commit SHA must be an ancestor with new commits, even if a branch has the same name. The draft combines curated notes, generated notes and compiler/build/run metadata.
4. Only after all expected uploaded assets match in name, state, size and GitHub-reported SHA256 digest, the draft is published. A second check verifies final state, tag, assets and Latest for regular releases. No force-push, clobber or edit of published releases. The workflow serializes its own publishes; GitHub does not offer a transaction spanning main, tags and assets. Avoid parallel manual repository/release changes during publication. No external PAT.
5. Check the release page, tag, preview flag, versioned EXE and SHA256SUMS.txt. Verify the target-PC smoke tests before subsequent non-preview releases.

The only application asset is the standalone Windows EXE; SHA256SUMS.txt is separate optional verification metadata. Config and logs are created on first launch. No PowerShell or Python is required by end users. Use process-monitor.exe --version. The ordinary CI exercises the same package and runs local fake-API release regression tests.

## Recovery

- **Build/test failure before tag creation:** fix the PR/code and rerun from current main. No tag or draft is created.
- **Tag or draft already created; upload/publish fails:** use GitHub Actions → failed release run → Re-run failed jobs, not Run workflow. The same run ID, source SHA, preview flag and exact original artifact hashes are required. The publisher validates ownership in the annotated tag and draft body, reuses only matching verified assets, removes only an owned empty starter upload, uploads missing assets and finishes publication. If the publication response was lost, it verifies the already-published release without changes. A different run or different artifact bytes cannot silently take ownership. Do not rerun successful build jobs during recovery.
- **Existing artifact expired, main advanced, or identity mismatch:** stop. Inspect the failed run, the annotated tag message (git fetch --tags; git show vX.Y.Z), draft body, and original artifact/hash. If a public release exists, never delete/move its tag or assets; use a higher version. If there is only an unpublished draft/tag and you intentionally abandon the run, an authorized maintainer may delete that specific unpublished draft and then its tag after verifying no publication exists. Start a new dry-run from current main. Do not automatically delete releases or tags, or bypass immutability rules.
- **Missing remote digest:** bounded read-only verification waits for GitHub digest generation; if still absent it fails safely, without publishing. Retry failed jobs with original artifact.
- **Repository rules/permissions deny mutation:** resolve repository settings, then retry failed jobs. No admin token is injected into Actions. Do not weaken rules merely to force a release.

## Repository protection

Before publishing v0.1.0, an authorized maintainer should enable immutable releases in Settings → General → Releases (Enable release immutability); verify it is enabled. The installed connector cannot inspect or alter the administration endpoint. The workflow uses contents:write only for publication, not administration permission; it warns if the resulting release is not immutable. This is an explicit outstanding external gate, not evidence that the setting is disabled. See https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/establish-provenance-and-integrity/prevent-release-changes.

Protect main with required checks and appropriate PR review; restrict tag updates/deletions where available. Do not block authorized creation of v* tags without arranging appropriate bypass. These settings are administrative choices, not modified by the workflow.

Official actions are pinned to full commit SHAs; Dependabot proposes monthly updates, never auto-merges. Cargo uses --locked. The compiler tracks stable Rust; its exact version is recorded in release notes, not a bit-for-bit reproducible compiler environment. SHA-256 checks download integrity, not an Authenticode signature. No certificate signing is configured.
