#!/usr/bin/env python3
"""Fails if anything in the apps that can reach the network isn't on the list
of what may (check-network.toml), or if something on the list is no longer
used (docs/core.md in the meta repo, "One way out to the network").

  python3 tools/check-network.py            # checks this repository
  python3 tools/check-network.py --found    # prints everything it finds
  python3 tools/check-network-test.py       # its own tests

It reads every file git has or would add, in Rust, Swift, Objective-C, C, C++,
Kotlin, Java, and Dart, tests included, and the direct dependencies in each
Cargo.toml, pubspec.yaml, and Gradle file. Each thing it finds has a name
("std::net::TcpListener", "URLSession"), and the list says which names each
file may use, and why. So a file that may read an IP address may not open a
connection, and what a Rust file uses only in its tests (an item under
#[cfg(test)], or a file that's such a module) has " (tests)" after its name,
so its tests' stand-ins don't let the rest of it connect to anything.

Comments don't count, and neither do strings, apart from imports and the code
inside one ("${...}", "\\(...)").

Unix domain sockets and Windows' named pipes (the desktop agent's) aren't the
network. They're told apart by what's used: UnixStream and UnixListener
aren't on the lists below, and neither is Android's LocalSocket. Of libc's
calls, socket() and socketpair() don't count when the code names AF_UNIX as
their first argument, nor getsockopt() when it asks who's at the other end
of one (SO_PEERCRED, LOCAL_PEERPID, LOCAL_PEERCRED), which only a Unix socket
answers. A named pipe doesn't count when it's made to refuse other computers
(PIPE_REJECT_REMOTE_CLIENTS).

What it can't see:
- What a library or the OS does itself: ureq's own sockets (the core's
  recorder sees those), looking up whether a server's certificate was
  revoked, Windows' security key window (which can use a phone), the push
  distributor's connection, a Flutter plugin or engine.
- A library that reaches the network and isn't on the lists below, and
  anything a listed one depends on. Only direct dependencies are read.
- A program that's started (xdg-open, a package manager), and an address
  that's handed to the browser (openUrl).
- A call made another way: through a name built as the program runs (dlsym,
  reflection, Dart's lookup), a macro that puts its name together, another
  name for something from another file (a type alias or re-export there), a
  method on a socket it was given, or a raw system call in assembly.
- A path on another computer (a Windows \\\\server\\share, a network drive),
  which the OS opens as a file. Swift's Data(contentsOf:) and the like take
  either, so each is listed, with what it opens.
- Shell, PowerShell, Python, JavaScript, and HTML, which are all tests'
  and builds' here: nothing in those is in the apps.
- Files git ignores, such as build outputs and what Flutter generates.
It's there so that nobody adds a request by accident or without saying why.
It isn't proof against someone who means to hide one: that's what reading
the change is for.
"""

import os
import re
import subprocess
import sys
import tomllib

LIST = "tools/check-network.toml"
DOCS = 'docs/core.md in the meta repo, "One way out to the network"'


# Reading code ---------------------------------------------------------------

LANGUAGES = {
    ".rs": "rust",
    ".swift": "swift",
    ".kt": "kotlin",
    ".kts": "kotlin",
    ".java": "java",
    ".dart": "dart",
    ".c": "c",
    ".cc": "c",
    ".cpp": "c",
    ".cxx": "c",
    ".h": "c",
    ".hh": "c",
    ".hpp": "c",
    ".m": "c",
    ".mm": "c",
}


