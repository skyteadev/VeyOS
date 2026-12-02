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

VeyOS is distributed under GNU AGPL v3.0 only (`AGPL-3.0-only`); the complete text is in `LICENSE`. Third-party code and assets retain their own licenses and copyright notices.

The existing source snapshot has one repository contributor identity, which is the current repository owner, and its MIT notice names CongMC. This supports changing the project license for the source owned by that contributor; it does not transfer rights in third-party components. Earlier copies distributed under MIT keep the permissions granted with those copies. See [LICENSING.md](docs/LICENSING.md).

### Contributor licensing grant

To preserve the option of future dual licensing, a contribution is accepted only when its author owns the submitted work or has permission to submit it and grants the VeyOS copyright holders a perpetual, worldwide, non-exclusive, irrevocable, royalty-free license to use, reproduce, modify, prepare derivative works, distribute, publicly perform and display the contribution, and to sublicense those rights under AGPL-3.0-only and other licenses chosen by the project. Contributors keep their copyright. This grant does not change third-party licenses or grant rights in code the contributor does not own.

Until a pull request contains the explicit attestation below, maintainers must not merge it. The attestation and PR record are the project's lightweight contributor agreement; do not accept external contributions on the assumption that an AGPL header alone grants proprietary relicensing rights.

> I certify that I have the right to submit this contribution and agree to the VeyOS contributor licensing grant in CONTRIBUTING.md, including the project's right to sublicense my contribution under AGPL-3.0-only and other licenses. I retain my copyright and have identified any third-party material and its license.

Future proprietary distribution is permitted only for code where VeyOS holds the required copyright or explicit sublicensing rights. No such rights are implied for third-party components or contributions lacking this grant.
