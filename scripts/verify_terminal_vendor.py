"""Verify committed offline-build terminal assets against the exact upstream npm release."""
import hashlib
import io
import tarfile
import urllib.request
from pathlib import Path

root = Path(__file__).resolve().parents[1] / "web/vendor"
url = "https://registry.npmjs.org/@xterm/xterm/-/xterm-6.0.0.tgz"
with urllib.request.urlopen(url, timeout=30) as response:
    archive = response.read()
with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as package:
    for source, target in [("lib/xterm.js", "xterm.js"), ("css/xterm.css", "xterm.css"), ("LICENSE", "XTERM-LICENSE")]:
        expected = package.extractfile("package/" + source).read()
        actual = (root / target).read_bytes()
        if actual != expected:
            raise SystemExit(f"Vendored {target} differs from upstream 6.0.0")
        print(target, hashlib.sha256(actual).hexdigest())
