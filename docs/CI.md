# Continuous integration

All CI uses standard `ubuntu-24.04` GitHub-hosted runners. No paid larger runner or external CI service is required.

## Branch and artifact policy

`main` is the official Dev channel/default branch. `feat/*`, `fix/*`, and `milestone/*` are development branches; future `release/alpha`, `release/beta`, `release/rc`, and `stable` branches are not created until needed. Main remains source-focused: generated ISO/disk images, binaries, raw benchmarks, serial logs, QEMU screenshots, and generated milestone report files are ignored and are not committed. Test/build scripts and necessary source fixtures remain committed even when stored beside artifact scripts. Historical workspace evidence is not deleted; fresh CI evidence is uploaded as workflow artifacts.

Every eligible successful main run can publish an immutable Dev prerelease named `VeyOS-<version>-Dev-<build>`. The image, SHA-256 sums, metadata, acceptance JSON, and reports are attached to the GitHub Release, not the source tree. The build number is per workflow and is documented in [RELEASING.md](RELEASING.md). Do not bump the kernel's internal version to allocate development releases.

## Workflows

- **Fast CI** (`fast-ci.yml`): every branch push, pull request targeting `main`, and manual run. It performs whitespace/source checks, Rust formatting/Clippy where supported, host tests, BIOS/UEFI builds, JSON validation and bounded BIOS/UEFI TCG smoke. `actions:read` is not needed and all jobs have read-only repository permissions.
- **Full Regression** (`full-regression.yml`): `main` pushes, manual dispatch, and weekly schedule. A non-fail-fast suite matrix executes existing M12–M19, G0.2, graphics, VDFS and SMP entry points. TCG is mandatory. KVM is a separate optional job and runs only if `/dev/kvm` is a readable/writable character device. Original failures remain in their run/artifacts; reruns do not overwrite their evidence.
- **Security** (`security.yml`): PRs, `main` pushes and weekly schedule. It runs dependency advisories, Gitleaks history scanning, an `unsafe` Rust inventory, and static checks. `unsafe` inventory is informational because the kernel necessarily contains reviewed unsafe code.
- **Dev pre-release** (`dev-release.yml`): starts after successful Full Regression for a push to `main`. It verifies the source run/repository/branch/conclusion and exact SHA, builds from that SHA, then creates an immutable prerelease. Only the publish job receives `contents:write`.

Each workflow uses bounded job timeouts, dependency caching, concurrency groups, and artifact upload in `always()` steps. Full regression uses a dedupe guard for manual/scheduled runs if the same SHA already has a successful run. New pushes cancel superseded branch runs; cancellation remains visible in the Actions run list.

## Current coverage boundaries

CI can only execute existing repository scripts. No distinct G0.2.1 USB-only HID test harness exists in this snapshot. The G0.2 QEMU test enumerates a virtual USB keyboard and performs shell smoke using QMP `sendkey`, which may travel through the emulated PS/2 path. That is not a USB-only input assertion. HP 240 G8 and VMware are never marked verified by hosted QEMU jobs. M19.2 userspace SMP/TLB shootdown is not silently treated as implemented.

Suite job artifacts include command/status summaries, existing structured reports, serial logs, and QEMU diagnostics. Generated disk images and binaries are not uploaded as test logs. If a suite fails or times out, its job fails and the evidence upload still runs.
