"""Development-only: rasterize the canonical SVG separately at each native size."""
from io import BytesIO
from pathlib import Path
import struct
import sys
import cairosvg
from PIL import Image
from icon_resource import read_ico

ROOT = Path(__file__).resolve().parents[1]
SIZES = (16, 20, 24, 32, 40, 48, 64, 256)


def generate(source):
    frames = []
    for size in SIZES:
        png = cairosvg.svg2png(bytestring=source, output_width=size, output_height=size)
        with Image.open(BytesIO(png)) as image:
            frames.append(image.convert("RGBA"))
    stream = BytesIO()
    frames[-1].save(stream, format="ICO", sizes=[(n,n) for n in SIZES], append_images=frames[:-1])
    result = bytearray(stream.getvalue())
    # Pillow writes zero planes in PNG ICO entries; explicitly declare one 32-bit plane.
    for i in range(len(SIZES)):
        struct.pack_into("<H", result, 6 + 16*i + 4, 1)
    return bytes(result)


def pixels(payload):
    with Image.open(BytesIO(payload)) as image:
        rgba = image.convert("RGBA")
        assert rgba.getpixel((0,0))[3] == 0
        assert rgba.getpixel((rgba.width-1,rgba.height-1))[3] == 0
        return rgba.tobytes()


def main():
    path = ROOT/"assets/process-monitor.ico"
    data = generate((ROOT/"assets/process-monitor.svg").read_bytes())
    rendered = read_ico(data)
    if sys.argv[1:] == ["--check"]:
        # Compare actual pixels, not platform-dependent PNG compression bytes.
        existing = read_ico(path.read_bytes())
        if rendered.keys() != existing.keys() or any(pixels(existing[n]) != pixels(rendered[n]) for n in rendered):
            raise SystemExit("Icon differs from canonical SVG render; regenerate with documented tools")
        print("All native icon frames match the canonical SVG render")
    elif not sys.argv[1:]:
        for payload in rendered.values():pixels(payload)
        path.write_bytes(data)
    else:
        raise SystemExit("Usage: generate_icon.py [--check]")


if __name__ == "__main__":
    main()
