"""Check the supplied icon and small browser artwork with Python's standard library."""
from base64 import b64decode
from hashlib import sha256
from pathlib import Path
from struct import unpack_from
from xml.etree import ElementTree

public = Path(__file__).parent / "public"
icon = (public / "highlands/botd-icon.png").read_bytes()
assert sha256(icon).hexdigest() == "700fc0457c7505237b43bcd3d9f2e6a4de546d0218166207f1f8f8bba21b5dbf"

# The browser SVG carries a native 16 px thumbnail, independent of external resources.
svg = ElementTree.parse(public / "favicon.svg")
image = svg.find("{http://www.w3.org/2000/svg}image")
png = b64decode(image.attrib["href"].split(",", 1)[1], validate=True)
assert png.startswith(b"\x89PNG\r\n\x1a\n") and unpack_from(">II", png, 16) == (16, 16)

# Sample the bottom-up 32-bit icon at actual size, without rescaling the larger variants.
ico = (public / "favicon.ico").read_bytes()
count = unpack_from("<H", ico, 4)[0]
entries = [unpack_from("<BBBBHHII", ico, 6 + 16 * i) for i in range(count)]
offset, = [e[-1] for e in entries if e[:2] == (16, 16) and e[5] == 32]
assert unpack_from("<I", ico, offset)[0] == 40


def rgb(x, y):
    start = offset + 40 + 4 * (16 * (15 - y) + x)
    return ico[start:start + 3][::-1]


assert min(rgb(5, 3)) > 200
assert all(max(rgb(5, y)) < 100 for y in range(5, 10))  # vertical eye
assert max(rgb(5, 14)) < 70 and min(rgb(5, 13)) > 160  # notch
for x, y in [(9, 10), (10, 10), (11, 10), (14, 13)]:  # wink and rim
    red, green, blue = rgb(x, y)
    assert red > green + 100 and red > blue + 80
print("PASS pixel icon, SVG and 16 px ICO")
