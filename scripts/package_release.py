"""Package the already tested Windows executable as a single download."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import struct
import sys
from release import input_hashes
from icon_resource import read_ico, validate_group
root=Path(__file__).resolve().parents[1]
exe=root/"target/release/process-monitor.exe"
identity=root/"target"/"tested-exe.json"
def icon_sizes(path):
    import ctypes as c
    from ctypes import wintypes as w
    k=c.WinDLL("kernel32",use_last_error=True)
    k.LoadLibraryExW.argtypes=[w.LPCWSTR,w.HANDLE,w.DWORD];k.LoadLibraryExW.restype=w.HANDLE
    k.FindResourceW.argtypes=[w.HANDLE,c.c_void_p,c.c_void_p];k.FindResourceW.restype=w.HANDLE
    k.SizeofResource.argtypes=[w.HANDLE,w.HANDLE];k.SizeofResource.restype=w.DWORD
    k.LoadResource.argtypes=[w.HANDLE,w.HANDLE];k.LoadResource.restype=w.HANDLE
    k.LockResource.argtypes=[w.HANDLE];k.LockResource.restype=c.c_void_p
    k.FreeLibrary.argtypes=[w.HANDLE];k.FreeLibrary.restype=w.BOOL
    module=k.LoadLibraryExW(str(path),None,0x22)
    if not module:raise c.WinError(c.get_last_error())
    try:
        def resource_bytes(identifier, kind):
            resource=k.FindResourceW(module,identifier,kind)
            if not resource:return None
            size=k.SizeofResource(module,resource)
            pointer=k.LockResource(k.LoadResource(module,resource))
            return c.string_at(pointer,size) if pointer and size else None
        group=resource_bytes(101,14)
        if group is None:raise SystemExit("Required embedded RT_GROUP_ICON is missing")
        try:
            source=read_ico((root/"assets/process-monitor.ico").read_bytes())
            return validate_group(group,lambda rid:resource_bytes(rid,3),source)
        except ValueError as error:
            raise SystemExit(str(error)) from error
    finally:k.FreeLibrary(module)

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
    return dict(sha256=hashlib.sha256(data).hexdigest(),bytes=len(data),machine=machine,subsystem=subsystem,icon_sizes=icon_sizes(path))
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
notices=subprocess.check_output([str(asset),"--licenses"]).decode("utf-8").replace("\r\n","\n")
expected_notices=(root/"LICENSE").read_text(encoding="utf-8")+"\n"+(root/"THIRD_PARTY_NOTICES.txt").read_text(encoding="utf-8")
if notices!=expected_notices:raise SystemExit("Packaged license texts differ from reviewed sources")
data=asset.read_bytes()
if not data.startswith(b"MZ"): raise SystemExit("Not a Windows executable")
(out/"SHA256SUMS.txt").write_bytes(f"{hashlib.sha256(data).hexdigest()}  {asset.name}\n".encode("ascii"))
# Release runs record the measured idle footprint of the exact tested binary.
footprint=None
if expected:
    footprint=json.loads((root/"target"/"idle-footprint.json").read_text(encoding="utf-8"))
    if footprint["sha256"]!=tested["sha256"]:raise SystemExit("Idle measurements refer to another binary")
compiler=subprocess.check_output(["rustc","+stable","--version"],text=True).strip()
(out/"build-info.json").write_text(json.dumps(dict(sha=os.environ["GITHUB_SHA"],tree=subprocess.check_output(["git","rev-parse","HEAD^{tree}"],cwd=root,text=True).strip(),arch="X64",os="Windows",version=version,cargo_inputs=input_hashes(root,version),rustc=compiler,tested_binary=tested,idle_footprint=footprint,run_id=os.environ.get("GITHUB_RUN_ID"),run_attempt=os.environ.get("GITHUB_RUN_ATTEMPT"),event=os.environ.get("GITHUB_EVENT_NAME"),runner_image=os.environ.get("ImageVersion"))),encoding="utf-8")
with open(os.environ["GITHUB_OUTPUT"],"a",encoding="utf-8") as f: f.write(f"version={version}\n")
print("Verified standalone asset:",asset.name)
