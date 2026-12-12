"""Check the exact native icon source and the resources embedded by Windows SDK RC."""
import struct

REQUIRED_SIZES = {16, 24, 32, 48, 64, 256}
PNG = b"\x89PNG\r\n\x1a\n"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def png_frame(data, size):
    require(len(data) >= 45 and data.startswith(PNG), "Expected PNG icon image")
    require(struct.unpack_from(">I4sIIBB", data, 8) == (13, b"IHDR", size, size, 8, 6),
            "Icon image must be square 32-bit RGBA at its declared size")
    require(data[-12:] == b"\x00\x00\x00\x00IEND\xaeB\x60\x82", "Truncated PNG icon image")


def dimensions(width, height, colors, reserved, planes, bits):
    require(width == height and colors == reserved == 0 and planes == 1 and bits == 32,
            "Invalid icon entry")
    return width or 256


def read_ico(data):
    require(len(data) >= 6, "Truncated ICO header")
    reserved, kind, count = struct.unpack_from("<HHH", data)
    directory_end = 6 + 16 * count
    require(reserved == 0 and kind == 1 and count > 0 and len(data) >= directory_end,
            "Invalid ICO directory")
    frames, ranges = {}, []
    for i in range(count):
        w, h, colors, zero, planes, bits, length, offset = struct.unpack_from("<BBBBHHII", data, 6 + 16*i)
        size = dimensions(w, h, colors, zero, planes, bits)
        require(size not in frames and offset >= directory_end and length > 0 and offset + length <= len(data),
                "Duplicate or out-of-range ICO image")
        require(all(offset + length <= lo or offset >= hi for lo, hi in ranges), "Overlapping ICO images")
        frame = data[offset:offset+length]
        png_frame(frame, size)
        frames[size] = frame
        ranges.append((offset, offset + length))
    require(REQUIRED_SIZES <= frames.keys(), "Missing required icon resolutions")
    return frames


def validate_group(data, lookup, source):
    require(len(data) >= 6, "Truncated embedded icon group")
    reserved, kind, count = struct.unpack_from("<HHH", data)
    require(reserved == 0 and kind == 1 and count == len(source) and len(data) == 6 + 14*count,
            "Embedded icon group differs from source directory")
    seen, resource_ids = set(), set()
    for i in range(count):
        w, h, colors, zero, planes, bits, length, rid = struct.unpack_from("<BBBBHHIH", data, 6+14*i)
        size = dimensions(w, h, colors, zero, planes, bits)
        require(size in source and size not in seen and rid != 0 and rid not in resource_ids,
                "Unexpected or duplicate embedded icon image")
        payload = lookup(rid)
        require(payload is not None and len(payload) == length and payload == source[size],
                "Embedded icon image differs from canonical derived ICO")
        seen.add(size)
        resource_ids.add(rid)
    require(seen == source.keys(), "Embedded icon resolutions differ from source")
    return sorted(seen)
