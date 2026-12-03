#!/usr/bin/env python3
"""Fails if the sheet the app comes with (app/assets/sheet/passbundle-sheet.pdf)
isn't byte for byte what tools/make-sheet.py writes, or if what it writes
isn't the sheet the design has (the meta repo's DESIGN.md, "The screens
(piece 7)"): one page; the words to fill it in by hand and to keep it as a
passport is kept; a label for what the vault is called, its master
password, where the backups are, and the date, with blank lines under each
(two for the password and the backups); its file whole (every object where
the cross-reference table says); and nothing in it that changes from one
run to the next, such as a date. CI runs it (.github/workflows/ci.yml).

    python3 tools/check-sheet.py
"""

import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
COMMITTED = os.path.join(HERE, "..", "app", "assets", "sheet", "passbundle-sheet.pdf")

LABELS = [
    ("What the vault is called", 1),
    ("Its master password", 2),
    ("Where the backups are", 2),
    ("Date", 1),
]


def fail(why):
    print(f"check-sheet: {why}", file=sys.stderr)
    sys.exit(1)


def written():
    """What the script writes, without writing anything."""
    run = subprocess.run(
        [sys.executable, "-I", os.path.join(HERE, "make-sheet.py"), "--print"],
        capture_output=True,
        check=False,
    )
    if run.returncode != 0:
        fail("tools/make-sheet.py failed: " + run.stderr.decode(errors="replace"))
    return run.stdout


def check_sheet(pdf):
    """What the sheet must be, whoever wrote it."""
    if not pdf.startswith(b"%PDF-1.") or not pdf.rstrip().endswith(b"%%EOF"):
        fail("it isn't a whole PDF")
    if pdf.count(b"/Type /Page ") != 1 or b"/Count 1 " not in pdf:
        fail("it isn't one page")
    for unstable in (b"/CreationDate", b"/ModDate", b"/ID"):
        if unstable in pdf:
            fail(f"it has {unstable.decode()}, which changes from run to run")
    # Every object where the cross-reference table says it is.
    start = int(re.search(rb"startxref\n(\d+)\n", pdf).group(1))
    table = re.match(rb"xref\n0 (\d+)\n", pdf[start:])
    if not table:
        fail("its cross-reference table isn't where startxref says")
    count = int(table.group(1))
    entries = pdf[start + table.end() : start + table.end() + 20 * count]
    for number in range(1, count):
        offset = int(entries[20 * number : 20 * number + 10])
        if not pdf[offset:].startswith(f"{number} 0 obj\n".encode("ascii")):
            fail(f"object {number} isn't at {offset}")
    # The page's drawing.
    match = re.search(rb"<< /Length (\d+) >>\nstream\n", pdf)
    if not match:
        fail("it has no page content")
    stream = pdf[match.end() : match.end() + int(match.group(1))].decode("ascii")
    if not pdf[match.end() + int(match.group(1)) :].startswith(b"endstream"):
        fail("its content isn't as long as it says")
    shown = re.findall(r"BT /F\d+ [\d.]+ Tf ([\d.]+) ([\d.]+) Td \(((?:[^()\\]|\\.)*)\) Tj ET", stream)
    words = [w for _, _, w in shown]
    for needed in ("by hand", "passport"):
        if not any(needed in w for w in words):
            fail(f"nothing on it says {needed!r}")
    lines = [float(y) for y in re.findall(r"72 ([\d.]+) m 540 \1 l S", stream)]
    if len(lines) != sum(count for _, count in LABELS):
        fail(f"it has {len(lines)} blank lines, not {sum(c for _, c in LABELS)}")
    # Each label, with its own blank lines under it, before the next label.
    at = {w: float(y) for _, y, w in shown}
    for i, (label, count) in enumerate(LABELS):
        if label not in at:
            fail(f"it has no {label!r}")
        below = at[LABELS[i + 1][0]] if i + 1 < len(LABELS) else at[next(w for w in words if "passport" in w)]
        under = [y for y in lines if below < y < at[label]]
        if len(under) != count:
            fail(f"{label!r} has {len(under)} blank lines under it, not {count}")


def main():
    made = written()
    check_sheet(made)
    try:
        with open(COMMITTED, "rb") as f:
            committed = f.read()
    except FileNotFoundError:
        fail("app/assets/sheet/passbundle-sheet.pdf isn't there: run tools/make-sheet.py")
    if committed != made:
        fail(
            "app/assets/sheet/passbundle-sheet.pdf isn't what tools/make-sheet.py writes: "
            "run it, and commit the file"
        )
    print(f"check-sheet: the sheet is what tools/make-sheet.py writes ({len(made)} bytes), with its lines")


if __name__ == "__main__":
    main()
