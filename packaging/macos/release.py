"""Check, build, sign and verify a host release. GitHub and a local Mac run the same steps from here."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
import sys
import tempfile
import tomllib

import package

# Public: every released app carries this certificate, and the updater accepts no other one.
CERTIFICATE = "33d3585f1a09cec325c8f38dcbb834121eb9d6dd2941d233a749e92845581598"
CRATES = [part for name in ("io", "display", "graphics") for part in ("-p", f"rubylight-mac-{name}")]
SECRETS = ("MACOS_CERTIFICATE_PASSWORD", "MACOS_CERTIFICATE_P12")


def environment():
    # The console build and the packager both need the target, and the compiler the oldest macOS.
    return dict(os.environ, MACOSX_DEPLOYMENT_TARGET=package.MINIMUM, RUBYLIGHT_TARGET="macos")


def run(*args, cwd=package.ROOT, env=None):
    subprocess.run([str(arg) for arg in args], check=True, cwd=cwd, env=env or environment())


def cargo(target, *args):
    run(sys.executable, "tools/dev.py", "cargo", "--target-dir", target, "--", *args)


def version():
    return tomllib.loads((package.ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]


def public_paths(target):
    """Where the builder keeps its files is nobody's business, so panic messages name public folders."""
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True, cwd=package.ROOT).strip()
    return [(package.ROOT, "/rubylight"), (home, "/cargo"), (sysroot, "/rust"), (target, "/target")]


def console(web, *, checked=False):
    """Reuse only the install from this runner's preceding check with the same lock."""
    stamp = web / "node_modules/.package-lock.sha256"
    digest = hashlib.sha256((web / "package-lock.json").read_bytes()).hexdigest()
    if not checked or not stamp.is_file() or stamp.read_text() != digest:
        run("npm", "ci", cwd=web)
        stamp.write_text(digest)


def validation_flags():
    # As in rust/build.ps1, leave dependencies and the shipping profile alone.
    workspace = tomllib.loads((package.ROOT / "Cargo.toml").read_text())["workspace"]
    for member in workspace["members"]:
        name = tomllib.loads((package.ROOT / member / "Cargo.toml").read_text())["package"]["name"]
        yield "--config"
        yield f'profile.release.package."{name}".codegen-units=16'


def check(target):
    run(sys.executable, "-m", "unittest", "discover", "-s", "packaging/macos")
    cargo(target, "test", "--locked", *CRATES)
    cargo(target, "clippy", "--locked", *CRATES, "--all-targets", "--", "-D", "warnings")
    cargo(target, "test", "--locked", "-p", "butterpollo-stream", "--lib", "updater::platform")
    web = package.ROOT / "rust/web"
    console(web)
    run("node", "--test", "MacHost.test.mjs", cwd=web)


def build(target, prefix, *, checked=False, validation=False):
    web = package.ROOT / "rust/web"
    console(web, checked=checked)
    run("npm", "run", "build", cwd=web)
    if not validation or not all((prefix / file).is_file() and (prefix / file).stat().st_size
                                 for file in ("lib/libopus.0.dylib", "COPYING")):
        run("bash", "packaging/macos/opus.sh", prefix)
    paths = public_paths(target)
    flags = json.dumps([f"--remap-path-prefix={source}={public}" for source, public in paths])
    cargo(target, "--config", f"""target.'cfg(target_os = "macos")'.rustflags = {flags}""",
          *(validation_flags() if validation else ()), "build", "--locked", "--release", "-p", "butterpollo", "--bin", "butterpollo")


def read_secrets(stream):
    """The password and the base64 certificate, one line each. They never appear in a command line or a file of ours."""
    values = [stream.readline().rstrip("\n") for _ in SECRETS]
    if not all(values):
        raise ValueError("Expected the certificate password and the base64 certificate on two lines")
    return dict(zip(SECRETS, values))


def sign(target, prefix, out, secrets):
    run("bash", "packaging/macos/sign.sh", "--binary", target / "release/butterpollo",
        "--version", version(), "--prefix", prefix, "--out", out, env=environment() | secrets)


def problems(*, info, wanted, certificate, team, private):
    """What must not be published. A Developer ID app has a team and passes Apple's own check in package.py."""
    found = []
    for key in ("CFBundleIdentifier", "CFBundleShortVersionString", "LSMinimumSystemVersion"):
        if info.get(key) != wanted[key]:
            found.append(f"{key} is {info.get(key)}, expected {wanted[key]}")
    if not team and certificate != CERTIFICATE:
        found.append(f"Signed with another certificate: {certificate}")
    return found + [f"{name} names the builder's home folder" for name in private]


def verify(out):
    """Check the finished image, the file that players download."""
    name = f"rubylight-{version()}-macos-arm64.dmg"
    image = out / name
    with image.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if (out / f"{name}.sha256").read_text() != f"{digest}  {name}\n":
        raise ValueError("The checksum file does not match the image")
    run("hdiutil", "verify", "-quiet", image)
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp).resolve()
        mount = work / "image"
        mount.mkdir()
        run("hdiutil", "attach", "-quiet", "-nobrowse", "-readonly", "-mountpoint", mount, image)
        try:
            app = mount / "Rubylight.app"
            run("codesign", "--verify", "--deep", "--strict", app)
            run("codesign", "-d", "--extract-certificates", app, cwd=work)
            shown = subprocess.run(["codesign", "-dvv", str(app)], check=True, text=True, capture_output=True).stderr
            team = re.search(r"^TeamIdentifier=(?!not set)(.+)$", shown, re.MULTILINE)
            leaf = work / "codesign0"
            home = os.fsencode(Path.home()) + b"/"
            binaries = [*(app / "Contents/MacOS").iterdir(), *(app / "Contents/Frameworks").iterdir()]
            found = problems(
                info=plistlib.loads((app / "Contents/Info.plist").read_bytes()), wanted=package.info(version()),
                certificate=hashlib.sha256(leaf.read_bytes()).hexdigest() if leaf.exists() else "none",
                team=team and team[1], private=[path.name for path in binaries if home in path.read_bytes()])
        finally:
            run("hdiutil", "detach", "-quiet", mount)
    if found:
        raise ValueError("Do not publish this image:\n" + "\n".join(found))
    print(json.dumps({"file": name, "version": version(), "size": image.stat().st_size, "sha256": digest}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("step", choices=("check", "build", "sign", "verify"))
    parser.add_argument("--checked", action="store_true", help="reuse the npm install from check on this runner")
    parser.add_argument("--validation", action="store_true", help="faster unsigned check build only")
    parser.add_argument("--target", type=Path, default=package.ROOT / "target", help="Cargo target folder")
    parser.add_argument("--prefix", type=Path, help="folder for the Opus library")
    parser.add_argument("--out", type=Path, default=package.ROOT / "dist")
    parser.add_argument("--secrets-stdin", action="store_true",
                        help="read the certificate password and the base64 certificate from two lines of input")
    args = parser.parse_args()
    if (args.checked or args.validation) and args.step != "build":
        parser.error("--validation and --checked are only for build")
    target, out = args.target.resolve(), args.out.resolve()
    if args.step in ("build", "sign") and not args.prefix:
        parser.error(f"{args.step} needs --prefix")
    if args.step == "check":
        check(target)
    elif args.step == "build":
        build(target, args.prefix.resolve(), checked=args.checked, validation=args.validation)
    elif args.step == "sign":
        sign(target, args.prefix.resolve(), out, read_secrets(sys.stdin) if args.secrets_stdin else {})
    else:
        verify(out)


if __name__ == "__main__":
    main()
