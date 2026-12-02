// A proxy on this computer between the core and its server (the stand-in,
// stand_in.rs, or a real one, tests/server.rs), that loses the requests or
// the answers a test says, as a dropped connection or a proxy's own error
// does. Plain HTTP, one request to a connection.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lose {
    /// The server does what's asked; the connection drops before its answer.
    Answer,
    /// The same, with a proxy's own 502 in place of the answer.
    AnswerAs502,
    /// The connection drops before the request reaches the server.
    Request,
    /// Nothing: this one goes through, and the next may not.
    Nothing,
}

type ToLose = Arc<Mutex<Vec<(String, Lose)>>>;

pub struct LosingProxy {
    pub url: String,
    to_lose: ToLose,
}

impl LosingProxy {
    /// In front of the server at `url` (`http://host:port`).
    pub fn to(url: &str) -> LosingProxy {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = LosingProxy {
            url: format!("http://{}", listener.local_addr().unwrap()),
            to_lose: ToLose::default(),
        };
        let server = url.strip_prefix("http://").unwrap().to_owned();
        let to_lose = proxy.to_lose.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let (server, to_lose) = (server.clone(), to_lose.clone());
                std::thread::spawn(move || pass_on(client, &server, &to_lose));
            }
        });
        proxy
    }

    /// Loses the next request, or its answer, of those whose path starts so:
    /// one each time it's called, in order.
    pub fn lose(&self, path: &str, what: Lose) {
        self.to_lose.lock().unwrap().push((path.to_owned(), what));
    }

    /// Whether everything a test said to lose was lost.
    pub fn lost_all(&self) -> bool {
        self.to_lose.lock().unwrap().is_empty()
    }
}

fn pass_on(mut client: TcpStream, server: &str, to_lose: &ToLose) -> Option<()> {
    // The request: its head, then as much as it says.
    let mut request = Vec::new();
    let end = loop {
        if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        let mut more = [0; 4096];
        match client.read(&mut more).ok()? {
            0 => return None,
            n => request.extend_from_slice(&more[..n]),
        }
    };
    let head = String::from_utf8(request[..end].to_vec()).ok()?;
    let header = |name: &str| {
        head.lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_owned())
    };
    assert_eq!(header("Transfer-Encoding"), None, "only sized requests");
    let length = header("Content-Length").map_or(0, |v| v.parse().unwrap());
    let here = request.len() - end;
    let mut rest = vec![0; length - here];
    client.read_exact(&mut rest).ok()?;
    request.extend(rest);

    let path = head.split(' ').nth(1)?;
    let lose = {
        let mut to_lose = to_lose.lock().unwrap();
        to_lose
            .iter()
            .position(|(start, _)| path.starts_with(start))
            .map(|at| to_lose.remove(at).1)
    };
    if lose == Some(Lose::Request) {
        return None;
    }
    let mut upstream = TcpStream::connect(server).ok()?;
    upstream.write_all(&closing(&request)?).ok()?;
    let mut answer = Vec::new();
    upstream.read_to_end(&mut answer).ok()?;
    match lose {
        Some(Lose::Answer) => return None,
        Some(Lose::AnswerAs502) => client
            .write_all(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .ok()?,
        _ => client.write_all(&closing(&answer)?).ok()?,
    }
    Some(())
}

/// A request or an answer whose connection closes after it: its other
/// headers as they are.
fn closing(message: &[u8]) -> Option<Vec<u8>> {
    let end = message.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&message[..end]).ok()?;
    let mut lines: Vec<&str> = head
        .split("\r\n")
        .filter(|l| !l.to_lowercase().starts_with("connection:"))
        .collect();
    lines.push("Connection: close");
    let mut out = lines.join("\r\n").into_bytes();
    out.extend_from_slice(&message[end..]);
    Some(out)
}
