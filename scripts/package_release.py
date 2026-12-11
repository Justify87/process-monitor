"""Package the already tested Windows executable as a single download."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
root=Path(__file__).resolve().parents[1]
metadata=json.loads(subprocess.check_output(["cargo","+stable","metadata","--locked","--no-deps","--format-version","1"],cwd=root))
version=next(p["version"] for p in metadata["packages"] if p["name"]=="process-monitor")
expected=os.environ.get("EXPECTED_VERSION")
if expected and expected!=version: raise SystemExit("Requested version differs from Cargo.toml")
if os.environ.get("RUNNER_ARCH")!="X64" or os.environ.get("RUNNER_OS")!="Windows": raise SystemExit("Expected Windows x64")
out=root/"dist"; out.mkdir()
asset=out/f"process-monitor-{version}-windows-x64.exe"
shutil.copyfile(root/"target/release/process-monitor.exe",asset)
reported=subprocess.check_output([str(asset),"--version"],text=True).strip()
if reported!=f"process-monitor {version}": raise SystemExit("Packaged version mismatch")
data=asset.read_bytes()
if not data.startswith(b"MZ"): raise SystemExit("Not a Windows executable")
(out/"SHA256SUMS.txt").write_bytes(f"{hashlib.sha256(data).hexdigest()}  {asset.name}\n".encode("ascii"))
compiler=subprocess.check_output(["rustc","+stable","--version"],text=True).strip()
(out/"build-info.json").write_text(json.dumps(dict(sha=os.environ["GITHUB_SHA"],arch="X64",os="Windows",rustc=compiler)),encoding="utf-8")
with open(os.environ["GITHUB_OUTPUT"],"a",encoding="utf-8") as f: f.write(f"version={version}\n")
print("Verified standalone asset:",asset.name)
