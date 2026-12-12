#!/usr/bin/env python3
"""Copy selected remote or local paths through GIO/GVfs."""

import os
import subprocess
import sys
from pathlib import Path
from urllib.parse import quote, unquote, urlsplit, urlunsplit


def run(*args: str, check: bool = True) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(args, text=True, capture_output=True, check=False)
    if check and result.returncode:
        detail = result.stderr.strip() or result.stdout.strip() or f"exit code {result.returncode}"
        raise RuntimeError(detail)
    return result


def info(uri: str) -> str:
    result = run("gio", "info", "--attributes=standard::type", uri)
    for line in result.stdout.splitlines():
        if line.startswith("type: "):
            return line.removeprefix("type: ").strip()
    raise RuntimeError(f"Could not determine the type of {uri}")


def child_name(uri: str) -> str:
    parsed = urlsplit(uri)
    name = unquote(parsed.path.rstrip("/").rsplit("/", 1)[-1])
    if name in ("", ".", ".."):
        name = parsed.hostname or "download"
    return name


def child_uri(parent: str, name: str) -> str:
    parsed = urlsplit(parent)
    path = parsed.path.rstrip("/") + "/" + quote(name, safe="")
    return urlunsplit((parsed.scheme, parsed.netloc, path, parsed.query, parsed.fragment))


def unique_local(path: Path) -> Path:
    if not path.exists() and not path.is_symlink():
        return path
    for index in range(1, 10_000):
        candidate = path.with_name(f"{path.name} ({index})")
        if not candidate.exists() and not candidate.is_symlink():
            return candidate
    raise RuntimeError(f"Too many files named {path.name}")


def unique_remote(uri: str) -> str:
    if run("gio", "info", uri, check=False).returncode:
        return uri
    parsed = urlsplit(uri)
    leaf = unquote(parsed.path.rsplit("/", 1)[-1])
    parent = parsed.path.rsplit("/", 1)[0]
    for index in range(1, 10_000):
        name = f"{leaf} ({index})"
        candidate = urlunsplit((parsed.scheme, parsed.netloc, parent + "/" + quote(name, safe=""), "", ""))
        if run("gio", "info", candidate, check=False).returncode:
            return candidate
    raise RuntimeError(f"Too many remote items named {leaf}")


def download_one(uri: str, target: Path) -> None:
    print(f"Downloading {target.name}", flush=True)
    if info(uri) == "directory":
        target.mkdir()
        for child in run("gio", "list", "--print-uris", uri).stdout.splitlines():
            if child:
                download_one(child, target / child_name(child))
    else:
        run("gio", "copy", "--", uri, str(target))


def download(sources: list[str]) -> None:
    if not sources:
        raise RuntimeError("Select one or more remote files or folders first.")
    current = os.environ.get("TF_CURRENT_LOCATION", "").rstrip("/")
    if len(sources) == 1 and sources[0].rstrip("/") == current:
        raise RuntimeError("Select remote files or folders first.")
    for source in sources:
        if urlsplit(source).scheme not in {"smb", "sftp", "ssh", "dav", "davs", "http", "https", "ftp", "ftps", "nfs"}:
            raise RuntimeError("Select remote files or folders to download.")
        if urlsplit(source).password:
            raise RuntimeError("Remove the password from the remote address; GVfs will request credentials securely.")
    downloads = Path.home() / "Downloads"
    downloads.mkdir(parents=True, exist_ok=True)
    for source in sources:
        target = unique_local(downloads / child_name(source))
        download_one(source, target)
    print(f"Downloaded {len(sources)} item(s) to {downloads}")


def upload_one(source: Path, destination: str) -> None:
    print(f"Uploading {source.name}", flush=True)
    if source.is_dir() and not source.is_symlink():
        run("gio", "mkdir", "--", destination)
        for child in sorted(source.iterdir(), key=lambda item: item.name.casefold()):
            upload_one(child, child_uri(destination, child.name))
    else:
        run("gio", "copy", "--", str(source), destination)


def upload(destination: str, sources: list[str]) -> None:
    if not sources:
        raise RuntimeError("Select one or more local files or folders to upload.")
    current = os.environ.get("TF_CURRENT_DIR", "")
    if len(sources) == 1 and current and Path(sources[0]).absolute() == Path(current).absolute():
        raise RuntimeError("Select local files or folders first.")
    parsed = urlsplit(destination)
    supported = {"smb", "sftp", "ssh", "dav", "davs", "http", "https", "ftp", "ftps", "nfs"}
    if parsed.scheme not in supported or not parsed.netloc or parsed.query or parsed.fragment:
        raise RuntimeError("Enter a supported remote folder URI, such as smb://server/share/Files.")
    if parsed.password:
        raise RuntimeError("Remove the password from the URI; GVfs will request credentials securely.")
    destination = urlunsplit((parsed.scheme, parsed.netloc, parsed.path.rstrip("/"), "", ""))
    base_info = run("gio", "info", destination, check=False)
    if base_info.returncode:
        run("gio", "mkdir", "--parent", destination)
    elif info(destination) != "directory":
        raise RuntimeError("The upload destination must be a remote folder.")
    for raw_source in sources:
        source = Path(raw_source)
        if not source.exists() and not source.is_symlink():
            raise RuntimeError(f"Source no longer exists: {source}")
        target = unique_remote(child_uri(destination, source.name))
        upload_one(source, target)
    print(f"Uploaded {len(sources)} item(s) to {destination}")


def main() -> int:
    try:
        if len(sys.argv) < 2:
            raise RuntimeError("Missing transfer direction")
        if sys.argv[1] == "download":
            download(sys.argv[2:])
        elif sys.argv[1] == "upload":
            try:
                separator = sys.argv.index("--", 2)
            except ValueError:
                raise RuntimeError("Missing source path separator")
            upload(sys.argv[2], sys.argv[separator + 1 :])
        else:
            raise RuntimeError("Unknown transfer direction")
    except (RuntimeError, OSError, ValueError) as error:
        print(str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
