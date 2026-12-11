"""Deterministic notices from the exact Cargo.lock-resolved package sources.

The temporary --discover mode returns public license texts for initial review.
The permanent check will compare the reviewed committed notice to this output.
"""
import base64
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tomllib

root=Path(__file__).resolve().parents[1]
def generate():
    data=json.loads(subprocess.check_output(
        ["cargo","+stable","metadata","--locked","--format-version","1"],cwd=root))
    locked=tomllib.loads((root/"Cargo.lock").read_text(encoding="utf-8"))
    packages={(p["name"],p["version"]):p for p in data["packages"]}
    texts={}
    rows=[]
    for entry in sorted(locked["package"],key=lambda p:(p["name"],p["version"])):
        if "source" not in entry:continue
        key=(entry["name"],entry["version"])
        package=packages.get(key)
        if package is None:raise SystemExit(f"Locked package not resolved: {key}")
        directory=Path(package["manifest_path"]).parent
        files={p for p in directory.iterdir() if p.is_file() and
               p.name.upper().startswith(("LICENSE","LICENCE","COPYING","NOTICE","COPYRIGHT"))}
        if package.get("license_file"):
            files.add(directory/package["license_file"])
        if not files:raise SystemExit(f"No actual license files for {key}; inspect exact upstream source")
        references=[]
        for file in sorted(files,key=lambda p:p.name):
            value=file.read_text(encoding="utf-8-sig").replace("\r\n","\n").rstrip()+"\n"
            digest=hashlib.sha256(value.encode("utf-8")).hexdigest()
            texts[digest]=value
            references.append(file.name+" ["+digest[:16]+"]")
        rows.append(f'{key[0]} {key[1]} — {package.get("license") or "see text"}\n  '+", ".join(references))
    result=["Process Monitor — third-party notices\n",
        "Exact locked Rust dependency package sources (including build-time and platform-specific packages conservatively).\n",
        "Identical license texts are included once and referenced by content digest. See each package's license expression for its terms.\n",
        "\n".join(rows),"\n\nLICENSE TEXTS\n"]
    for digest,value in sorted(texts.items()):
        result.extend(["\n"+"="*72+"\n",f"[{digest[:16]}]\n",value])
    return "".join(result).encode("utf-8")

if __name__=="__main__":
    value=generate()
    if sys.argv[1:]==["--discover"]:
        path=root/"target"/"third-party-notices.txt"
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(value)
        encoded=base64.b64encode(value).decode("ascii")
        print("M09-NOTICE-SHA256:"+hashlib.sha256(value).hexdigest())
        for i in range(0,len(encoded),4000):print("M09-NOTICE-BASE64:"+encoded[i:i+4000])
        print("M09-NOTICE-END")
    elif not sys.argv[1:]:
        if (root/"THIRD_PARTY_NOTICES.txt").read_bytes()!=value:
            raise SystemExit("Third-party notices differ from exact locked dependency sources")
        print("Third-party notices match the locked package sources")
    else:raise SystemExit("Unknown license verification option")
