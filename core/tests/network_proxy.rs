//! The network recorder (src/net/recorder.rs) with a proxy in the
//! environment, which ureq reads as it makes each client. One test in a
//! program of its own, since the environment is the whole program's.
#![cfg(all(
    feature = "test-hooks",
    not(any(target_os = "android", target_os = "ios"))
))]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

use passbundle_core::net::recorder::{Contact, Mode, Probe, Recorder, Step};
use passbundle_core::net::Purpose;

const VARIABLES: [&str; 8] = [
    "ALL_PROXY",
    "all_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
];

/// A client made with only these set.
fn with(environment: &[(&str, &str)], purpose: Purpose, plain: bool) -> Probe {
    for name in VARIABLES {
        std::env::remove_var(name);
    }
    for (name, value) in environment {
        std::env::set_var(name, value);
    }
    Probe::new(purpose, plain)
}

fn contact(purpose: Purpose, step: Step, host: &str, port: u16, proxy: Option<&str>) -> Contact {
    Contact {
        purpose,
        step,
        host: host.into(),
        port,
        proxy: proxy.map(str::to_owned),
    }
}

fn reached(listener: &TcpListener) -> bool {
    listener.set_nonblocking(true).unwrap();
    let reached = listener.accept().is_ok();
    listener.set_nonblocking(false).unwrap();
    reached
}

#[test]
fn a_proxy_from_the_environment_is_written_down_and_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let here = format!("127.0.0.1:{port}");
    let named = format!("localhost:{port}");

    for purpose in Purpose::ALL {
        // Refused: where the request goes and the proxy it would go
        // through, and neither is looked up or connected to. The proxy's
        // user name and password aren't written down.
        let network = Recorder::start(Mode::Refuse);
        for (variable, proxy, as_written) in [
            (
                "ALL_PROXY",
                "http://proxy.example.test:3128".into(),
                "proxy.example.test:3128",
            ),
            (
                "HTTPS_PROXY",
                "http://proxy.example.test".into(),
                "proxy.example.test:80",
            ),
            (
                "HTTP_PROXY",
                format!("http://ana:secret@{here}"),
                here.as_str(),
            ),
        ] {
            let probe = with(&[(variable, &proxy)], purpose, false);
            assert!(probe.get("https://name.example.test/").is_err());
            assert!(probe.get("https://192.0.2.1/").is_err());
            assert_eq!(
                network.take(),
                [
                    contact(
                        purpose,
                        Step::Connect,
                        "name.example.test",
                        443,
                        Some(as_written)
                    ),
                    contact(purpose, Step::Connect, "192.0.2.1", 443, Some(as_written)),
                ],
                "{variable}"
            );
        }
        assert!(!reached(&listener));

        // Not for an address NO_PROXY has: that's looked up and connected
        // to as with no proxy.
        let proxied = [("ALL_PROXY", "http://proxy.example.test:3128")];
        let without = [proxied[0], ("NO_PROXY", "name.example.test,192.0.2.1")];
        let probe = with(&without, purpose, false);
        assert!(probe.get("https://name.example.test/").is_err());
        assert!(probe.get("https://192.0.2.1/").is_err());
        assert_eq!(
            network.take(),
            [
                contact(purpose, Step::Lookup, "name.example.test", 443, None),
                contact(purpose, Step::Connect, "192.0.2.1", 443, None),
            ]
        );
        drop(network);

        // Let through: then the proxy's own lookup and connection too, and
        // the proxy is asked for the address, whose name isn't looked up.
        // Even for plain HTTP to this computer.
        for (proxy, lookup) in [(&here, false), (&named, true)] {
            let network = Recorder::start(Mode::Record);
            let url = format!("http://{proxy}");
            let probe = with(&[("ALL_PROXY", &url)], purpose, true);
            let client = std::thread::spawn(move || probe.get("http://127.0.0.1:9/"));
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            reader.read_line(&mut line).unwrap();
            assert_eq!(line, "CONNECT 127.0.0.1:9 HTTP/1.1\r\n");
            while reader.read_line(&mut line).unwrap() > 2 {}
            stream
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            assert!(client.join().unwrap().is_err());
            let (host, _) = proxy.split_once(':').unwrap();
            let mut expected = vec![contact(purpose, Step::Connect, "127.0.0.1", 9, Some(proxy))];
            if lookup {
                expected.push(contact(purpose, Step::Lookup, host, port, None));
            }
            expected.push(contact(purpose, Step::Connect, host, port, None));
            assert_eq!(network.contacts(), expected);
        }

        // A connection kept through a proxy: ureq asks neither its resolver
        // nor its connector before it uses one again, so only the check on
        // the connection itself is left. The updater keeps none.
        if purpose != Purpose::Updates {
            let url = format!("http://{here}");
            let probe = with(&[("ALL_PROXY", &url)], purpose, true);
            let proxy = listener.try_clone().unwrap();
            let served = std::thread::spawn(move || {
                let (mut stream, _) = proxy.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut asked = Vec::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return asked;
                    }
                    let mut rest = String::new();
                    while reader.read_line(&mut rest).unwrap() > 2 {}
                    let answer: &[u8] = if line.starts_with("CONNECT ") {
                        b"HTTP/1.1 200 OK\r\n\r\n"
                    } else {
                        b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"
                    };
                    asked.push(line.trim_end().to_owned());
                    stream.write_all(answer).unwrap();
                }
            });
            assert_eq!(probe.get("http://127.0.0.1:9/1"), Ok(200));
            assert_eq!(probe.get("http://127.0.0.1:9/2"), Ok(200));
            let network = Recorder::start(Mode::Refuse);
            assert!(probe.get("http://127.0.0.1:9/3").is_err());
            assert_eq!(
                network.contacts(),
                [contact(purpose, Step::Connect, "127.0.0.1", 9, Some(&here))]
            );
            // The second went on the first's connection, and the third was
            // never sent.
            assert_eq!(
                served.join().unwrap(),
                [
                    "CONNECT 127.0.0.1:9 HTTP/1.1",
                    "GET /1 HTTP/1.1",
                    "GET /2 HTTP/1.1",
                ]
            );
            assert!(!reached(&listener));
        }

        // ureq is built without SOCKS, so a SOCKS proxy is passed over: the
        // request goes straight to its address, and that's what's written
        // down (and refused).
        let socks = TcpListener::bind("127.0.0.1:0").unwrap();
        let socks_url = format!("socks5://{}", socks.local_addr().unwrap());
        let network = Recorder::start(Mode::Refuse);
        let probe = with(&[("ALL_PROXY", &socks_url)], purpose, true);
        assert!(probe.get(&format!("http://{here}/")).is_err());
        assert!(!reached(&listener));
        drop(network);
        let network = Recorder::start(Mode::Record);
        let url = format!("http://{here}/");
        let client = std::thread::spawn(move || probe.get(&url));
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "GET / HTTP/1.1\r\n");
        while reader.read_line(&mut line).unwrap() > 2 {}
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
        assert_eq!(client.join().unwrap(), Ok(200));
        assert_eq!(
            network.contacts(),
            [contact(purpose, Step::Connect, "127.0.0.1", port, None)]
        );
        assert!(!reached(&socks));
        drop(network);
    }
}
