#!/usr/bin/env python3
"""Writes the sheet (the meta repo's DESIGN.md, "The master password" and
"The screens (piece 7)", choice 5): a one-page PDF that comes with the app,
which someone who makes a vault that stays on their device saves or prints
and fills in by hand. It has blank lines for what the vault is called, its
master password, where the backups are, and the date, and says to keep it
as they'd keep a passport. The app writes nothing on it, and nothing on it
comes from a vault.

Python's standard library only, and the same bytes every time: no dates, no
random document ID, nothing compressed, and Helvetica, which every PDF
reader has, so no font is embedded. tools/check-sheet.py fails CI if the
committed file isn't exactly what this writes.

    python3 tools/make-sheet.py            # writes app/assets/sheet/passbundle-sheet.pdf
    python3 tools/make-sheet.py --print    # the bytes on standard output
"""

import os
import sys

OUT = os.path.join(
    os.path.dirname(os.path.abspath(__file__)),
    "..",
    "app",
    "assets",
    "sheet",
    "passbundle-sheet.pdf",
)

# US Letter, in points. The text stays inside A4's width too.
WIDTH, HEIGHT = 612, 792
LEFT, RIGHT = 72, 540

# What it says, top to bottom: (font, size, text). Each field's label has
# as many blank lines under it as it says.
TITLE = "PassBundle"
SUBTITLE = "Your vault on this device"
WORDS = [
    "Fill this in by hand. PassBundle writes nothing on it.",
    "Nobody can reset your master password or open your vault without it,",
    "including PassBundle.",
]
FIELDS = [
    ("What the vault is called", 1),
    ("Its master password", 2),
    ("Where the backups are", 2),
    ("Date", 1),
]
KEEP = "Keep this sheet as you'd keep your passport."


def text(value):
    """A PDF string: ASCII only, with its parentheses and backslashes
    escaped."""
    assert all(32 <= ord(c) < 127 for c in value), value
    return "(" + value.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)") + ")"


def content():
    """The page's drawing: its text, then its blank lines."""
    ops = []

    def show(font, size, x, y, words):
        ops.append(f"BT /{font} {size} Tf {x} {y} Td {text(words)} Tj ET")

    y = 708
    show("F2", 24, LEFT, y, TITLE)
    y -= 26
    show("F1", 14, LEFT, y, SUBTITLE)
    y -= 34
    for line in WORDS:
        show("F1", 11, LEFT, y, line)
        y -= 16
    y -= 22
    lines = []
    for label, count in FIELDS:
        show("F2", 11, LEFT, y, label)
        for _ in range(count):
            y -= 30
            lines.append(y)
        y -= 34
    show("F1", 11, LEFT, y, KEEP)
    # The blank lines, thin and gray.
    ops.append("0.4 w 0.55 G")
    for at in lines:
        ops.append(f"{LEFT} {at} m {RIGHT} {at} l S")
    return ("\n".join(ops) + "\n").encode("ascii")


def sheet():
    """The whole file, as bytes."""
    stream = content()
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        (
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {WIDTH} {HEIGHT}] "
            "/Resources << /Font << /F1 4 0 R /F2 5 0 R >> >> /Contents 6 0 R >>"
        ).encode("ascii"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>",
        f"<< /Length {len(stream)} >>\nstream\n".encode("ascii") + stream + b"endstream",
        b"<< /Title (PassBundle sheet) /Producer (tools/make-sheet.py) >>",
    ]
    out = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for number, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out += f"{number} 0 obj\n".encode("ascii") + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n".encode("ascii")
    out += b"0000000000 65535 f \n"
    for offset in offsets:
        out += f"{offset:010d} 00000 n \n".encode("ascii")
    out += (
        f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R /Info {len(objects)} 0 R >>\n"
        f"startxref\n{xref}\n%%EOF\n"
    ).encode("ascii")
    return bytes(out)


def main():
    if sys.argv[1:] == ["--print"]:
        sys.stdout.buffer.write(sheet())
        return
    if sys.argv[1:]:
        sys.exit("usage: make-sheet.py [--print]")
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "wb") as f:
        f.write(sheet())
    print(os.path.normpath(OUT))


if __name__ == "__main__":
    main()
