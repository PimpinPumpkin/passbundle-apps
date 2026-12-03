#!/usr/bin/env python3
"""Tests of tools/check-strace.py, on made-up strace lines as `strace -f -o`
writes them: what's listed passes, and each thing it looks for fails, from
the app's program or a thread or child of it, and never from the test tool
or the build around it. A check that finds nothing would pass, so this runs
first (.github/workflows/ci.yml).

    python3 tools/check-strace-test.py
"""

import importlib.util
import os
import sys

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("check_strace", os.path.join(HERE, "check-strace.py"))
check_strace = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check_strace)

# The test tool (100), which starts the app (200 before its execve), whose
# thread (201) and child (300) are its own; the build (400) is the tool's.
START = [
    '100 execve("/opt/flutter/bin/cache/dart-sdk/bin/dart", ["dart"], 0x1 /* 9 vars */) = 0',
    '100 clone(child_stack=NULL, flags=CLONE_CHILD_CLEARTID|SIGCHLD) = 400',
    '400 connect(3, {sa_family=AF_INET, sin_port=htons(443), sin_addr=inet_addr("140.82.112.3")}, 16) = 0',
    '100 clone(child_stack=NULL, flags=CLONE_CHILD_CLEARTID|SIGCHLD) = 200',
    '200 connect(4, {sa_family=AF_INET, sin_port=htons(80), sin_addr=inet_addr("10.0.0.1")}, 16) = 0',
    '200 execve("/w/app/build/linux/x64/debug/bundle/passbundle", ["passbundle"], 0x2 /* 60 vars */) = 0',
    '200 clone3({flags=CLONE_VM|CLONE_FS|CLONE_FILES|CLONE_SIGHAND|CLONE_THREAD|CLONE_SYSVSEM, child_tid=0x7f}, 88) = 201',
    '201 clone(child_stack=NULL, flags=CLONE_CHILD_CLEARTID|SIGCHLD <unfinished ...>',
    '201 <... clone resumed>) = 300',
]
LISTED = [
    '200 connect(5, {sa_family=AF_UNIX, sun_path=@"/tmp/.X11-unix/X95"}, 21) = 0',
    '200 connect(7, {sa_family=AF_UNIX, sun_path="/run/user/1001/wayland-0"}, 27) = -1 ENOENT (No such file or directory)',
    '201 connect(6, {sa_family=AF_UNIX, sun_path="/tmp/dbus-AbCdEf123"}, 110) = 0',
    '201 connect(7, {sa_family=AF_UNIX, sun_path="/run/dbus/system_bus_socket"}, 110) = 0',
    '200 connect(8, {sa_family=AF_UNIX, sun_path="/var/run/nscd/socket"}, 110) = -1 ENOENT (No such file or directory)',
    '200 socket(AF_INET, SOCK_STREAM|SOCK_CLOEXEC, IPPROTO_TCP) = 9',
    '200 bind(9, {sa_family=AF_INET, sin_port=htons(0), sin_addr=inet_addr("127.0.0.1")}, 16) = 0',
    '200 listen(9, 128) = 0',
    '201 sendto(10, "x", 1, 0, {sa_family=AF_NETLINK, nl_pid=0, nl_groups=00000000}, 12) = 1',
    '201 sendmsg(6, {msg_name=NULL, msg_namelen=0, msg_iov=[{iov_base="l", iov_len=1}]}, MSG_NOSIGNAL) = 1',
]


def run(lines):
    return check_strace.check(lines)


def must_pass(lines, about):
    problems, _ = run(lines)
    assert not problems, f"{about}: {problems}"


def must_fail(lines, about):
    problems, _ = run(lines)
    assert problems, f"{about}: passed"


def main():
    # What's listed passes, and the tool's and the build's own don't count.
    must_pass(START + LISTED, "the listed ones")
    _, said = run(START + LISTED)
    assert any("X server" in s for s in said), said
    assert any("Wayland" in s for s in said), said
    assert any("Dart VM service" in s for s in said), said

    # Each thing it looks for, from the app, its thread, and its child.
    for pid in (200, 201, 300):
        must_fail(
            START
            + [f'{pid} connect(5, {{sa_family=AF_INET, sin_port=htons(53), sin_addr=inet_addr("127.0.0.53")}}, 16) = 0'],
            f"a DNS lookup from {pid}",
        )
        must_fail(
            START
            + [
                f'{pid} connect(5, {{sa_family=AF_INET6, sin6_port=htons(443), sin6_flowinfo=htonl(0), inet_pton(AF_INET6, "2606:4700::1", &sin6_addr), sin6_scope_id=0}}, 28) = -1 ENETUNREACH (Network is unreachable)'
            ],
            f"IPv6 from {pid}, even refused",
        )
        must_fail(
            START
            + [f'{pid} sendto(5, "q", 1, 0, {{sa_family=AF_INET, sin_port=htons(53), sin_addr=inet_addr("8.8.8.8")}}, 16) = 1'],
            f"a sendto to the internet from {pid}",
        )
        must_fail(
            START
            + [f'{pid} sendmsg(5, {{msg_name={{sa_family=AF_INET, sin_port=htons(443), sin_addr=inet_addr("1.1.1.1")}}, msg_namelen=16}}, 0) = 1'],
            f"a sendmsg to the internet from {pid}",
        )
        must_fail(
            START
            + [f'{pid} connect(5, {{sa_family=AF_UNIX, sun_path="/run/systemd/resolve/io.systemd.Resolve"}}, 110) = 0'],
            f"systemd-resolved from {pid}",
        )
        must_fail(
            START
            + [f'{pid} connect(5, {{sa_family=AF_UNIX, sun_path="/run/avahi-daemon/socket"}}, 110) = 0'],
            f"avahi from {pid}",
        )
        must_fail(
            START
            + [f'{pid} connect(5, {{sa_family=AF_UNIX, sun_path="/run/user/1001/somewhere-else"}}, 110) = 0'],
            f"a local socket not on the list from {pid}",
        )
        must_fail(
            START
            + [f'{pid} bind(9, {{sa_family=AF_INET, sin_port=htons(8080), sin_addr=inet_addr("0.0.0.0")}}, 16) = 0'],
            f"a listening socket open to other computers from {pid}",
        )
        must_fail(
            START
            + [f'{pid} connect(5, {{sa_family=AF_BLUETOOTH, sa_data="\\x01\\x02"}}, 10) = 0'],
            f"a kind of socket it doesn't know from {pid}",
        )
    # Before its execve, pid 200 was the tool's; and the app has to have
    # started at all.
    must_pass(START + LISTED, "the tool's own connects before the app started")
    must_fail(START[:5], "an app that never started")
    print("check-strace-test: every case")


if __name__ == "__main__":
    main()
