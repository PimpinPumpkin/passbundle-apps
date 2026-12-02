#!/usr/bin/env python3
"""check-network.py's own tests: each thing it looks for, planted on its own
in each language; what isn't the network; and the list, in a repository of
its own made for the test, and this one as it is.

  python3 tools/check-network-test.py
"""

import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "check-network.py")
spec = importlib.util.spec_from_file_location("check_network", SCRIPT)
check_network = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check_network)


def names(path, text):
    return {name for name, _ in check_network.uses(path, text)}


# Each planted on its own, with the name it's found by.
PLANTED = {
    "core/src/planted.rs": [
        ("fn f() { ureq::get(\"http://x\"); }", "ureq"),
        ("fn f() { let _ = ::ureq::agent(); }", "ureq"),
        ("use ureq as web;", "ureq"),
        ("use {std::io, ureq::Agent};", "ureq"),
        ("extern crate ureq;", "ureq"),
        ("extern crate ureq as web;", "ureq"),
        ("use std::net;", "std::net"),
        ("use std::net::*;", "std::net::*"),
        ("use std::net as n;", "std::net"),
        ("use std::{io, net};", "std::net"),
        ("use std::{io, net::{self, IpAddr}};", "std::net"),
        ("use std::{io, net::{self, IpAddr}};", "std::net::IpAddr"),
        ("fn f() { std :: net :: lookup_host(\"x\"); }", "std::net::lookup_host"),
        ("fn f() { std::net::TcpStream::connect(\"x:1\"); }", "std::net::TcpStream"),
        ("use std::net::{\n    Ipv4Addr,\n    TcpStream,\n};", "std::net::TcpStream"),
        ("fn f(s: TcpStream) {}", "std::net::TcpStream"),
        ("fn f() { TcpListener::bind(\"x:1\"); }", "std::net::TcpListener"),
        ("fn f() { UdpSocket::bind(\"x:1\"); }", "std::net::UdpSocket"),
        ("fn f(to: impl ToSocketAddrs) {}", "std::net::ToSocketAddrs"),
        ("fn f() { \"x:1\".to_socket_addrs(); }", "std::net::ToSocketAddrs"),
        ("fn f() { r#ureq::get(\"x\"); }", "ureq"),
        ("use socket2::Socket;", "socket2"),
        ("use tokio::net::TcpStream;", "tokio"),
        ("async fn f() { tokio::net::lookup_host(\"x\").await; }", "tokio"),
        ("fn f() { reqwest::blocking::get(\"x\"); }", "reqwest"),
        ("use hyper::Client;", "hyper"),
        ("use native_tls::TlsConnector;", "native_tls"),
        ("use rustls::ClientConfig;", "rustls"),
        ("fn f() { unsafe { libc::socket(libc::AF_INET, 1, 0) }; }", "libc::socket"),
        ("fn f() { unsafe { libc::socket(family, 1, 0) }; }", "libc::socket"),
        ("fn f() { unsafe { libc::connect(fd, address, length) }; }", "libc::connect"),
        ("fn f() { unsafe { libc::sendto(fd, b, n, 0, to, l) }; }", "libc::sendto"),
        ("fn f() { unsafe { libc::getaddrinfo(n, s, h, r) }; }", "libc::getaddrinfo"),
        ("fn f() { unsafe { libc::gethostbyname(n) }; }", "libc::gethostbyname"),
        ("fn f() { unsafe { libc::bind(fd, address, length) }; }", "libc::bind"),
        ("fn f() { unsafe { nix::libc::connect(fd, a, l) }; }", "libc::connect"),
        ("fn f() { unsafe { libc::syscall(41, 2, 1, 0) }; }", "libc::syscall"),
        (
            "fn f() { unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_TYPE, v, l) }; }",
            "libc::getsockopt",
        ),
        ("use libc::{c_int, socket};", "libc::socket"),
        ("use libc::*;", "libc::*"),
        ('extern "C" {\n    fn close(fd: i32);\n    fn socket(a: i32, b: i32, c: i32) -> i32;\n}', "extern socket"),
        ('unsafe extern "C" { fn getaddrinfo(); }', "extern getaddrinfo"),
        ("use nix::sys::socket::socket;", "nix::sys::socket"),
        ("use winapi::um::winsock2::socket;", "winapi::winsock2"),
        (
            "use windows_sys::Win32::{Foundation::HWND, Networking::WinHttp::WinHttpOpen};",
            "windows_sys::Win32::Networking::WinHttp",
        ),
        ("use windows::Web::Http::HttpClient;", "windows::Web::Http"),
        (
            "fn f() { CreateNamedPipeW(name, PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE, 1, 1, 1, 0, p) }",
            "CreateNamedPipe without PIPE_REJECT_REMOTE_CLIENTS",
        ),
        # After what could confuse the reader: none of it hides what's next.
        ("fn f<'a>(x: &'a str) { let q = '\"'; ureq::get(x); }", "ureq"),
        ("fn f() { let q = b'\"'; let e = '\\''; let u = '\\u{e9}'; ureq::get(q); }", "ureq"),
        ('fn f() { let r = r#"a "quote" here"#; ureq::get(r); }', "ureq"),
        ('fn f() { let s = "a \\" // quote"; ureq::get(s); }', "ureq"),
        ("/* a /* nested */ comment */ fn f() { ureq::get(\"x\"); }", "ureq"),
        # A test item doesn't cover what's after it, or around it.
        ("#[cfg(test)]\nmod tests { fn t() {} }\nfn f() { ureq::get(\"x\"); }", "ureq"),
        ("#[cfg(test)]\nuse a::b;\nfn f() { ureq::get(\"x\"); }", "ureq"),
        ("#[cfg(test)]\nmod tests;\nfn f() { ureq::get(\"x\"); }", "ureq"),
        ("struct S {\n    #[cfg(test)]\n    a: u8,\n    b: TcpStream,\n}", "std::net::TcpStream"),
        ("fn f() {\n    #[cfg(test)]\n    g();\n    ureq::get(\"x\");\n}", "ureq"),
        ("#[cfg(not(test))]\nfn f() { ureq::get(\"x\"); }", "ureq"),
        ("#[cfg(any(test, unix))]\nfn f() { ureq::get(\"x\"); }", "ureq"),
        ("#[cfg(feature = \"test-hooks\")]\nfn f() { ureq::get(\"x\"); }", "ureq"),
        # In tests, it's found as only theirs.
        ("#[cfg(test)]\nmod tests { fn t() { ureq::get(\"x\"); } }", "ureq (tests)"),
        ("#[cfg(all(test, unix))]\n#[allow(x)]\nmod t { use std::net::TcpListener; }", "std::net::TcpListener (tests)"),
    ],
    "app/ios/Planted.swift": [
        ("let task = URLSession.shared.dataTask(with: url)", "URLSession"),
        ("let c = URLSessionConfiguration.ephemeral", "URLSession"),
        ("let c = NWConnection(host: \"x\", port: 1, using: .tcp)", "NWConnection"),
        ("let l = try NWListener(using: .tcp)", "NWListener"),
        ("import Network", "import Network"),
        ("  @_implementationOnly import Network", "import Network"),
        ("import class Network.NWConnection", "import Network"),
        ("import CFNetwork", "import CFNetwork"),
        ("import CFNetwork", "CFNetwork"),
        ("CFHTTPMessageCreateRequest(nil, m, u, v)", "CFNetwork"),
        ("CFStreamCreatePairWithSocketToHost(nil, h, 1, &r, &w)", "CFNetwork"),
        ("NSURLConnection.sendSynchronousRequest(r, returning: &a)", "NSURLConnection"),
        ("let d = try Data(contentsOf: url)", "Data(contentsOf:)"),
        ("let d = try Data.init(contentsOf: url)", "Data(contentsOf:)"),
        ("let d = try Data(\n  contentsOf: url,\n  options: [])", "Data(contentsOf:)"),
        ("let s = try String(contentsOf: url)", "String(contentsOf:)"),
        ("let d = NSData(contentsOf: url)", "NSData(contentsOf:)"),
        ("import WebKit", "import WebKit"),
        ("let view = WKWebView()", "WKWebView"),
        ("let page = SFSafariViewController(url: url)", "SFSafariViewController"),
        ("let s = ASWebAuthenticationSession(url: u, callbackURLScheme: nil) { _ in }", "ASWebAuthenticationSession"),
        ("let fd = socket(AF_INET, SOCK_STREAM, 0)", "socket"),
        ("getaddrinfo(\"x\", nil, nil, &r)", "getaddrinfo"),
        # Code inside a string, and after strings of each kind.
        ('let s = "a \\(URLSession.shared) b"', "URLSession"),
        ('let s = #"a \\(no) \\#(URLSession.shared) b"#', "URLSession"),
        ('let s = """\n  a " quote\n  """; URLSession.shared.x()', "URLSession"),
        ('let s = "a \\" quote"; URLSession.shared.x()', "URLSession"),
        ('let s = "a \\("b \\(c)") d"; URLSession.shared.x()', "URLSession"),
        ('/* a /* nested */ comment */ URLSession.shared.x()', "URLSession"),
    ],
    "app/android/app/src/main/kotlin/Planted.kt": [
        ("val c = URL(address).openConnection() as HttpURLConnection", "HttpURLConnection"),
        ("val c = url.openConnection()", "openConnection"),
        ("val s = url.openStream()", "openStream"),
        ("import java.net.URL", "java.net.URL"),
        ("val s = java.net.URL(address).readText()", "java.net.URL"),
        ("import java.net.*", "java.net.*"),
        ("import java.net.Socket", "Socket"),
        ("val s = java.net.Socket(host, 443)", "Socket"),
        ("import javax.net.ssl.SSLSocketFactory", "javax.net"),
        ("val s = DatagramSocket()", "DatagramSocket"),
        ("val s = ServerSocket(0)", "ServerSocket"),
        ("val s = SocketChannel.open()", "SocketChannel"),
        ("val a = InetAddress.getByName(host)", "InetAddress"),
        ("import okhttp3.OkHttpClient", "okhttp"),
        ("val client = OkHttpClient()", "okhttp"),
        ("val view = WebView(this)", "WebView"),
        ("import android.webkit.WebViewClient", "android.webkit"),
        ("val m = getSystemService(DownloadManager::class.java)", "DownloadManager"),
        ('val s = "a ${URL(x).openStream()} b"', "openStream"),
        ('val s = """a " quote ${url.openStream()} b"""', "openStream"),
        ('val s = """a \\"""; url.openStream()', "openStream"),
        ("val q = '\"'; url.openStream()", "openStream"),
        ("/* a /* nested */ comment */ val s = url.openStream()", "openStream"),
    ],
    "app/android/app/src/main/java/Planted.java": [
        ("HttpsURLConnection c = null;", "HttpsURLConnection"),
        ("Socket s = new Socket(host, 1);", "Socket"),
        ('String q = "\\""; url.openStream();', "openStream"),
    ],
    "app/lib/planted.dart": [
        ("final client = HttpClient();", "HttpClient"),
        ("final make = HttpClient.new;", "HttpClient"),
        ("final s = await Socket.connect('x', 1);", "Socket"),
        ("final s = await RawSocket.connect('x', 1);", "RawSocket"),
        ("final s = await SecureSocket.connect('x', 1);", "SecureSocket"),
        ("final s = await RawDatagramSocket.bind('x', 1);", "RawDatagramSocket"),
        ("final s = await ServerSocket.bind('x', 1);", "ServerSocket"),
        ("final s = await HttpServer.bind('x', 1);", "HttpServer"),
        ("final s = await WebSocket.connect('wss://x');", "WebSocket"),
        ("final a = await InternetAddress.lookup('x');", "InternetAddress.lookup"),
        ("import 'package:http/http.dart' as http;", "package:http"),
        ('import "package:http/http.dart";', "package:http"),
        ("export 'package:http/http.dart';", "package:http"),
        ("import 'package:dio/dio.dart';", "package:dio"),
        ("final d = Dio();", "dio"),
        ("import 'package:google_fonts/google_fonts.dart';", "package:google_fonts"),
        ("import 'dart:html';", "dart:html"),
        ("final i = Image.network('https://x');", "Image.network"),
        ("final i = Image\n    .network('https://x');", "Image.network"),
        ("final i = NetworkImage('https://x');", "NetworkImage"),
        ("final b = NetworkAssetBundle(uri);", "NetworkAssetBundle"),
        ("final i = FadeInImage.memoryNetwork(image: 'x');", "FadeInImage.memoryNetwork"),
        ("Isolate.spawnUri(uri, [], null);", "Isolate.spawnUri"),
        ("final s = 'a ${HttpClient()} b';", "HttpClient"),
        ("final s = \"it's\"; HttpClient();", "HttpClient"),
        ("final s = 'a \\' quote'; HttpClient();", "HttpClient"),
        ("final s = r'a \\'; HttpClient();", "HttpClient"),
        ("final s = '''a ' quote'''; HttpClient();", "HttpClient"),
        ("final s = 'a ${{'b': 'c}'}} d'; HttpClient();", "HttpClient"),
        ("/* a /* nested */ comment */ HttpClient();", "HttpClient"),
    ],
    "app/windows/runner/planted.cpp": [
        ("#include <winsock2.h>", "include winsock2.h"),
        ("#include <winhttp.h>", "include winhttp.h"),
        ("WSAStartup(1, &data);", "WinSock"),
        ("WinHttpOpen(L\"x\", 0, 0, 0, 0);", "WinHTTP"),
        ("URLDownloadToFileW(0, url, file, 0, 0);", "URLDownloadToFile"),
        ("int fd = socket(AF_INET, SOCK_STREAM, 0);", "socket"),
        ("auto s = R\"(a \" quote)\"; socket(AF_INET, 1, 0);", "socket"),
        ("int n = 1'000; socket(AF_INET, 1, 0);", "socket"),
    ],
    "app/linux/runner/planted.cc": [
        ("g_socket_client_connect(c, a, 0, 0);", "GIO's network"),
        ("soup_session_new();", "libsoup"),
        ("curl_easy_init();", "libcurl"),
    ],
    "app/ios/Planted.m": [
        ("[NSURLSession sharedSession];", "URLSession"),
        ("#import <CFNetwork/CFNetwork.h>", "include CFNetwork/CFNetwork.h"),
    ],
    "core/Cargo.toml": [
        ('[dependencies]\nureq = "3"', "dependency ureq"),
        ('[dependencies]\nreqwest = { version = "1" }', "dependency reqwest"),
        ('[dependencies.hyper]\nversion = "1"', "dependency hyper"),
        ('[dependencies]\nweb = { package = "socket2", version = "1" }', "dependency socket2"),
        ('[dev-dependencies]\ntiny_http = "1"', "dev-dependency tiny_http"),
        ('[build-dependencies]\nminreq = "1"', "build-dependency minreq"),
        ('[target."cfg(unix)".dependencies]\nnative-tls = "1"', "dependency native-tls"),
        ("[target.'cfg(unix)'.dev-dependencies]\ntokio = '1'", "dev-dependency tokio"),
        ('[workspace.dependencies]\nrustls = "1"', "dependency rustls"),
        (
            '[dependencies]\nwindows-sys = { version = "1", features = ["Win32_Networking_WinSock"] }',
            "windows-sys feature Win32_Networking_WinSock",
        ),
        (
            '[dependencies]\nwindows = { version = "1", features = ["Web_Http"] }',
            "windows feature Web_Http",
        ),
        ('[dependencies]\nnix = { version = "1", features = ["socket"] }', "nix feature socket"),
    ],
    "app/pubspec.yaml": [
        ("dependencies:\n  ffi: 2.2.0\n  http: ^1.0.0\n", "dependency http"),
        ("dev_dependencies:\n  dio:\n    git: x\n", "dependency dio"),
    ],
    "app/android/app/build.gradle.kts": [
        (
            'dependencies { implementation("com.squareup.okhttp3:okhttp:4.12.0") }',
            "dependency com.squareup.okhttp3:okhttp",
        ),
        (
            'dependencies { api("com.google.firebase:firebase-messaging:1") }',
            "dependency com.google.firebase:firebase-messaging",
        ),
    ],
}