class Reader:
    """A file's text with its comments, and what's in its strings, as spaces:
    the same length, with the same lines."""

    def __init__(self, text, language):
        self.text = text
        self.language = language
        self.out = list(text)
        self.without_comments = list(text)
        self.code(0, None)

    def blank(self, start, end, comment):
        for at in range(start, min(end, len(self.text))):
            if self.text[at] != "\n":
                self.out[at] = " "
                if comment:
                    self.without_comments[at] = " "

    def code(self, at, closer):
        """Reads code from `at`: to the end, or to the bracket that closes
        what's inside a string. Answers where it stopped."""
        text, end, depth = self.text, len(self.text), 0
        opener = {")": "(", "}": "{"}.get(closer)
        while at < end:
            if text.startswith("//", at):
                stop = text.find("\n", at)
                stop = end if stop < 0 else stop
                self.blank(at, stop, True)
                at = stop
                continue
            if text.startswith("/*", at):
                stop = self.comment(at)
                self.blank(at, stop, True)
                at = stop
                continue
            stop = self.string(at)
            if stop is not None:
                at = stop
                continue
            if closer and text[at] == opener:
                depth += 1
            elif closer and text[at] == closer:
                if depth == 0:
                    return at
                depth -= 1
            at += 1
        return at

    def comment(self, at):
        """Where the block comment at `at` ends. They nest, but not in C and
        Java."""
        if self.language in ("c", "java"):
            stop = self.text.find("*/", at + 2)
            return len(self.text) if stop < 0 else stop + 2
        depth = 0
        for mark in re.compile(r"/\*|\*/").finditer(self.text, at):
            depth += 1 if mark.group() == "/*" else -1
            if depth == 0:
                return mark.end()
        return len(self.text)

    def string(self, at):
        """Where the string or character at `at` ends, or None if there
        isn't one there."""
        text, language = self.text, self.language
        before = text[at - 1] if at else " "
        in_word = before.isalnum() or before == "_"
        char = text[at]
        if language == "rust":
            raw = None if in_word else re.compile(r'[bc]?r(#*)"').match(text, at)
            if raw:
                return self.until(raw.end(), '"' + raw.group(1), raw=True)
            if char == "'":
                # A character, not a lifetime ('a).
                literal = re.compile(r"'(?:\\(?:u\{[^}]*\}|x..|.)|[^\\'])'").match(text, at)
                return literal.end() if literal and self.literal(literal) else None
        if language == "swift":
            opening = re.compile(r'(#*)("""|")').match(text, at)
            if opening:
                hashes, quotes = opening.groups()
                inside = "\\" + hashes + "("
                return self.until(opening.end(), quotes + hashes, inside=inside, escape="\\" + hashes)
            return None
        if language == "c" and not in_word:
            raw = re.compile(r'(?:u8|[uUL])?R"([^()\\\s]{0,16})\(').match(text, at)
            if raw:
                return self.until(raw.end(), ")" + raw.group(1) + '"', raw=True)
        if language == "dart" and char == "r" and not in_word and text[at + 1 : at + 2] in ("'", '"'):
            quote = text[at + 1]
            quotes = quote * 3 if text.startswith(quote * 3, at + 1) else quote
            return self.until(at + 1 + len(quotes), quotes, raw=True)
        if char == "'" and language in ("kotlin", "java", "c"):
            # Not a C++ number's separator (1'000).
            if in_word and language == "c":
                return None
            literal = re.compile(r"'(?:\\.[^'\n]*|[^\\'\n])'").match(text, at)
            return literal.end() if literal and self.literal(literal) else None
        if char == '"' or (char == "'" and language == "dart"):
            triple = language in ("kotlin", "java", "dart") and text.startswith(char * 3, at)
            quotes = char * 3 if triple else char
            inside = "${" if language in ("kotlin", "dart") else None
            raw = triple and language == "kotlin"
            return self.until(at + len(quotes), quotes, inside=inside, raw=raw)
        return None

    def literal(self, match):
        self.blank(match.start() + 1, match.end() - 1, False)
        return True

    def until(self, at, closing, inside=None, raw=False, escape="\\"):
        """Blanks a string from `at` to its `closing`, reading the code
        `inside` it, and answers where it ends."""
        text, end = self.text, len(self.text)
        # Only a string of one line ends with the line when nothing closes it:
        # otherwise one the reader gets wrong would hide the rest of the file.
        lines = raw or len(closing.strip("#")) == 3 or self.language == "rust"
        while at < end:
            if inside and text.startswith(inside, at):
                stop = self.code(at + len(inside), ")" if inside.endswith("(") else "}")
                at = stop + 1
                continue
            if not raw and text.startswith(escape, at):
                self.blank(at, at + len(escape) + 1, False)
                at += len(escape) + 1
                continue
            if text.startswith(closing, at):
                return at + len(closing)
            if text[at] == "\n" and not lines:
                return at
            self.blank(at, at + 1, False)
            at += 1
        return end


def matching(code, at, opener, closer):
    """Where the bracket that closes the one at `at` is."""
    depth = 0
    for here in range(at, len(code)):
        if code[here] == opener:
            depth += 1
        elif code[here] == closer:
            depth -= 1
            if depth == 0:
                return here
    return len(code)


