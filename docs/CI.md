# Continuous integration

All CI uses standard ubuntu-24.04 GitHub-hosted runners. No paid larger runner or external CI service is required.

## Branch and artifact policy

main is the official Dev channel/default branch. Use feat/*, fix/*, and milestone/* for development; do not create future release branches before needed. Keep main source-focused: generated ISO/disk images, binaries, raw benchmarks, serial logs, QEMU screenshots, and generated milestone report files stay out of Git. Keep test/build scripts and necessary source fixtures. Preserve historical local milestone evidence; upload new evidence as workflow artifacts.

Every eligible successful main push can publish an immutable Dev prerelease named VeyOS-<version>-Dev-<build>. Manual release dispatch can publish Nightly, Alpha, Beta, or RC from a separately verified successful Full Regression push run; Stable is never published automatically. Attach images, release-ID-prefixed checksums, metadata, acceptance JSON, notes, and reports to GitHub Releases, not the source tree. Do not bump the kernel's internal version to allocate release builds.

## Workflows

- **Fast CI** (fast-ci.yml): every branch push, pull request targeting main, and manual run. It performs whitespace/source checks, Rust formatting and Clippy, host tests, BIOS/UEFI builds, JSON validation and bounded BIOS/UEFI TCG smoke. Permissions are read-only.
- **Full Regression** (full-regression.yml): main pushes, manual dispatch, and weekly schedule. A non-fail-fast suite matrix runs the actual M12–M19, G0.2/G0.2.1-available, graphics, VDFS, xHCI, VirtIO-GPU, BIOS/UEFI, and SMP entry points. Long M19.2-A1 work is split into host/BIOS/UEFI-GPU shards with bounded job timeouts. TCG is mandatory. The separate KVM shard checks /dev/kvm and records SKIP when unavailable. Original failures remain in run artifacts; reruns use unique run IDs and do not overwrite earlier evidence.
- **Security** (security.yml): PRs, main pushes and weekly schedule. It runs dependency advisory checks, Gitleaks history scanning, an informational unsafe Rust inventory, and static checks. Unsafe inventory is not itself a vulnerability verdict.
- **Development Release** (dev-release.yml): starts after successful Full Regression for a main push, then waits for successful Fast CI and Security runs for the same SHA. It verifies repository/branch/event/conclusion and exact SHA, downloads only matching Full Regression evidence, builds from that SHA, and creates a draft before uploading/publishing an immutable prerelease. Only the publish job receives contents:write. Manual publication must identify a successful Full Regression push run on main. Stable is excluded.

Workflows have bounded timeouts, dependency caching, concurrency groups, and artifact uploads even after test failure. Scheduled/manual full runs deduplicate a commit that already has a recent successful full run. Superseded branch/matrix runs are cancelled by concurrency; cancellation remains visible in Actions.

## Coverage boundaries

CI can only run existing repository scripts. No distinct G0.2.1 USB-only HID test harness exists. The G0.2 QEMU test enumerates a virtual USB keyboard and drives shell commands through QMP sendkey, which may use the emulated PS/2 path. This does not prove USB-only input. HP 240 G8 and VMware are never marked verified by hosted QEMU jobs. M19.2 userspace SMP/TLB shootdown is not treated as implemented.

Artifacts include command/status summaries, structured reports, serial/QEMU logs, screenshots, and failure diagnostics. Generated disk images and binaries are not uploaded as test logs or committed to main. A failed or timed-out suite fails the matrix and retains its initial evidence.

## Release identifiers

IDs use VeyOS-MAJOR.MINOR.PATCH-Channel-BUILD; tags use lowercase prerelease identifiers such as v0.1.0-dev.0001. The build number is (run_number - 1) * 10000 + run_attempt, so failed/cancelled attempts and reruns consume values; numbering is monotonic within that workflow, not globally across workflows, and may reset if the workflow is deleted/recreated. Attempts above 9999 fail closed. Check existing tags and choose a non-colliding higher namespace before recreating the workflow. Full details are in RELEASING.md.