# Nothing that can reach the network.
NOTHING = {
    "ipc/src/planted.rs": [
        "use std::os::unix::net::{UnixListener, UnixStream};",
        "use std::{io, os::unix::{fs::PermissionsExt, net::{UnixListener, UnixStream}}};",
        "fn f() { std::os::unix::net::UnixStream::connect(path); }",
        "fn f() { unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) }; }",
        "fn f() { unsafe { libc::socketpair(\n    libc::AF_UNIX,\n    libc::SOCK_STREAM, 0, p) }; }",
        "fn f() { unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, c, l) }; }",
        "fn f() { unsafe { libc::getsockopt(fd, libc::SOL_LOCAL, libc::LOCAL_PEERPID, p, l) }; }",
        "fn f() { unsafe { libc::getpid() }; }",
        "fn f() { CreateNamedPipeW(n, A, PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS, 1, 1) }",
        "use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW};",
        "fn connect(path: &Path) {} fn f() { connect(path); self.socket.accept(); }",
        "// ureq::get(x)",
        "/// `std::net::TcpStream`\nfn f() {}",
        "/* ureq::get(x) /* ureq::get(x) */ ureq::get(x) */",
        'const A: &str = "ureq::get(x) TcpStream";',
        'const A: &str = r#"a " ureq::get(x)"#;',
        'const A: &[u8] = b"ureq::get(x) \\" TcpStream";',
        'const A: &str = "a\nTcpStream\nb";',
        "let curl = 1; let hyper = curl; mod warp {}",
        "fn f() { crate::net::updates(false, 1); net::Error::Timeout(x); }",
        'extern "C" fn each(a: i32) {} extern "C" { fn close(fd: i32); }',
    ],
    "app/ios/Planted.swift": [
        "// URLSession.shared",
        'let s = "URLSession.shared"',
        'let s = """\n  URLSession.shared\n  """',
        'let s = #"URLSession \\(WKWebView)"#',
        "all.append(contentsOf: more)",
        "try handle.write(contentsOf: data)",
        "let s = try String(contentsOfFile: path)",
        "let names = try files.contentsOfDirectory(atPath: path)",
        "let fd = socket(AF_UNIX, SOCK_STREAM, 0)",
        "func socket(_ path: String) {}; self.socket(path)",
        "import Foundation",
        "import NetworkingOfOurOwn",
    ],
    "app/android/app/src/main/kotlin/Planted.kt": [
        "import java.net.URI\nimport java.net.URLEncoder\nimport java.net.IDN",
        "import android.net.Uri\nimport android.net.LocalSocket",
        "val s = LocalSocket()",
        "// WebView",
        "/** okhttp3 */",
        'val s = "WebView $okhttp"',
        'val s = """DownloadManager " WebView"""',
    ],
    "app/lib/planted.dart": [
        "import 'dart:io';",
        "import 'package:passbundle/core.dart';",
        "import 'package:http_of_our_own/a.dart';",
        "// import 'package:http/http.dart';",
        "/// [HttpClient]",
        "final s = 'HttpClient $socket';",
        "final s = r'${HttpClient()}';",
        'final s = """a " HttpClient""";',
        "final a = InternetAddress.loopbackIPv4;",
        "on SocketException { }",
        "final image = Image.asset('a.png');",
    ],
    "app/linux/runner/planted.cc": [
        "#include <gtk/gtk.h>",
        "// #include <curl/curl.h>",
        'const char* s = "curl_easy_init()";',
        "g_application_run(app, argc, argv); window->socket(1);",
        "int fd = socket(AF_UNIX, SOCK_STREAM, 0);",
    ],
    "core/Cargo.toml": [
        '[package]\nname = "passbundle-core"\ndescription = "ureq"',
        '# ureq = "3"\n[dependencies]\nserde = "1"',
        '[dependencies]\nwindows-sys = { version = "1", features = ["Win32_System_Pipes"] }',
        '[dependencies]\nhttpdate = "1"',
    ],
    "app/pubspec.yaml": ["# http\ndependencies:\n  ffi: 2.2.0\nflutter:\n  http: 1\n"],
    "app/android/app/build.gradle.kts": [
        '// implementation("com.squareup.okhttp3:okhttp:4.12.0")',
        'implementation("androidx.autofill:autofill:1.3.0")',
    ],
    # Not read: only tests and builds have these.
    "tools/planted.sh": ["curl https://example.test"],
}