# Rust ------------------------------------------------------------------------

# Crates that reach the network, or carry what does, by the name on
# crates.io.
CRATES = set(
    """
    actix-http actix-web async-http-client async-native-tls async-net async-std
    async-tungstenite attohttpc awc axum boring boring-sys curl curl-sys
    dns-lookup ehttp embedded-nal fantoccini ftp git2 gloo-net h2 h3 h3-quinn
    hickory-client hickory-proto hickory-resolver http-client http-req httparse
    hyper hyper-native-tls hyper-openssl hyper-rustls hyper-tls hyper-util
    isahc lettre libp2p mdns-sd minreq mio native-tls net2 nng openssl
    openssl-sys oxhttp paho-mqtt poem postgres quiche quinn quinn-proto
    quinn-udp rama redis reqwest reqwest-eventsource reqwest-middleware rocket
    rouille rumqttc russh rustls rustls-native-certs rustls-platform-verifier
    rustls-tokio-stream s2n-quic s2n-tls salvo schannel self_update sentry
    smol smoltcp socket2 socks ssh2 suppaftp surf tcp-stream thrussh tide
    tiny_http tiny-http tokio tokio-native-tls tokio-openssl tokio-postgres
    tokio-rustls tokio-socks tokio-tungstenite tonic tower-http trust-dns-client
    trust-dns-resolver tungstenite ureq ureq-proto warp webbrowser websocket
    wreq ws xitca-web zeromq zmq
    """.split()
)
CRATE_NAMES = {name.replace("-", "_") for name in CRATES}

# The standard library's types that open a connection or look a name up,
# wherever they come from (tokio has its own of each).
SOCKET_TYPES = {"TcpStream", "TcpListener", "UdpSocket", "ToSocketAddrs"}

# C's calls on sockets and to look names up, and the one that makes any call.
SOCKET_CALLS = set(
    """
    socket socketpair connect connectx bind listen accept accept4 shutdown
    send sendto sendmsg sendmmsg recv recvfrom recvmsg recvmmsg getsockopt
    setsockopt getsockname getpeername getaddrinfo getaddrinfo_a getnameinfo
    gethostbyname gethostbyname2 gethostbyname_r gethostbyaddr res_query
    res_search res_init syscall
    """.split()
)
# Of those, the ones whose names nothing else has, for other languages.
PLAIN_CALLS = {
    "socket",
    "socketpair",
    "sendto",
    "recvfrom",
    "getaddrinfo",
    "getnameinfo",
    "gethostbyname",
    "gethostbyname2",
    "gethostbyaddr",
    "res_query",
    "res_search",
}

WORD = r"(?:r#)?[A-Za-z_]\w*"
PATH = re.compile(rf"(?<![\w.]){WORD}(?:\s*::\s*{WORD})*(?:\s*::\s*\*)?")
USE = re.compile(r"\b(?:use\s+|extern\s+crate\s+)([^;]*);")


def local(call, arguments):
    """Whether a call is only ever on this computer, by what it's given."""
    if call in ("socket", "socketpair"):
        return re.match(r"\s*(?:\w+\s*(?:::|\.)\s*)*(?:AF|PF)_(?:UNIX|LOCAL)\s*,", arguments)
    if call == "getsockopt":
        return re.search(r"\b(?:SO_PEERCRED|LOCAL_PEERPID|LOCAL_PEERCRED)\b", arguments)
    return None


def arguments(code, at):
    """What's between the brackets of a call whose name ends at `at`."""
    opening = re.compile(r"\s*\(").match(code, at)
    if not opening:
        return ""
    return code[opening.end() : matching(code, opening.end() - 1, "(", ")")]


def use_paths(tree, start=0, before=()):
    """Each path in a use declaration, and where its last word is:
    `std::{io, net::{self, TcpStream}}` has three."""
    piece, pieces, depth = 0, [], 0
    for at, char in enumerate(tree):
        depth += {"{": 1, "}": -1}.get(char, 0)
        if char == "," and depth == 0:
            pieces.append((piece, tree[piece:at]))
            piece = at + 1
    pieces.append((piece, tree[piece:]))
    for offset, text in pieces:
        brace = text.find("{")
        words = [w for w in re.finditer(rf"{WORD}|\*", text[: brace if brace >= 0 else len(text)])]
        names = [w.group().removeprefix("r#") for w in words]
        if "as" in names:
            names = names[: names.index("as")]
        if brace >= 0:
            closing = matching(text, brace, "{", "}")
            yield from use_paths(
                text[brace + 1 : closing], start + offset + brace + 1, (*before, *names)
            )
        elif names:
            if names[-1] == "self" and (before or names[:-1]):
                names = names[:-1]
            last = words[max(len(names) - 1, 0)]
            yield (*before, *names), start + offset + last.start()


