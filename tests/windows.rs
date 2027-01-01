#![cfg(all(windows, target_arch = "x86_64"))]

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn native(src: &str) -> Output {
    let dir = tempfile::tempdir_in("target").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_larp"))
        .current_dir(dir.path())
        .env("LARP_ZIG", dir.path().join("missing.exe"))
        .args([
            "build",
            "-",
            "--backend",
            "fast",
            "--fresh",
            "-o",
            "test.exe",
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(src.as_bytes())
        .unwrap();
    let build = child.wait_with_output().unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    Command::new(dir.path().canonicalize().unwrap().join("test.exe"))
        .current_dir(dir.path())
        .output()
        .unwrap()
}

fn run(src: &str, expected: &[u8]) {
    let o = native(src);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.stdout, expected);
}

#[test]
fn random_and_authenticated_bytes() {
    run(include_str!("../examples/sealed.larp"), b"abc");
    let src = "(buf b u8 32)(var n 31)(print 1)(sha256 \"a\" (slice b 0 n))";
    let o = native(src);
    assert_eq!(o.status.code(), Some(101));
    assert_eq!(o.stdout, b"1\n");
    assert_eq!(
        o.stderr,
        format!("R_BOUNDS@{}\n", src.find("(slice").unwrap()).as_bytes()
    );
}

#[test]
fn files_and_directories() {
    run(
        r#"(buf b u8 256)(assert (dir_create "files"))
        (let path "files/\u03bb.txt")(assert (file_write path "ok\u0000"))
        (write b (file_read path b))
        (print (file_read path (slice b 0 2)))
        (write b (dir_list "files" b))"#,
        b"ok\x0018446744073709551615\n\xce\xbb.txt\n",
    );
}

#[test]
fn json_bytes() {
    run(
        include_str!("../examples/json.larp"),
        "Hello, \u{3bb}".as_bytes(),
    );
    run(
        r#"(buf b u8 16)(print (json_valid "false") " " (json_valid "[1,]"))
        (write b (json_quote "a\u0000" b))
        (print (json_get "{}" "" b))"#,
        b"true false\n\"a\\u0000\"18446744073709551615\n",
    );
}

#[test]
fn xpress_round_trip() {
    run(
        r#"(buf b u8 256)(buf c u8 512)(map x b 77)
        (let n (compress b c))(wipe b)
        (print (decompress (slice c 0 n) b))(print (sum b))"#,
        b"256\n19712\n",
    );
}

#[test]
fn sqlite_bind_and_trap() {
    run(
        r#"(print (sql_i64 ":memory:" "select ?" -1234))"#,
        b"-1234\n",
    );
    let o = native(r#"(print 42)(print (sql_i64 ":memory:" "invalid"))"#);
    assert_eq!(o.status.code(), Some(101));
    assert_eq!(o.stdout, b"42\n");
    assert_eq!(o.stderr, b"R_SQLITE\n");
}

#[test]
fn missing_credential_clears_buffer() {
    run(
        &format!(
            r#"(buf b u8 32)(map x b 9)
        (print (key_load "missing-test-{}" b))(print (sum b))"#,
            std::process::id()
        ),
        b"false\n0\n",
    );
}

#[test]
fn parallel_callbacks() {
    run(include_str!("../examples/parallel.larp"), b"338350\n");
    run(
        r#"(fn wide ((a u64)(b u64)(c u64)(d u64)(e u64)(f u64)(g u64)(h u64)) u64 (!) (+ a h))
        (fn task ((x u64)) u64 (!) (wide x 0 0 0 0 0 0 (len (word "a bbb" (% x 2)))))
        (print (parallel_sum task 0 100000 4))"#,
        b"5000150000\n",
    );
}

#[test]
fn explicit_fast_run_ignores_zig() {
    let output = Command::new(env!("CARGO_BIN_EXE_larp"))
        .args(["run", "examples/sealed.larp", "--backend", "fast"])
        .env("LARP_ZIG", "target/missing.exe")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"abc");
}

#[test]
fn service_byte_budget() {
    for (limit, expected) in [("66", true), ("65", false)] {
        let o = Command::new(env!("CARGO_BIN_EXE_larp"))
            .args([
                "run",
                "examples/sealed.larp",
                "--backend",
                "fast",
                "--max-storage",
                limit,
            ])
            .env("LARP_ZIG", "target/missing.exe")
            .output()
            .unwrap();
        assert_eq!(
            o.status.success(),
            expected,
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
        if expected {
            assert_eq!(o.stdout, b"abc");
        } else {
            assert!(String::from_utf8_lossy(&o.stderr).contains("E_STORAGE"));
        }
    }
}