class Finding(unittest.TestCase):
    def test_each_thing_planted_is_found(self):
        for path, planted in PLANTED.items():
            for text, name in planted:
                with self.subTest(path=path, text=text):
                    self.assertIn(name, names(path, text))
                    if name.endswith(" (tests)"):
                        self.assertNotIn(name.removesuffix(" (tests)"), names(path, text))

    def test_what_isnt_the_network_is_left_alone(self):
        for path, texts in NOTHING.items():
            for text in texts:
                with self.subTest(path=path, text=text):
                    self.assertEqual(names(path, text), set())

    def test_it_says_which_line(self):
        text = "// one\nfn f() {\n    /* three\n    four */ ureq::get(x);\n}\n"
        self.assertEqual(check_network.uses("a.rs", text), [("ureq", 4)])
        text = "use std::{\n    io,\n    net::{\n        TcpStream,\n    },\n};\n"
        self.assertEqual(check_network.uses("a.rs", text), [("std::net::TcpStream", 4)])

    def test_a_module_only_tests_have_is_only_theirs_in_its_own_file(self):
        request = "fn f() { ureq::get(x); }"
        module = "#[cfg(test)]\nmod checks;"
        for parent, child in [
            ("core/src/lib.rs", "core/src/checks.rs"),
            ("core/src/a/mod.rs", "core/src/a/checks.rs"),
            ("core/src/a.rs", "core/src/a/checks.rs"),
            ("core/src/a.rs", "core/src/a/checks/mod.rs"),
        ]:
            with self.subTest(parent=parent, child=child):
                found = check_network.find({parent: module, child: request})
                self.assertEqual(list(found[child]), ["ureq (tests)"])
                found = check_network.find({parent: "mod checks;", child: request})
                self.assertEqual(list(found[child]), ["ureq"])


