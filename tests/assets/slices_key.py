"""Adds a second key to the `hitbox` slice at (16, 2) of tests/assets/slices.aseprite: from frame
3 on, it is at (20, 6), 4 x 4. Aseprite's Lua API cannot key a slice per frame, so the file
is made in two steps: an Aseprite script draws the 32 x 24 sprite of four frames (a 12 x 12
panel whose every pixel has its own colour at the top left, a grey figure at x 16..25,
y 2..19) with three slices (`hitbox` at 16,2 4x4; `hitbox` at 16,14 6x3 with user data
`weak`; `box` at 0,0 12x12 with its nine-slice centre at 4,4 4x4), and this script keys the
one at (16, 2). See tests/slices_and_panels.rs. No `aseprite` binary is on the PATH: run the
Aseprite script through the Aseprite MCP's run_lua_script and save with an absolute
spr:saveAs(path).

Usage: python3 -I tests/assets/slices_key.py tests/assets/slices.aseprite
"""

import struct
import sys

SLICE = 0x2022


def main(path):
    data = bytearray(open(path, "rb").read())
    frames = struct.unpack_from("<H", data, 6)[0]
    at = 128
    for _ in range(frames):
        frame_len = struct.unpack_from("<I", data, at)[0]
        chunk = at + 16
        while chunk < at + frame_len:
            size, kind = struct.unpack_from("<IH", data, chunk)
            if kind == SLICE:
                body = chunk + 6
                keys, flags = struct.unpack_from("<II", data, body)
                name_len = struct.unpack_from("<H", data, body + 12)[0]
                name = data[body + 14 : body + 14 + name_len].decode()
                key_at = body + 14 + name_len
                origin = struct.unpack_from("<ii", data, key_at + 4)
                if name == "hitbox" and keys == 1 and origin == (16, 2):
                    first = data[key_at : key_at + 20]
                    second = struct.pack("<IiiII", 3, 20, 6, 4, 4)
                    data[key_at + 20 : key_at + 20] = second
                    struct.pack_into("<I", data, body, 2)
                    struct.pack_into("<I", data, chunk, size + 20)
                    struct.pack_into("<I", data, at, frame_len + 20)
                    struct.pack_into("<I", data, 0, len(data))
                    open(path, "wb").write(data)
                    print("keyed", first.hex(), "then", second.hex())
                    return
            chunk += size
        at += frame_len
    sys.exit("no unkeyed hitbox slice at (16, 2) found")


main(sys.argv[1])
