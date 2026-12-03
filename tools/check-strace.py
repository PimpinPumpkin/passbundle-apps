#!/usr/bin/env python3
"""Reads what strace saw the Linux app do while it made and used a vault that
stays on this device (CI's App job runs app/integration_test/local_vault_test.dart
under `strace -f --seccomp-bpf -e trace=%network,%process -o FILE flutter test
... -d linux`), and fails on anything the app's own processes reached that
isn't on the list below (the meta repo's DESIGN.md, "Nothing on the network",
step 6, and "The screens (piece 7)"):

- any connect, sendto, sendmsg, or sendmmsg to an internet address (IPv4 or
  IPv6), which includes a name lookup through DNS;
- any lookup through the system's resolver over a local socket
  (systemd-resolved's, avahi's);
- any other connect to a local (Unix) socket that isn't listed with why;
- an internet socket bound to anything but this computer (127.0.0.1, ::1).

The app's processes are the one that ran the app's program
(.../bundle/passbundle) and everything it started, threads included; the
test tool, the build, and the rest are left out. The Dart VM service the test
tool drives a debug build through listens on this computer, and is said, not
failed: a release has none.

    python3 tools/check-strace.py STRACE_FILE
"""

import re
import sys

# Local sockets the app's toolkit or the system opens, with why.
LISTED = [
    (r"^@?/tmp/\.X11-unix/X\d+$", "the X server (Xvfb in CI), which draws the window"),
    (
        r"^(/run/user/\d+|/tmp)/wayland-\d+$",
        "a Wayland compositor, which GTK tries before X to draw the window (there's none in CI, so it fails)",
    ),
    (
        r"^@?/tmp/dbus-[A-Za-z0-9]+$",
        "the D-Bus session bus dbus-run-session started: GTK's settings, the accessibility bus's address, and GNOME's idle time for locking",
    ),
    (r"^/run/user/\d+/bus$", "the D-Bus session bus, where the desktop keeps it there"),
    (
        r"^/(var/)?run/dbus/system_bus_socket$",
        "the D-Bus system bus: logind, for the screen locking and the computer going to sleep",
    ),
    (r"^@?/run/user/\d+/at-spi/bus(_\d+)?$", "the accessibility bus, which GTK joins"),
    (r"^@?/tmp/at-spi2?[-/]", "the accessibility bus, where it's in /tmp"),
    (
        r"^/(var/)?run/nscd/socket$",
        "glibc asks nscd first for a user's name and home folder (and isn't running on CI's machines, so it fails)",
    ),
    (r"^/run/systemd/userdb/", "glibc's nss-systemd, asking systemd about users and groups"),
    (r"^/run/systemd/journal/", "GLib's log, where it writes to the journal"),
    (r"^/run/user/\d+/gvfsd/", "GIO's virtual file systems (gvfs), where they run"),
    (r"^@?/home/[^/]+/\.cache/ibus/", "the input method (IBus), where one runs"),
]

# Local sockets that are a name lookup: never.
LOOKUPS = [
    (r"^/run/systemd/resolve/", "systemd-resolved: a name lookup"),
    (r"^/(var/)?run/avahi-daemon/socket$", "avahi: a name lookup (mDNS)"),
]

APP = re.compile(r'execve\("([^"]*/bundle/passbundle)"')
SPAWN = re.compile(r"\b(?:clone3?|fork|vfork)\(|<\.\.\. (?:clone3?|fork|vfork) resumed>")
RETURNED = re.compile(r"=\s*(\d+)\s*$")
FAMILY = re.compile(r"sa_family=(AF_[A-Z0-9]+)")
UNIX_PATH = re.compile(r'sun_path=(@?)"((?:[^"\\]|\\.)*)"')
INET = re.compile(r'inet_addr\("([^"]+)"\)|inet_pton\(AF_INET6, "([^"]+)"')
LINE = re.compile(r"^(\d+)\s+(.*)$")


def check(lines):
    """What the app's processes did: (problems, said), each a list of lines
    in words."""
    app_pid, app_at = None, None
    parsed = []
    for at, raw in enumerate(lines):
        m = LINE.match(raw.rstrip("\n"))
        if not m:
            continue
        pid, call = int(m.group(1)), m.group(2)
        parsed.append((at, pid, call))
        if app_pid is None and APP.search(call) and "= -1" not in call:
            app_pid, app_at = pid, at
    if app_pid is None:
        return ["strace never saw the app's program (.../bundle/passbundle) start"], []

    # The app's processes and threads: what it started, and what those did.
    tree = {app_pid}
    for at, pid, call in parsed:
        if at < app_at or pid not in tree:
            continue
        if SPAWN.search(call):
            child = RETURNED.search(call)
            if child and int(child.group(1)) > 0:
                tree.add(int(child.group(1)))

    problems, said = [], []
    for at, pid, call in parsed:
        if pid not in tree or (pid == app_pid and at < app_at):
            continue
        name = call.split("(", 1)[0].lstrip("<. ")
        if call.startswith("<..."):
            continue
        family = FAMILY.search(call)
        family = family.group(1) if family else None
        if name in ("connect", "sendto", "sendmsg", "sendmmsg"):
            if family in ("AF_INET", "AF_INET6"):
                where = INET.search(call)
                address = (where.group(1) or where.group(2)) if where else "an address"
                problems.append(f"{name} to {address} (pid {pid}): {call}")
            elif family == "AF_UNIX":
                path = UNIX_PATH.search(call)
                if not path:
                    # An unnamed socket (a socketpair's), or one it can't read.
                    if name == "connect":
                        problems.append(f"a connect to a local socket it can't read (pid {pid}): {call}")
                    continue
                target = path.group(1) + path.group(2)
                lookup = next((why for p, why in LOOKUPS if re.search(p, target)), None)
                listed = next((why for p, why in LISTED if re.search(p, target)), None)
                if lookup:
                    problems.append(f"{lookup}, at {target} (pid {pid})")
                elif listed:
                    said.append(f"{target}: {listed}")
                else:
                    problems.append(f"{name} to {target}, which isn't on the list (pid {pid}): {call}")
            elif family == "AF_NETLINK":
                said.append("netlink: the kernel's own socket, which never leaves the computer")
            elif family is not None or name == "connect":
                problems.append(f"{name} it doesn't know (pid {pid}): {call}")
            # A send with no address goes where its socket connected, which
            # was checked as it connected.
        elif name == "bind" and family in ("AF_INET", "AF_INET6"):
            where = INET.search(call)
            address = (where.group(1) or where.group(2)) if where else ""
            if address in ("127.0.0.1", "::1"):
                said.append(
                    f"a listening socket on {address}: the Dart VM service the test tool drives a debug build through (a release has none)"
                )
            else:
                problems.append(f"an internet socket bound to {address or 'an address'} (pid {pid}): {call}")
    return problems, said


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: check-strace.py STRACE_FILE")
    with open(sys.argv[1], encoding="utf-8", errors="replace") as f:
        problems, said = check(f.readlines())
    for line in sorted(set(said)):
        print(f"listed: {line}")
    if problems:
        for line in problems:
            print(f"check-strace: {line}", file=sys.stderr)
        sys.exit(1)
    print("check-strace: the app connected to nothing but what's listed")


if __name__ == "__main__":
    main()
