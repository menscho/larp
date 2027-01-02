//! Sockets and the web server of the library against real connections.
#![cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

fn larp(args: &[&str], input: &str) {
    let mut p = Command::new(env!("CARGO_BIN_EXE_larp"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    p.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    assert!(p.wait().unwrap().success());
}

#[test]
fn sockets_connect_and_report_what_is_ready() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("net.exe");
    let src = r#"(import "std/net")
(fn echo ((host (ro u8)) (to (ro u8))) void
  (let door (net_listen host 0))
  (assert (!= door -1))
  (let port (u16 (net_port door)))
  (let a (net_connect to port 3000))
  (assert (!= a -1))
  (assert (== (net_accept a 0) -1))
  (let b (net_accept door 3000))
  (assert (!= b -1))
  (assert (== (net_accept door 20) -1))
  (buf all NetPoll 2)
  (put all 0 (new NetPoll b 256 0))
  (put all 1 (new NetPoll a 272 0))
  (assert (== (net_wait all 0) 1))
  (assert (and (== (get all 0 ready) 0) (== (get all 1 ready) 16)))
  (buf got u8 16)
  (assert (== (net_read b got 0) -2))
  (assert (== (net_read b got 20) -2))
  (assert (net_write_all a "ping" 0))
  (assert (net_finish a))
  (assert (== (net_wait (slice all 0 1) 3000) 1))
  (var n 0)
  (while true
    (let k (net_read b (slice got n (len got)) 3000))
    (assert (>= k 0))
    (if (== k 0) (break))
    (+= n (u64 k)))
  (print "got " (slice got 0 n))
  ; A reader that does not read stops the writer, not the program.
  (buf block u8 262144)
  (var sent 0)
  (while true
    (let k (net_write b block))
    (if (== k -2) (break))
    (assert (> k 0))
    (+= sent (u64 k)))
  (assert (not (net_write_all b block 20)))
  (assert (net_close b))
  (assert (not (net_close b)))
  (assert (== (net_read b got 1000) -1))
  (assert (net_close a))
  (assert (net_close door))
  (print "ok"))
(echo "127.0.0.1" "127.0.0.1")
(echo "::1" "::1")
(echo "" "localhost")
(echo "" "127.0.0.1")
(let door (net_listen "127.0.0.1" 0))
(assert (== (net_listen "127.0.0.1" (u16 (net_port door))) -1))
(assert (== (net_listen "localhost" 0) -1))
(assert (== (net_listen "127.0.0.1\u0000" 0) -1))
(assert (== (net_connect "" 80 100) -1))
(assert (== (net_connect "127.0.0.1" 1 100) -1))
(assert (== (net_accept -1 1000) -1))
(assert (== (net_port 5) -1))
(buf none NetPoll 1)
(assert (== (net_wait none 0) -1))
(print "end")"#;
    larp(&["build", "-", "-o", exe.to_str().unwrap()], src);
    let out = Command::new(exe).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let expected = [b"got ping\nok\n".repeat(4), b"end\n".to_vec()].concat();
    assert_eq!(out.stdout, expected, "{out:?}");
}

struct Server {
    program: Child,
    port: u16,
    _dir: tempfile::TempDir,
}
impl Server {
    /// Four connections with 1024 bytes each.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("web.exe");
        let src = r#"(import "std/http")
(buf web Http 6)
(buf in u8 6144)
(list out u8)
(assert (http_listen web "127.0.0.1" 0))
(print (http_port web))
(flush)
(while true
  (let r (http_next web in))
  (let head (slice in (field r start) (field r body)))
  (let target (word head 1))
  (let path (part target '?' 0))
  (buf name u8 8)
  (buf field u8 8)
  (let n (http_header head "x-name" name))
  (let f (http_field (part target '?' 1) "q" field))
  (clear out)
  (append out path "|" (slice name 0 (u64 (max n 0))) "|" (slice field 0 (u64 (max f 0))) "|"
    (slice in (field r body) (field r end)))
  (cond
    ((text_eq path "/skip") (continue))
    ((text_eq path "/big")
      (resize out 4000000)
      (let _ (http_reply web 200 "" out)))
    ((text_eq path "/none") (assert (http_reply web 204 "" "")))
    ((text_eq path "/more")
      (assert (http_reply_with web 302 "Location: /\r\nX-A: b\r\n" "")))
    (else
      (assert (http_reply web 200 "text/plain" out))
      (assert (not (http_reply web 200 "text/plain" out))))))"#;
        larp(&["build", "-", "-o", exe.to_str().unwrap()], src);
        let mut program = Command::new(exe).stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        let mut out = BufReader::new(program.stdout.take().unwrap());
        out.read_line(&mut line).unwrap();
        Self {
            program,
            port: line.trim().parse().unwrap(),
            _dir: dir,
        }
    }
    fn connect(&self) -> TcpStream {
        let s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        s
    }
    /// Everything that the server sends until it closes the connection.
    fn ask(&self, parts: &[&[u8]]) -> String {
        let mut s = self.connect();
        for part in parts {
            s.write_all(part).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        s.shutdown(Shutdown::Write).unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

fn ok(body: &str) -> String {
    let n = body.len();
    format!("HTTP/1.1 200 \r\nContent-Type: text/plain\r\nContent-Length: {n}\r\n\r\n{body}")
}
fn refused(status: u16) -> String {
    format!("HTTP/1.1 {status} \r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
}

#[test]
fn the_server_answers_whole_requests() {
    let server = Server::new();
    let ask = |text: &str| server.ask(&[text.as_bytes()]);
    assert_eq!(ask("GET /a HTTP/1.1\r\n\r\n"), ok("/a|||"));
    assert_eq!(
        ask("GET /a?p=1&q=%C3%bc+b HTTP/1.1\r\nX-Name: \tann \r\n\r\n"),
        ok("/a|ann|\u{fc} b|")
    );
    for query in ["q=%4", "q=%zz", "q=123456789", "qq=1", "q"] {
        let text = format!("GET /a?{query} HTTP/1.1\r\n\r\n");
        let empty = ask(&text);
        assert!(!empty.contains("|1"), "{query} {empty}");
    }
    // One connection, several requests, in any pieces.
    let two = "POST /b HTTP/1.1\r\ncontent-LENGTH: 3\r\n\r\nxyzGET /c HTTP/1.1\r\n\r\n";
    let both = ok("/b|||xyz") + &ok("/c|||");
    assert_eq!(ask(two), both);
    for k in 1..two.len() {
        let (a, b) = two.as_bytes().split_at(k);
        if k % 7 == 0 {
            assert_eq!(server.ask(&[a, b]), both, "{k}");
        }
    }
    assert_eq!(
        ask(&"GET /c HTTP/1.1\r\n\r\n".repeat(99)),
        ok("/c|||").repeat(99)
    );
    // The answer ends with the connection, or has no body.
    let close = ok("/a|||").replace("\r\n\r\n", "\r\nConnection: close\r\n\r\n");
    for text in [
        "GET /a HTTP/1.0\r\n\r\nGET /b HTTP/1.1\r\n\r\n",
        "GET /a HTTP/1.1\r\nConnection: Close\r\n\r\nGET /b HTTP/1.1\r\n\r\n",
    ] {
        assert_eq!(ask(text), close);
    }
    assert_eq!(
        ask("GET /a HTTP/1.0\r\nConnection: keep-alive\r\n\r\n"),
        ok("/a|||")
    );
    assert_eq!(
        ask("HEAD /a HTTP/1.1\r\n\r\n"),
        ok("/a|||").replace("/a|||", "")
    );
    assert_eq!(ask("GET /none HTTP/1.1\r\n\r\n"), "HTTP/1.1 204 \r\n\r\n");
    assert_eq!(
        ask("GET /more HTTP/1.1\r\n\r\n"),
        "HTTP/1.1 302 \r\nLocation: /\r\nX-A: b\r\nContent-Length: 0\r\n\r\n"
    );
    assert_eq!(ask("GET /skip HTTP/1.1\r\n\r\nGET /a HTTP/1.1\r\n\r\n"), "");
    let wait = "POST /b HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: 1\r\n\r\n";
    assert_eq!(
        server.ask(&[wait.as_bytes(), b"x"]),
        "HTTP/1.1 100 Continue\r\n\r\n".to_owned() + &ok("/b|||x")
    );
}

#[test]
fn the_server_refuses_what_it_cannot_trust() {
    let server = Server::new();
    let long = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(2000));
    for (text, status) in [
        ("GET /a HTTP/1.1\nHost: x\n\n", 400),
        ("GET  /a HTTP/1.1\r\n\r\n", 400),
        ("GET /a b HTTP/1.1\r\n\r\n", 400),
        (" GET /a HTTP/1.1\r\n\r\n", 400),
        ("GET /a\r\n\r\n", 400),
        ("\r\n\r\n", 400),
        ("GET /a HTTP/2.0\r\n\r\n", 505),
        ("GET /\0 HTTP/1.1\r\n\r\n", 400),
        ("GET / HTTP/1.1\r\nA\r: b\r\n\r\n", 400),
        ("GET / HTTP/1.1\r\nno colon\r\n\r\n", 400),
        ("GET / HTTP/1.1\r\n: b\r\n\r\n", 400),
        ("GET / HTTP/1.1\r\nA : b\r\n\r\n", 400),
        ("GET / HTTP/1.1\r\nA: b\r\n c\r\n\r\n", 400),
        ("POST / HTTP/1.1\r\nContent-Length\t: 3\r\n\r\nabc", 400),
        ("POST / HTTP/1.1\r\nContent-Length: -3\r\n\r\nabc", 400),
        ("POST / HTTP/1.1\r\nContent-Length: 3, 3\r\n\r\nabc", 400),
        ("POST / HTTP/1.1\r\nContent-Length: \r\n\r\n", 400),
        (
            "POST / HTTP/1.1\r\nContent-Length: 3\r\nContent-Length: 3\r\n\r\nabc",
            400,
        ),
        (
            "POST / HTTP/1.1\r\nContent-Length: 18446744073709551617\r\n\r\n",
            400,
        ),
        ("POST / HTTP/1.1\r\nContent-Length: 1000\r\n\r\n", 413),
        (
            "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            411,
        ),
        (&long, 431),
    ] {
        // Nothing after a refused request counts.
        let more = text.to_owned() + "GET /a HTTP/1.1\r\n\r\n";
        assert_eq!(server.ask(&[more.as_bytes()]), refused(status), "{text:?}");
    }
}

// Winsock takes a complete large reply or refuses the whole write.
#[cfg(windows)]
#[test]
fn a_client_that_does_not_read_stops_nobody() {
    let server = Server::new();
    let mut deaf = server.connect();
    deaf.write_all(&b"GET /big HTTP/1.1\r\n\r\n".repeat(5))
        .unwrap();
    for _ in 0..50 {
        assert_eq!(server.ask(&[b"GET /a HTTP/1.1\r\n\r\n"]), ok("/a|||"));
    }
    // The system has taken whole answers only, and the server gave up then.
    let mut all = Vec::new();
    deaf.read_to_end(&mut all).unwrap();
    let whole = "HTTP/1.1 200 \r\nContent-Length: 4000000\r\n\r\n".len() + 4_000_000;
    assert!(
        all.len() % whole == 0 && all.len() < 5 * whole,
        "{}",
        all.len()
    );
}

#[cfg(windows)]
#[test]
fn the_client_reads_answers_and_gives_up() {
    let server = Server::new();
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("client.exe");
    let src = r#"(import "std/http")
(list out u8)
(fn show ((status i64) (out (list u8))) void
  (print status " " (len out) " " (slice out 0 (min (len out) 30)))
  (clear out))
(fn ask ((port (ro u8)) (rest (ro u8)) (out (list u8))) void
  (list url u8)
  (append url "http://127.0.0.1:" port rest)
  (append out "<")
  (show (http_fetch "GET" url "" "" 10000 out) out))
(ask (arg 0) "" out)
(ask (arg 0) "?q=1#x" out)
(ask (arg 0) "/a?q=%41" out)
(ask (arg 0) "/none" out)
(ask (arg 0) "/more" out)
(ask (arg 0) "/big" out)
(ask (arg 0) "/skip" out)
(ask (arg 0) "/a b" out)
(ask (arg 0) "0000/a" out)
(list url u8)
(append url "http://127.0.0.1:" (arg 0) "/more")
(show (http_fetch "GET" url "X-Name: x\r\n" "" 10000 out) out)
(clear url)
(append url "http://127.0.0.1:" (arg 0) "/b")
(show (http_fetch "POST" url "X-Name: me\r\n" "hello" 10000 out) out)
(show (http_fetch "GET" "ftp://127.0.0.1/" "" "" 10000 out) out)
(show (http_fetch "GET" "http://" "" "" 10000 out) out)
(show (http_fetch "GET" "http://:80/" "" "" 10000 out) out)
(show (http_fetch "GET" "http://a@127.0.0.1/" "" "" 10000 out) out)
(clear url)
(append url "http://127.0.0.1:" (arg 1) "/")
(show (http_fetch "GET" url "" "" 500 out) out)"#;
    larp(&["build", "-", "-o", exe.to_str().unwrap()], src);
    let start = std::time::Instant::now();
    let out = Command::new(exe)
        .arg(server.port.to_string())
        .arg(silent.local_addr().unwrap().port().to_string())
        .output()
        .unwrap();
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "200 5 </|||\n200 6 </||1|\n200 7 </a||A|\n204 1 <\n200 5 </|||\n\
         200 4000001 </big|||\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\n\
         -1 1 <\n-1 1 <\n-1 1 <\n302 0 \n200 12 /b|me||hello\n\
         -1 0 \n-1 0 \n-1 0 \n-1 0 \n-1 0 \n",
        "{out:?}"
    );
}

#[test]
fn slow_and_silent_clients_make_room() {
    let server = Server::new();
    let mut crowd: Vec<_> = (0..8).map(|_| server.connect()).collect();
    for s in &mut crowd[..4] {
        s.write_all(b"GET /a HT").unwrap();
    }
    assert_eq!(server.ask(&[b"GET /a HTTP/1.1\r\n\r\n"]), ok("/a|||"));
}

/// Each thread has two places, so six open connections need all three.
#[cfg(windows)]
#[test]
fn threads_share_a_server() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("web.exe");
    let src = r#"(import "std/http")
(import "std/net")
(fn serve ((web (rw Http)) (door i64) (at u64)) void
  (buf in u8 4096)
  (list out u8)
  (assert (http_serve web door))
  (while true
    (let r (http_next web in))
    (clear out)
    (append out at " " (slice in (field r body) (field r end)))
    (let _ (http_reply web 200 "" out))))
(buf web Http 12)
(assert (not (http_serve web -1)))
(assert (not (http_serve (slice web 0 2) 5)))
(let door (net_listen "127.0.0.1" 0))
(print (net_port door))
(flush)
(parallel 3 serve web door)"#;
    larp(&["build", "-", "-o", exe.to_str().unwrap()], src);
    let mut program = Command::new(exe).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    let mut out = BufReader::new(program.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    let port: u16 = line.trim().parse().unwrap();
    let server = Server {
        program,
        port,
        _dir: dir,
    };
    let mut all: Vec<_> = (0..6).map(|_| server.connect()).collect();
    let mut parts = [0; 3];
    for round in 0..20 {
        for (i, s) in all.iter_mut().enumerate() {
            let body = format!("{round}-{i}");
            let n = body.len();
            write!(s, "POST / HTTP/1.1\r\nContent-Length: {n}\r\n\r\n{body}").unwrap();
        }
        for (i, s) in all.iter_mut().enumerate() {
            let mut got = [0; 200];
            let n = s.read(&mut got).unwrap();
            let text = std::str::from_utf8(&got[..n]).unwrap();
            let (at, body) = text
                .split_once("\r\n\r\n")
                .unwrap()
                .1
                .split_once(' ')
                .unwrap();
            assert_eq!(body, format!("{round}-{i}"));
            parts[at.parse::<usize>().unwrap() / 4] += 1;
        }
    }
    assert_eq!(parts, [40; 3]);
}
