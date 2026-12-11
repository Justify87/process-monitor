"""Package the already tested Windows executable as a single download."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import struct
import sys
root=Path(__file__).resolve().parents[1]
exe=root/"target/release/process-monitor.exe"
identity=root/"target"/"tested-exe.json"
def inspect_binary(path):
    data=path.read_bytes()
    if data[:2]!=b"MZ":raise SystemExit("Not a PE executable")
    pe=struct.unpack_from("<I",data,0x3c)[0]
    if data[pe:pe+4]!=b"PE\0\0":raise SystemExit("Invalid PE signature")
    machine=struct.unpack_from("<H",data,pe+4)[0]
    optional=pe+24
    magic=struct.unpack_from("<H",data,optional)[0]
    subsystem=struct.unpack_from("<H",data,optional+68)[0]
    if (machine,magic,subsystem)!=(0x8664,0x20b,2):raise SystemExit("Expected Windows x64 GUI executable")
    return dict(sha256=hashlib.sha256(data).hexdigest(),bytes=len(data),machine=machine,subsystem=subsystem)
if sys.argv[1:]==["--record-tested-binary"]:
    value=inspect_binary(exe)
    identity.write_text(json.dumps(value),encoding="utf-8")
    print("Pre-test executable identity:",json.dumps(value))
    sys.exit(0)
if sys.argv[1:]:raise SystemExit("Unexpected packaging arguments")
tested=json.loads(identity.read_text(encoding="utf-8"))
if inspect_binary(exe)!=tested:raise SystemExit("Release executable changed after validation")
metadata=json.loads(subprocess.check_output(["cargo","+stable","metadata","--locked","--no-deps","--format-version","1"],cwd=root))
version=next(p["version"] for p in metadata["packages"] if p["name"]=="process-monitor")
expected=os.environ.get("EXPECTED_VERSION")
if expected and expected!=version: raise SystemExit("Requested version differs from Cargo.toml")
if os.environ.get("RUNNER_ARCH")!="X64" or os.environ.get("RUNNER_OS")!="Windows": raise SystemExit("Expected Windows x64")
out=root/"dist"; out.mkdir()
asset=out/f"process-monitor-{version}-windows-x64.exe"
shutil.copyfile(exe,asset)
if inspect_binary(asset)!=tested:raise SystemExit("Packaged executable differs from tested executable")
reported=subprocess.check_output([str(asset),"--version"],text=True).strip()
if reported!=f"process-monitor {version}": raise SystemExit("Packaged version mismatch")
data=asset.read_bytes()
if not data.startswith(b"MZ"): raise SystemExit("Not a Windows executable")
(out/"SHA256SUMS.txt").write_bytes(f"{hashlib.sha256(data).hexdigest()}  {asset.name}\n".encode("ascii"))
compiler=subprocess.check_output(["rustc","+stable","--version"],text=True).strip()
(out/"build-info.json").write_text(json.dumps(dict(sha=os.environ["GITHUB_SHA"],tree=subprocess.check_output(["git","rev-parse","HEAD^{tree}"],cwd=root,text=True).strip(),arch="X64",os="Windows",rustc=compiler,tested_binary=tested,run_id=os.environ.get("GITHUB_RUN_ID"),run_attempt=os.environ.get("GITHUB_RUN_ATTEMPT"),event=os.environ.get("GITHUB_EVENT_NAME"),runner_image=os.environ.get("ImageVersion"))),encoding="utf-8")
with open(os.environ["GITHUB_OUTPUT"],"a",encoding="utf-8") as f: f.write(f"version={version}\n")
print("Verified standalone asset:",asset.name)
