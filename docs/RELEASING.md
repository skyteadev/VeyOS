# Development releases

Development releases are created only from a successful Full Regression push to `main`. Pull request, fork, failed, scheduled, cancelled, or untrusted workflow artifacts cannot publish. Manual full-matrix runs do not automatically release.

## Identifier and version

Format: `VeyOS-<MAJOR.MINOR.PATCH>-<Release>-<Build>`; channels are `Dev`, `Nightly`, `Alpha`, `Beta`, `RC`, or `Stable`. Build numbers are at least four digits. Example: `VeyOS-0.1.0-Dev-0001`, tag `v0.1.0-dev.0001`.

The development pipeline currently publishes only `Dev`. `Stable` is not available in the automatic development workflow. Version is read from `kernel/Cargo.toml`; release naming does not change the kernel's internal version. A release workflow's GitHub `run_number` is the monotonically allocated build number across workflow runs, including failed/cancelled runs (those consume a number). The counter is workflow-specific and can reset if that workflow is deleted/recreated; preserve the workflow identity, and if it must be recreated, start from a higher version/build namespace after checking existing tags. Reruns retain the original run number and cannot overwrite an existing tag.

VeyOS source release assets are licensed `AGPL-3.0-only` unless the asset carries a separate third-party license notice. Previously distributed MIT snapshots retain the MIT permissions granted for those copies. See [LICENSING.md](LICENSING.md); releases must not imply that third-party components are relicensed.

## Gate, provenance and artifacts

Release source SHA is the exact `head_sha` of the successful Full Regression run on this repository's `main`. Assets are built from that commit in the release workflow. Before publication the workflow verifies the tag is absent, validates file existence, computes SHA-256, and creates a prerelease; it never force-pushes or overwrites an existing tag/release.

Names share the release ID:

- `VeyOS-<id>-x86_64-UEFI.iso`
- `VeyOS-<id>-x86_64-BIOS.img`
- `SHA256SUMS.txt`
- `VeyOS-<id>-metadata.json`
- `VeyOS-<id>-ci-results.json`
- `VeyOS-<id>-test-reports.zip`

The BIOS `.img` is the repository's custom BIOS boot image and is not a physical-disk installer. Releases are prereleases and do not become the latest stable release. Notes include commit, branch, workflow run, PASS/FAIL/SKIP/NOT VERIFIED counts, hardware limitations, and changes derived from actual commits since the previous Dev tag. A partially published release is not overwritten automatically; investigate and use a new run/build number.
