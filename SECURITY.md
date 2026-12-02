# Security policy

VeyOS is experimental and must not be relied on as a secure operating system. Userspace isolation, device coverage, filesystem durability, and hardware validation are incomplete in documented ways.

## Reporting a vulnerability

Do not open a public issue for an exploitable vulnerability. Use GitHub's **Report a vulnerability** feature on the repository's Security tab (private vulnerability reporting), if enabled. If it is unavailable, contact the repository owner privately through the contact listed on [skyteadev's GitHub profile](https://github.com/skyteadev). Include affected commit, configuration, reproduction steps, impact, and any safe diagnostic output. Do not attach secrets or personal data.

Please allow maintainers reasonable time to investigate before public disclosure. There is no guaranteed response SLA or bug-bounty program.

## Scope and safety

Security reports may include memory isolation, unsafe memory access, privilege transitions, bootloader bounds, filesystem corruption, DMA, interrupt handling, and release/CI supply chain. Test only in disposable virtual machines and disk images. Never probe systems or devices you do not own or have permission to test.

CI inventories `unsafe` usage for review; unsafe Rust is expected in low-level code and is not by itself a vulnerability.
