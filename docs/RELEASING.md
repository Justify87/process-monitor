# Releasing Process Monitor

## Version policy

Cargo.toml is the source of truth. Use X.Y.Z (SemVer) and annotated release tags vX.Y.Z, treated as immutable.
During initial development, increment PATCH for compatible fixes (0.1.1), MINOR for features or breaking changes (0.2.0), and consider 1.0.0 only after the public configuration/CLI/API contract is stable. A GitHub preview flag is separate from the numeric version. Never reuse a published version.

## Release procedure

1. Open a PR changing Cargo.toml version and Cargo.lock together (run cargo update --workspace, inspect the lockfile diff; no unrelated dependency updates). For 0.1.0 both already agree. Add optional curated notes at docs/releases/vX.Y.Z.md; label PRs using .github/release.yml categories. Merge only after green CI and review.
2. Open Actions → Release → Run workflow, choose main, enter the exact version without v. Keep prerelease checked for the initial preview until actual-app and dedicated-account tests are complete.
3. The workflow reuses Windows validation and packages the exact tested commit. On success a separate publish job verifies SHA-256, creates an annotated tag on that commit, creates a draft with all assets and generated PR notes, then publishes. Only the publish job has contents: write. No automatic release on ordinary pushes, no extra PAT.
4. Verify the release page, tag commit, preview flag, versioned ZIP and SHA256SUMS.txt. Download and smoke-test on the target PC. Do not promote an unverified preview.

The artifact contains a portable EXE, sample configuration, install/uninstall/config scripts, README, LICENSE and Cargo.lock. It never includes a real config, logs or credentials. The executable exposes --version. The ordinary CI workflow also exercises exactly the same package and uploads it as an artifact.

## Failed or duplicate release

The workflow never force-pushes a tag or replaces release assets. If build/test fails, there is no tag or release from that run. If publication fails after tag creation, inspect the tag, draft and uploaded assets. Complete the draft only with the matching verified assets from that run, or remove **only** the unpublished draft and its tag after confirming that no public release exists, then rerun. Never delete or move a published tag to repair a release; publish a new patch instead.

## Recommended repository settings

Enable immutable releases and restrict creation/update/deletion of v* tags to authorized maintainers/release automation where available. Protect main with required Windows validation and PR review. Do not enable a rule that blocks the release workflow's authorized tag creation without arranging an appropriate bypass. These settings are administrative choices, not modified by the workflow.

GitHub Actions are pinned to full commit SHAs; update deliberately. Cargo dependencies use --locked. The compiler tracks stable Rust; this is not a bit-for-bit reproducible build. The SHA-256 detects download corruption, not an Authenticode signature. No certificate signing is configured.
