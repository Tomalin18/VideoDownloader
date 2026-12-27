"""Offline management checks for CI and tag builds. Requires Python 3.11+."""
import argparse
import re
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def check_docs():
    for name in (
        "AGENTS.md", "README.md", "HANDOFF.md", "STATUS.md", "ROADMAP.md",
        "CHANGELOG.md", "docs/PRD.md", "docs/DESIGN.md", "docs/GIT.md", "docs/RELEASE.md",
    ):
        body = read(name)
        require(body.strip(), f"Empty document: {name}")
        for link in re.findall(r"\]\(([^)\s]+\.md)(?:#[^)]*)?\)", body):
            if "://" not in link:
                require((ROOT / name).parent.joinpath(link).is_file(), f"{name}: broken link {link}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--tag")
    tag = parser.parse_args().tag
    check_docs()
    workspace = tomllib.loads(read("Cargo.toml"))["workspace"]
    version = workspace["package"]["version"]
    locked = {(p["name"], p["version"]) for p in tomllib.loads(read("Cargo.lock"))["package"]
              if "source" not in p}
    for member in workspace["members"]:
        package = tomllib.loads(read(f"{member}/Cargo.toml"))["package"]
        require(package["version"] == {"workspace": True}, f"{member}: inherit workspace version")
        require((package["name"], version) in locked, f"{member}: stale Cargo.lock")
    require(re.findall(r"^\s*MARKETING_VERSION:\s*(.+)$", read("apps/ios/project.yml"), re.M)
            == ["${REELDEN_VERSION}"],
            "iOS must inherit REELDEN_VERSION")
    sections = re.findall(r"^## (.+)$", read("CHANGELOG.md"), re.M)
    require(sections[:1] == ["Unreleased"] and sections.count("Unreleased") == 1,
            "CHANGELOG must start with a single Unreleased section")
    if tag is not None:
        require(tag == f"v{version}", f"Expected tag v{version}")
        require(len(sections) > 1 and sections[1].split(" - ")[0] == version,
                f"First version after Unreleased must be {version}")
    print(f"Project checks passed ({version})")


if __name__ == "__main__":
    main()
