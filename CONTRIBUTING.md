# Contributing to VeyOS

VeyOS is an experimental operating-system project. Contributions should be small, evidence-backed, and explicit about the tested configuration.

## Workflow

1. Open an issue for substantial behavior changes, hardware-specific failures, or new interfaces.
2. Branch from `main`; use a short imperative commit subject such as `vdfs: reject invalid extent bounds`.
3. Keep changes focused. Do not mass-format unrelated Rust files.
4. Run the narrow host tests and builds relevant to the change. For boot or hardware work, include firmware, QEMU version/accelerator, vCPU count, device configuration, exact command, serial evidence, and PASS/FAIL/SKIP/NOT VERIFIED results.
5. Open a pull request with the checklist in `.github/PULL_REQUEST_TEMPLATE.md`.

Build/test setup is in [docs/BUILDING.md](docs/BUILDING.md) and [docs/TESTING.md](docs/TESTING.md). Never use physical disks for tests; use disposable images. Do not run `make flash` in CI or against a machine's internal storage.

## Branches and generated artifacts

`main` is the official Dev channel. Use `feat/*` for feature work, `fix/*` for fixes, and `milestone/*` when a milestone needs a dedicated evidence branch. Do not create the future `release/alpha`, `release/beta`, `release/rc`, or `stable` branches prematurely.

Keep `main` focused on source, concise milestone documents, tests, and necessary fixtures. Do not commit generated images, binaries, raw benchmarks, serial logs, QEMU screenshots, or generated artifact reports. `.gitignore` excludes generated evidence while retaining test/build scripts even if they live under an artifact-named directory. Existing local milestone evidence is preserved; new run evidence should be uploaded as GitHub Actions artifacts. Do not clean or rewrite evidence/history without explicit authorization.

## Code expectations

- Preserve boot paths and existing safety checks unless the change has a documented replacement.
- For `unsafe`, document the hardware/memory/ABI invariant at the boundary.
- Bound QEMU and host tests. Preserve failure logs; a passing rerun does not erase an initial failure.
- Do not claim hardware support from emulation alone.
- Do not add binaries or disk images as test fixtures unless specifically required and reviewed; prefer reproducible generation scripts.

## License and contributions

The repository currently declares MIT in `LICENSE`. Contributions remain under the project's applicable existing license. No contributor agreement grants unrelated proprietary relicensing rights.