def rust_name(path, imported):
    """What a path uses that can reach the network, or None."""
    path = list(path)
    if path[0] in ("std", "core") and path[1:2] == ["net"]:
        return "std::" + "::".join(path[1:3])
    if path[0] in CRATE_NAMES and (imported or len(path) > 1):
        return path[0]
    for word in path:
        if word in SOCKET_TYPES:
            return "std::net::" + word
    if path[0] == "nix" and path[1:3] == ["sys", "socket"]:
        return "nix::sys::socket"
    if path[0] in ("rustix", "embassy") and path[1:2] == ["net"]:
        return path[0] + "::net"
    if path[0] == "security_framework" and "secure_transport" in path:
        return "security_framework::secure_transport"
    if path[0] in ("windows", "windows_sys"):
        for at, word in enumerate(path):
            if word in ("Networking", "Web"):
                return "::".join(path[: at + 2])
    if path[0] == "winapi":
        for word in path:
            if word in ("winsock2", "ws2tcpip", "winhttp", "wininet", "urlmon"):
                return "winapi::" + word
    # As itself, or through a crate that has it (nix::libc).
    if "libc" in path:
        call = path[path.index("libc") + 1 :][:1]
        if call == ["*"] or set(call) & SOCKET_CALLS:
            return "libc::" + call[0]
    return None


def rust(code, _):
    """Yields each use in Rust code: its name, and where it is."""
    uses = []
    for use in USE.finditer(code):
        uses.append((use.start(), use.end()))
        for path, at in use_paths(use.group(1), use.start(1)):
            name = rust_name(path, True)
            if name:
                yield name, at
    for path in PATH.finditer(code):
        if any(start <= path.start() < end for start, end in uses):
            continue
        words = [w.removeprefix("r#") for w in re.split(r"\s*::\s*", path.group())]
        name = rust_name(words, False)
        if name and name.startswith("libc::") and local(words[-1], arguments(code, path.end())):
            continue
        if name:
            yield name, path.start()
    for call in re.finditer(r"\.\s*to_socket_addrs\b", code):
        yield "std::net::ToSocketAddrs", call.start()
    for pipe in re.finditer(r"\bCreateNamedPipe[AW]?\s*(?=\()", code):
        if "PIPE_REJECT_REMOTE_CLIENTS" not in arguments(code, pipe.end()):
            yield "CreateNamedPipe without PIPE_REJECT_REMOTE_CLIENTS", pipe.start()
    # C functions the code declares for itself.
    for block in re.finditer(r'\bextern\s*(?:"[^"]*"\s*)?\{', code):
        end = matching(code, block.end() - 1, "{", "}")
        for function in re.compile(r"\bfn\s+(\w+)").finditer(code, block.end(), end):
            if function.group(1) in SOCKET_CALLS:
                yield "extern " + function.group(1), function.start()


TEST_ONLY = re.compile(r"#\s*\[\s*cfg\s*\(\s*(?:test|all\s*\(\s*test\b[^]]*\))\s*\)\s*\]")
ITEM = re.compile(
    r"""\s*(?:pub\s*(?:\([^)]*\)\s*)?)?
    (?:(?:unsafe|async|const|default)\s+|extern\s*"[^"]*"\s*)*
    (?:fn|mod|use|struct|enum|union|trait|impl|type|static|const)\b""",
    re.VERBOSE,
)


