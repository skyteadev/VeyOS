# Changelog

This file records project-level development changes. The workspace snapshot has only one committed historical source snapshot, so earlier milestone reports are retained as engineering evidence rather than rewritten as a fabricated commit-by-commit changelog.

## Unreleased

### Added

- GitHub Actions fast checks, the full TCG-first regression matrix, security scanning, and gated development pre-releases.
- Repository build, testing, architecture, release, roadmap, and hardware compatibility guidance.

### Changed

- Repository overview now distinguishes implemented experiments from incomplete VCL, USB, SMP, VDFS durability, GPU, and VDG capabilities.

### Known Issues

- Bare-metal USB HID keyboard reliability (including HP 240 G8) and VMware Workstation validation remain unverified.
- Userspace SMP and cross-CPU TLB shootdown are not implemented/verified; VDG desktop is planned.
- Hardware power-loss durability and broad physical-device compatibility are not established.
