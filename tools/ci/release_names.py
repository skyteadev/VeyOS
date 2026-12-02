"""Release identifier formatting shared by the release gate and host tests."""
import re

CHANNELS = {"Dev", "Nightly", "Alpha", "Beta", "RC", "Stable"}
VERSION_PATTERN = re.compile(r"(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\Z")


def identifiers(version: str, channel: str, build: int) -> tuple[str, str]:
    if not VERSION_PATTERN.fullmatch(version):
        raise ValueError("version must be MAJOR.MINOR.PATCH")
    if channel not in CHANNELS:
        raise ValueError("unknown release channel")
    if isinstance(build, bool) or build < 1:
        raise ValueError("build number must be a positive integer")
    return (f"VeyOS-{version}-{channel}-{build:04d}",
            f"v{version}-{channel.lower()}.{build:04d}")


def build_number(run_number: int, run_attempt: int) -> int:
    """Allocate monotonically across workflow runs and reruns."""
    if run_number < 1 or run_attempt < 1 or run_attempt > 9999:
        raise ValueError("run number must be positive and attempt must be in 1..=9999")
    return (run_number - 1) * 10_000 + run_attempt