def rust_tests(code):
    """The items only tests have (under #[cfg(test)]), as where each starts
    and ends, and the names of those that are modules in their own files. A
    field or a statement under it isn't an item, so it counts as the rest of
    the code does."""
    spans, modules = [], []
    for found in TEST_ONLY.finditer(code):
        at = found.end()
        # Its other attributes.
        while attribute := re.compile(r"\s*#\s*\[").match(code, at):
            at = matching(code, attribute.end() - 1, "[", "]") + 1
        if not ITEM.match(code, at):
            continue
        module = re.compile(r"\s*(?:pub\s*(?:\([^)]*\)\s*)?)?mod\s+(\w+)\s*;").match(code, at)
        if module:
            modules.append(module.group(1))
            continue
        # To the end of its braces, or its semicolon if that's first.
        while at < len(code) and code[at] not in ";{":
            if code[at] in "([":
                at = matching(code, at, code[at], {"(": ")", "[": "]"}[code[at]])
            at += 1
        end = matching(code, at, "{", "}") if code[at : at + 1] == "{" else at
        spans.append((found.start(), end))
    return spans, modules


# The other languages ----------------------------------------------------------


def patterns(*pairs):
    return [(re.compile(pattern, re.MULTILINE), name) for pattern, name in pairs]


def matched(code, table):
    for pattern, name in table:
        for found in pattern.finditer(code):
            yield found.expand(name) if "\\" in name else name, found.start()


def c_calls(code):
    """C's calls on sockets, in Swift and C: not a method, or one that's
    declared, of the same name."""
    for call in re.finditer(r"(?<![\w.>])([a-z_]\w*)\s*(?=\()", code):
        name = call.group(1)
        declared = re.search(r"\bfunc\s+$", code[: call.start()][-12:])
        if name in PLAIN_CALLS and not declared and not local(name, arguments(code, call.end())):
            yield name, call.start()


# Apple's, in Swift and Objective-C.
APPLE = patterns(
    (r"\b(?:NS)?URLSession\w*", "URLSession"),
    (r"\bNSURLConnection\w*", "NSURLConnection"),
    (r"\bNSURLDownload\b", "NSURLDownload"),
    (r"\b(NW(?:Connection|Listener|Browser|Endpoint|Parameters|PathMonitor)\w*)", r"\1"),
    (r"\bnw_(?:connection|listener|browser)_\w+", "Network"),
    (r"\bCFNetwork\w*", "CFNetwork"),
    (r"\bCF(?:HTTP|Host|FTP|Socket|NetService)[A-Z]?\w*", "CFNetwork"),
    (r"\bCFStreamCreatePairWith\w+", "CFNetwork"),
    (r"\bgetStreamsToHost\b", "Stream.getStreamsToHost"),
    (r"\b(?:NS)?NetService\w*", "NetService"),
    (r"\bMC(?:Session|NearbyService)\w*", "MultipeerConnectivity"),
    (r"\bWKWebView\w*", "WKWebView"),
    (r"\bSFSafariViewController\b", "SFSafariViewController"),
    (r"\bASWebAuthenticationSession\b", "ASWebAuthenticationSession"),
    (r"\bAsyncImage\b", "AsyncImage"),
)

SWIFT = APPLE + patterns(
    (
        r"^[ \t]*(?:@\w+(?:\([^)]*\))?[ \t]+)*(?:(?:public|internal|private|package)[ \t]+)?import[ \t]+"
        r"(?:(?:struct|class|enum|protocol|func|var|let|typealias)[ \t]+)?"
        r"(Network|CFNetwork|NetworkExtension|WebKit|MultipeerConnectivity)\b",
        r"import \1",
    ),
    # One made from what's at a URL: a file or the web. Not
    # append(contentsOf:), nor a String(contentsOfFile:).
    (r"\b([A-Z]\w*)(?:\s*\.\s*init)?\s*\(\s*contentsOf\s*:", r"\1(contentsOf:)"),
)

# What can't connect to anything in java.net, and what's found by its own
# name below.
JAVA_SAFE = (
    r"(?!(?:URI|URISyntaxException|URLEncoder|URLDecoder|IDN|(?:Http)?URLConnection"
    r"|(?:Server|Datagram|Multicast)?Socket|InetAddress|InetSocketAddress)\b)"
)

