"""Test photos for ci/storage_test.sh (crates/server/src/photos.rs), made and
checked with Pillow.

    python3 ci/storage_photos.py make DIR
        gps.jpg     64x32, left half red, right half blue, EXIF orientation 6
                    ("turn 90 degrees clockwise to show"), a GPS location and
                    a camera make, model and serial number
        big.jpg     1600x1200 noise at quality 100 (over 2 MB: far smaller at 90)
        modest.jpg  noise at quality 80, over 2 MB (re-encoding wouldn't save 30%)
        meta.png    a PNG with EXIF (GPS) and XMP chunks and a plain comment
    python3 ci/storage_photos.py check-gps FILE
        no EXIF GPS, no camera details, upright (32x64: red on top, blue below)
    python3 ci/storage_photos.py check-png ORIGINAL STORED
        same pixels; the EXIF and XMP are gone, the comment stays
    python3 ci/storage_photos.py size FILE   -> "W H"
"""

import sys

from PIL import Image, PngImagePlugin

GPS = {1: "S", 2: (33.0, 52.0, 4.0), 3: "E", 4: (151.0, 12.0, 30.0)}


def exif_with_gps(orientation):
    exif = Image.Exif()
    exif[0x0112] = orientation
    exif[0x010F] = "SnoopCam"
    exif[0x0110] = "Model X"
    exif[0x8825] = GPS
    # Camera serial number (Exif IFD).
    exif[0x8769] = {0xA431: "SERIAL-0042"}
    return exif


def noise(w, h, seed):
    import random
    rnd = random.Random(seed)
    return Image.frombytes("RGB", (w, h), bytes(rnd.getrandbits(8) for _ in range(w * h * 3)))


def make(d):
    img = Image.new("RGB", (64, 32), (220, 30, 30))
    img.paste((30, 60, 220), (32, 0, 64, 32))
    img.save(f"{d}/gps.jpg", quality=92, exif=exif_with_gps(6))
    noise(1600, 1200, 1).save(f"{d}/big.jpg", quality=100)
    noise(2200, 1700, 2).save(f"{d}/modest.jpg", quality=80)
    info = PngImagePlugin.PngInfo()
    info.add_text("Comment", "drawn in paint")
    info.add_itxt("XML:com.adobe.xmp", "<x:xmpmeta><exif:GPSLatitude>33,52S</exif:GPSLatitude></x:xmpmeta>")
    png = Image.new("RGB", (40, 30), (255, 140, 40))
    png.save(f"{d}/meta.png", pnginfo=info, exif=exif_with_gps(1))


def check_gps(path):
    img = Image.open(path)
    exif = img.getexif()
    assert 0x8825 not in exif, f"GPS still there: {dict(exif)}"
    assert not exif.get_ifd(0x8825), "a GPS block is still there"
    assert 0x010F not in exif and 0x0110 not in exif, f"camera details still there: {dict(exif)}"
    assert exif.get(0x0112, 1) == 1, f"still tagged sideways: {exif.get(0x0112)}"
    raw = open(path, "rb").read()
    assert b"SERIAL-0042" not in raw and b"SnoopCam" not in raw, "camera details in the bytes"
    assert img.size == (32, 64), f"not turned upright: {img.size}"
    rgb = img.convert("RGB")
    top, bottom = rgb.getpixel((16, 10)), rgb.getpixel((16, 54))
    assert top[0] > 150 and top[2] < 100, f"top should be red: {top}"
    assert bottom[2] > 150 and bottom[0] < 100, f"bottom should be blue: {bottom}"
    print(f"upright {img.size}, no GPS or camera details (top {top}, bottom {bottom})")


def check_png(original, stored):
    a, b = Image.open(original), Image.open(stored)
    assert a.size == b.size and a.convert("RGB").tobytes() == b.convert("RGB").tobytes(), "pixels changed"
    raw = open(stored, "rb").read()
    assert b"eXIf" not in raw and b"xmpmeta" not in raw and b"GPS" not in raw, "EXIF/XMP still there"
    assert b"drawn in paint" in raw, "the plain comment should stay"
    print("PNG: same pixels, EXIF and XMP gone, comment kept")


if __name__ == "__main__":
    cmd = sys.argv[1]
    if cmd == "make":
        make(sys.argv[2])
    elif cmd == "check-gps":
        check_gps(sys.argv[2])
    elif cmd == "check-png":
        check_png(sys.argv[2], sys.argv[3])
    elif cmd == "size":
        print(*Image.open(sys.argv[2]).size)
    else:
        sys.exit(f"unknown command {cmd}")
