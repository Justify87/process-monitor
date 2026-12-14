# Releasing Process Monitor

## One-click release

Open [Actions → Release](https://github.com/Justify87/process-monitor/actions/workflows/release.yml), select main and click Run workflow. Leave both optional checkboxes off for a normal preview release. This is the explicit authorization to publish; merges alone do not publish anything. No version entry, manual tag, version PR, personal access token or manual changelog is required.

The workflow automatically uses the current Cargo baseline (initially 0.2.0) for the first release. For subsequent releases it uses the next numeric PATCH version after the highest published vX.Y.Z tag, or the Cargo baseline if intentionally raised above that version. It does not guess whether arbitrary changes are breaking. An unchanged source commit is a successful no-op. An unpublished version is recovered through the original run, never silently skipped or overwritten. Only increasing numeric versions on main are supported.

The chosen version is assigned to the root package in Cargo.toml and Cargo.lock in the Windows build workspace before locked dependency validation and all tests; no dependency versions change. Main is not rewritten or bumped by the release bot. The annotated tag identifies the original source commit; the build metadata records the actual version and normalized SHA-256 hashes of the two versioned Cargo inputs. To reproduce the version from a checked-out release tag, run `python scripts/release.py apply-version` with RELEASE_VERSION set to the tag's numeric version, then `cargo build --release --locked` on Windows. The ordinary development build uses the Cargo baseline. The released EXE, filename, checksum and tag all use the selected release version.

GitHub generates release notes from merged pull requests since the previous published version, categorized by optional labels in .github/release.yml. Unlabeled changes remain visible. The first release also explains the actual application features; every release contains download instructions and applicable limitations. No manual notes file is required for future versions.

The workflow runs the shared full Windows validation and packages the exact tested standalone EXE plus optional SHA256SUMS.txt. Publication uses a separate job with contents:write; it creates an annotated tag and draft, verifies remote assets by size and SHA-256, then publishes. The same run can safely resume matching uploads; no published version is edited. Dry run is optional and verifies the build without publishing or creating tags.

## Recovery

- **Build/test failure before tag creation:** fix the underlying error and run again from current main.
- **Tag or draft already created:** use Re-run failed jobs on the original release run. The same run ID, source SHA, preview flag and original artifact hashes are required. No rebuild or takeover of another run's tag. If the publication response was lost, verify the existing public release without changing it.
- **Artifact expired, main advanced, or identity mismatch:** inspect the original run and tag/draft. An authorized maintainer may abandon only a verified unpublished draft/tag; never delete or move a published tag or assets. Start a new run from current main.
- **Missing remote digest or transient upload error:** retry failed jobs using the original artifact. The workflow never publishes unverified assets.
- **Repository permissions or rules deny publication:** resolve the administrative restriction, not by weakening workflow safeguards.

## External product acceptance

The default is a public GitHub preview, not a production-ready release. The optional stable checkbox is an explicit declaration that real target-PC product acceptance has already been completed; v0.1.0 and v0.2.0 remain previews. Before a stable release, validate the actual ComfyUI, SmartGallery and FileBrowser Quantum workloads in desktop and service modes on the intended PC, including GPU access, account permissions, process cleanup/recovery, actual user login/logoff, native dialogs, UAC and data integrity. Hosted Windows CI does not establish those target-machine claims. Validate read-only ConPTY capture, stop/restart, retained session replay, original legacy log preservation and history retention on the target machine; applications requiring interactive console input are outside the contract. Hosted execution on windows-2025 is not direct native execution evidence for pre-build-26100 Windows. Record actual results or unverified limits; do not disclose real user paths or secrets.

## Integrity and repository protection

Before initial publication, an authorized maintainer must verify the repository's immutable-release setting (Settings → General → Releases). The workflow cannot change administrative settings and warns if GitHub does not report the resulting release as immutable. Protect main and version tags appropriately; do not block authorized version tag creation. The workflow serializes its own publishes, checks current main and ownership before publication, and does not provide an atomic transaction against concurrent external repository edits.

Official actions are pinned to full commit SHAs; Cargo uses --locked. The compiler tracks stable Rust and its actual version is recorded in release notes. The EXE is unsigned; SHA-256 verifies integrity, not Authenticode identity. No external runtime tools are shipped.