JVM = patterns(
    (rf"\bjava\s*\.\s*net\s*\.\s*{JAVA_SAFE}(\w+|\*)", r"java.net.\1"),
    (r"\bjavax\s*\.\s*net\b", "javax.net"),
    (r"\bandroid\s*\.\s*net\s*\.\s*(http|ssl|wifi|nsd)\b", r"android.net.\1"),
    (r"\b(Https?URLConnection|URLConnection)\b", r"\1"),
    (r"\b(openConnection|openStream)\b", r"\1"),
    (
        r"\b((?:Server|Datagram|Multicast|SSL|SSLServer)?Socket(?:Factory)?"
        r"|(?:Asynchronous)?(?:Server)?SocketChannel|AsynchronousServerSocketChannel"
        r"|DatagramChannel|InetAddress|InetSocketAddress)\b",
        r"\1",
    ),
    (r"\bokhttp3?\b|\bOkHttp\w*", "okhttp"),
    (r"\bretrofit2?\b|\bRetrofit\b", "retrofit"),
    (r"\bio\s*\.\s*ktor\b", "ktor"),
    (r"\bcom\s*\.\s*android\s*\.\s*volley\b", "volley"),
    (r"\borg\s*\.\s*chromium\s*\.\s*net\b", "cronet"),
    (r"\borg\s*\.\s*apache\s*\.\s*http\b", "org.apache.http"),
    (r"\borg\s*\.\s*unifiedpush\b", "org.unifiedpush"),
    (r"\bcom\s*\.\s*google\s*\.\s*(firebase|android\s*\.\s*gms)\b", "com.google services"),
    (r"\bandroid\s*\.\s*webkit\b", "android.webkit"),
    (r"\bWebView\b", "WebView"),
    (r"\bCustomTabsIntent\b", "CustomTabsIntent"),
    (r"\bDownloadManager\b", "DownloadManager"),
)

DART = patterns(
    (
        r"\b(HttpClient|HttpServer|Socket|RawSocket|SecureSocket|RawSecureSocket|ServerSocket"
        r"|RawServerSocket|SecureServerSocket|RawSecureServerSocket|RawDatagramSocket"
        r"|RawSynchronousSocket|WebSocket|WebSocketTransformer|NetworkInterface"
        r"|NetworkImage|NetworkAssetBundle)\b",
        r"\1",
    ),
    (r"\bInternetAddress\s*\.\s*(?:lookup|tryLookup)\b", "InternetAddress.lookup"),
    (r"\bImage\s*\.\s*network\b", "Image.network"),
    (r"\bFadeInImage\s*\.\s*(assetNetwork|memoryNetwork)\b", r"FadeInImage.\1"),
    (r"\bDio\b", "dio"),
    (r"\bspawnUri\b", "Isolate.spawnUri"),
)

DART_PACKAGES = set(
    """
    http dio web_socket_channel web_socket http_parser chopper retrofit
    graphql graphql_flutter grpc webview_flutter flutter_inappwebview
    flutter_webview_plugin desktop_webview_window cached_network_image
    google_fonts connectivity_plus url_launcher firebase_core
    firebase_messaging sentry sentry_flutter cronet_http cupertino_http
    socket_io_client mqtt_client flutter_downloader background_downloader
    """.split()
)
DART_IMPORT = re.compile(
    r"""^[ \t]*(?:import|export)\s+r?['"](?:package:(\w+)/|(dart:(?:html|js_interop|js|web_\w+)))""",
    re.MULTILINE,
)

C = APPLE + patterns(
    (r"\bWSA(?:Startup|Socket|Connect)\w*", "WinSock"),
    (r"\bGetAddrInfo\w*", "WinSock"),
    (r"\bWinHttp\w+", "WinHTTP"),
    (r"\bInternet(?:Open|Connect|ReadFile)\w*|\bHttp(?:Open|Send)Request\w*", "WinINet"),
    (r"\bURL(?:Download|Open)\w*(?:File|Stream)\w*", "URLDownloadToFile"),
    (r"\bIWebView2\w*|\bICoreWebView2\w*", "WebView2"),
    (r"\bcurl_\w+", "libcurl"),
    (r"\bsoup_\w+", "libsoup"),
    (r"\bwebkit_web_view_\w+", "WebKitGTK"),
    (r"\bg_(?:socket|tcp|udp|resolver|network|proxy)_\w+", "GIO's network"),
)
C_INCLUDE = re.compile(
    r"""^[ \t]*\#[ \t]*(?:include|import)[ \t]*[<"]
    (winsock2?\.h|ws2\w*\.h|winhttp\.h|wininet\.h|urlmon\.h|sys/socket\.h|netdb\.h
    |netinet/\w+\.h|arpa/inet\.h|curl/[\w.]+|libsoup/[\w.]+|Network/[\w.]+
    |CFNetwork/[\w.]+|WebKit/[\w.]+|webkit2?/[\w.]+)""",
    re.MULTILINE | re.VERBOSE,
)