class TheList(unittest.TestCase):
    """The whole script, on a repository of its own."""

    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        subprocess.run(["git", "init", "-q", self.folder.name], check=True)
        self.write("core/src/net.rs", "use ureq::Agent;\n")
        self.entry = '["core/src/net.rs"]\nuses = ["ureq"]\nwhy = "Because."\n'
        self.write("tools/check-network.toml", self.entry)

    def write(self, path, text):
        full = os.path.join(self.folder.name, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w", encoding="utf-8") as file:
            file.write(text)

    def run_it(self):
        ran = subprocess.run(
            [sys.executable, SCRIPT, self.folder.name], capture_output=True, text=True
        )
        self.assertNotIn("Traceback", ran.stderr)
        return ran.returncode, ran.stdout + ran.stderr

    def fails(self, *said):
        code, output = self.run_it()
        self.assertEqual(code, 1, output)
        for words in said:
            self.assertIn(words, output)

    def test_what_the_list_has_passes(self):
        code, output = self.run_it()
        self.assertEqual(code, 0, output)
        self.assertIn("1 uses in 1 of 1 files", output)

    def test_one_planted_anywhere_in_each_language_fails(self):
        for path, planted in PLANTED.items():
            if os.path.basename(path) in ("Cargo.toml", "pubspec.yaml") or "planted" in path.lower():
                text, name = planted[0]
                with self.subTest(path=path):
                    self.write(path, text)
                    self.fails(f'{path}:', f'"{name}" can reach the network')
                    os.remove(os.path.join(self.folder.name, path))
        self.assertEqual(self.run_it()[0], 0)

    def test_a_listed_file_may_use_only_what_its_entry_says(self):
        self.write("core/src/net.rs", "use ureq::Agent;\nuse std::net::TcpStream;\n")
        self.fails('core/src/net.rs:2: "std::net::TcpStream" can reach the network')

    def test_what_its_tests_may_use_the_rest_of_a_file_may_not(self):
        tests = "#[cfg(test)]\nmod tests { use std::net::TcpListener; }\n"
        self.write("core/src/a.rs", tests)
        self.write(
            "tools/check-network.toml",
            self.entry
            + '["core/src/a.rs"]\nuses = ["std::net::TcpListener (tests)"]\nwhy = "Tests."\n',
        )
        self.assertEqual(self.run_it()[0], 0)
        self.write("core/src/a.rs", "use std::net::TcpListener;\n" + tests)
        self.fails('core/src/a.rs:1: "std::net::TcpListener" can reach the network')

    def test_an_entry_nothing_uses_anymore_fails(self):
        # A name its file doesn't use.
        extra = self.entry.replace('["ureq"]', '["ureq", "std::net::TcpStream"]')
        self.write("tools/check-network.toml", extra)
        self.fails('"core/src/net.rs" may use "std::net::TcpStream", but doesn\'t anymore')
        # A file that uses nothing, and one that's gone.
        self.write("core/src/net.rs", "// ureq\n")
        self.write("tools/check-network.toml", self.entry)
        self.fails('"core/src/net.rs" may use "ureq", but doesn\'t anymore')
        os.remove(os.path.join(self.folder.name, "core/src/net.rs"))
        self.fails('"core/src/net.rs" may use "ureq", but doesn\'t anymore')

    def test_an_entry_says_what_and_why(self):
        for bad in [
            '["core/src/net.rs"]\nuses = ["ureq"]\n',
            '["core/src/net.rs"]\nuses = ["ureq"]\nwhy = " "\n',
            '["core/src/net.rs"]\nuses = []\nwhy = "Because."\n',
            '["core/src/net.rs"]\nuses = "ureq"\nwhy = "Because."\n',
            '["core/src/net.rs"]\nuses = ["ureq", "ureq"]\nwhy = "Because."\n',
            '["core/src/net.rs"]\nuses = ["ureq"]\nwhy = "Because."\nalso = 1\n',
            '"core/src/net.rs" = "ureq"\n',
        ]:
            with self.subTest(bad=bad):
                self.write("tools/check-network.toml", bad)
                self.fails('"core/src/net.rs" needs uses (a list of names, each once) and why')

    def test_what_git_ignores_isnt_read(self):
        self.write(".gitignore", "target/\n")
        self.write("core/target/built.rs", "use ureq::Agent;\n")
        self.assertEqual(self.run_it()[0], 0)

    def test_a_folder_with_nothing_to_read_fails(self):
        self.write("tools/check-network.toml", "")
        os.remove(os.path.join(self.folder.name, "core/src/net.rs"))
        self.fails("nothing here to read")


class ThisRepository(unittest.TestCase):
    def test_it_passes_as_it_is(self):
        ran = subprocess.run([sys.executable, SCRIPT], capture_output=True, text=True)
        self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)

    def test_the_agents_socket_and_pipe_are_read_and_arent_the_network(self):
        path = os.path.join(HERE, "..", "ipc", "src", "lib.rs")
        with open(path, encoding="utf-8") as file:
            text = file.read()
        for used in ("UnixListener::bind", "libc::getsockopt(", "CreateNamedPipeW("):
            self.assertIn(used, text)
        self.assertEqual(names("ipc/src/lib.rs", text), set())
        # The same file, with any of them changed, or a connection added.
        for old, new, name in [
            ("libc::LOCAL_PEERPID", "libc::SO_TYPE", "libc::getsockopt"),
            ("libc::SO_PEERCRED", "libc::SO_TYPE", "libc::getsockopt"),
            (
                "PIPE_REJECT_REMOTE_CLIENTS",
                "PIPE_ACCEPT_REMOTE_CLIENTS",
                "CreateNamedPipe without PIPE_REJECT_REMOTE_CLIENTS",
            ),
            ("UnixStream::connect(", "std::net::TcpStream::connect(", "std::net::TcpStream"),
        ]:
            with self.subTest(new=new):
                self.assertIn(old, text)
                self.assertIn(name, names("ipc/src/lib.rs", text.replace(old, new)))


if __name__ == "__main__":
    unittest.main()