def swift(code, _):
    yield from matched(code, SWIFT)
    yield from c_calls(code)


def jvm(code, _):
    yield from matched(code, JVM)


def dart(code, without_comments):
    yield from matched(code, DART)
    for found in DART_IMPORT.finditer(without_comments):
        package, library = found.groups()
        if library or package in DART_PACKAGES:
            yield library or "package:" + package, found.start()


def c(code, without_comments):
    yield from matched(code, C)
    yield from c_calls(code)
    for found in C_INCLUDE.finditer(without_comments):
        yield "include " + found.group(1), found.start()


FINDERS = {"rust": rust, "swift": swift, "kotlin": jvm, "java": jvm, "dart": dart, "c": c}


# Dependencies -----------------------------------------------------------------


def cargo(text):
    """A Cargo.toml's direct dependencies that reach the network, and the
    parts of Windows' API for it that it turns on."""

    def tables(manifest):
        for kind in ("dependency", "dev-dependency", "build-dependency"):
            yield kind, manifest.get(kind.replace("dependency", "dependencies"), {})

    def line_of(name):
        word = re.compile(rf"(?<![\w-]){re.escape(name)}(?![\w-])")
        for number, line in enumerate(text.splitlines(), 1):
            if word.search(line.split("#")[0]):
                return number
        return 1

    manifest = tomllib.loads(text)
    everywhere = list(tables(manifest))
    everywhere += tables(manifest.get("workspace", {}))
    for target in manifest.get("target", {}).values():
        everywhere += tables(target)
    for kind, dependencies in everywhere:
        for name, details in dependencies.items():
            details = details if isinstance(details, dict) else {}
            # The crate it is, whatever this crate calls it.
            name = details.get("package", name)
            line = line_of(name)
            if name.replace("-", "_") in CRATE_NAMES:
                yield f"{kind} {name}", line
            if name in ("windows", "windows-sys"):
                for feature in details.get("features", []):
                    if re.search(r"(?:^|_)(?:Networking|Web)(?:_|$)", feature):
                        yield f"{name} feature {feature}", line
            if name in ("nix", "rustix"):
                for feature in {"socket", "net"} & set(details.get("features", [])):
                    yield f"{name} feature {feature}", line


def pubspec(text):
    """A pubspec.yaml's direct dependencies that reach the network."""
    kind = None
    for number, line in enumerate(text.splitlines(), 1):
        section = re.match(r"([\w-]+):", line)
        if section:
            kind = section.group(1)
        package = re.match(r"  (\w+):", line)
        if package and package.group(1) in DART_PACKAGES and kind and "depend" in kind:
            yield f"dependency {package.group(1)}", number


GRADLE_LIBRARIES = re.compile(
    r"""["']((?:com\.squareup\.(?:okhttp3?|retrofit2?)|io\.ktor|com\.android\.volley
    |org\.chromium\.net|com\.google\.android\.gms|com\.google\.firebase|org\.unifiedpush[\w.]*
    |org\.apache\.http\w*|androidx\.browser|androidx\.webkit|com\.google\.net\.cronet
    |io\.coil-kt[\w.]*|com\.github\.bumptech\.glide|com\.squareup\.picasso|io\.socket
    |org\.java-websocket|org\.rustls)(?::[\w.-]+))""",
    re.VERBOSE,
)


def gradle(without_comments):
    """A Gradle file's direct dependencies that reach the network."""
    for found in GRADLE_LIBRARIES.finditer(without_comments):
        yield "dependency " + found.group(1), without_comments.count("\n", 0, found.start()) + 1


# Everything together ------------------------------------------------------------


def uses(path, text, tests=False):
    """Everything in a file that can reach the network, as each one's name
    and line. `tests`: the file is a Rust module only tests have."""
    name = os.path.basename(path)
    if name == "Cargo.toml":
        return sorted(set(cargo(text)), key=lambda use: (use[1], use[0]))
    if name == "pubspec.yaml":
        return list(pubspec(text))
    language = LANGUAGES.get(os.path.splitext(name)[1])
    if name.endswith((".gradle", ".gradle.kts")):
        read = Reader(text, "kotlin")
        found = list(gradle("".join(read.without_comments)))
    else:
        found = []
    if not language:
        return found
    read = Reader(text, language)
    code = "".join(read.out)
    spans = rust_tests(code)[0] if language == "rust" else []
    for use, at in FINDERS[language](code, "".join(read.without_comments)):
        if tests or any(start <= at <= end for start, end in spans):
            use += " (tests)"
        found.append((use, code.count("\n", 0, at) + 1))
    return sorted(set(found), key=lambda use: (use[1], use[0]))


def test_modules(path, text):
    """The files of a Rust file's modules that only tests have."""
    folder, name = os.path.split(path)
    stem = name.removesuffix(".rs")
    if stem not in ("mod", "lib", "main"):
        folder = f"{folder}/{stem}" if folder else stem
    _, modules = rust_tests("".join(Reader(text, "rust").out))
    for module in modules:
        yield f"{folder}/{module}.rs"
        yield f"{folder}/{module}/mod.rs"


def wanted(path):
    name = os.path.basename(path)
    return (
        name in ("Cargo.toml", "pubspec.yaml")
        or name.endswith(".gradle")
        or os.path.splitext(name)[1] in LANGUAGES
    )


def read_all(root):
    """Every file it reads, with its text."""
    listed = subprocess.run(
        ["git", "-C", root, "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        check=True,
        capture_output=True,
    ).stdout.decode("utf-8")
    files = {}
    for path in sorted(set(listed.split("\0"))):
        full = os.path.join(root, path)
        if path and wanted(path) and os.path.isfile(full):
            with open(full, encoding="utf-8", errors="replace", newline="") as file:
                files[path] = file.read().replace("\r\n", "\n")
    return files


def find(files):
    """What each file uses: its names, each with the lines it's on."""
    only_tests = set()
    for path, text in files.items():
        if path.endswith(".rs"):
            only_tests.update(test_modules(path, text))
    found = {}
    for path, text in files.items():
        for use, line in uses(path, text, path in only_tests):
            found.setdefault(path, {}).setdefault(use, []).append(line)
    return found


def check(found, allowed):
    """What's wrong, as sentences."""
    problems = []
    for path, entry in allowed.items():
        names = entry.get("uses") if isinstance(entry, dict) else None
        why = entry.get("why") if isinstance(entry, dict) else None
        if not (
            isinstance(entry, dict)
            and set(entry) == {"uses", "why"}
            and isinstance(names, list)
            and names
            and all(isinstance(name, str) for name in names)
            and len(names) == len(set(names))
            and isinstance(why, str)
            and why.strip()
        ):
            problems.append(
                f'{LIST}: "{path}" needs uses (a list of names, each once) and why, and nothing else'
            )
            continue
        for name in names:
            if name not in found.get(path, {}):
                problems.append(
                    f'{LIST}: "{path}" may use "{name}", but doesn\'t anymore. Take it off the list.'
                )
    for path, names in found.items():
        entry = allowed.get(path)
        may = entry.get("uses") if isinstance(entry, dict) else None
        for name, lines in names.items():
            if not isinstance(may, list) or name not in may:
                problems.append(
                    f'{path}:{lines[0]}: "{name}" can reach the network, and {LIST} doesn\'t say'
                    " this file may use it."
                )
    return problems


def main(arguments):
    show = "--found" in arguments
    rest = [a for a in arguments if a != "--found"]
    root = rest[0] if rest else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
    files = read_all(root)
    found = find(files)
    if show:
        for path, names in found.items():
            for name, lines in names.items():
                print(f"{path}\t{name}\t{','.join(map(str, lines))}")
        return 0
    with open(os.path.join(root, LIST), "rb") as file:
        allowed = tomllib.load(file)
    problems = check(found, allowed)
    if problems:
        print("\n".join(problems), file=sys.stderr)
        print(
            f"\nTo add a request, or anything else that uses the network, see {DOCS}. In the core,"
            " it goes through src/net.rs with a purpose of its own. A request that isn't needed"
            " doesn't go on the list.",
            file=sys.stderr,
        )
        return 1
    if not files:
        print("There's nothing here to read.", file=sys.stderr)
        return 1
    print(
        f"Only what's on the list can use the network: {sum(map(len, found.values()))} uses in"
        f" {len(found)} of {len(files)} files."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
