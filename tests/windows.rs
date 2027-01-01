#![cfg(all(windows, target_arch = "x86_64"))]

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn native(src: &str) -> Output {
    let dir = tempfile::tempdir_in("target").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_larp"))
        .current_dir(dir.path())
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
fn the_file_module() {
    run(
        r#"(import "std/file")
        (let path "d\u03bb/\u00fc.txt")
        (list names u8)
        (append names "has:")
        (assert (dir_create "d\u03bb"))
        (assert (dir_read_all "d\u03bb" names))
        (assert (== (file_open path "r") -1))
        (assert (== (file_open path "x") -1))
        (assert (== (file_open "" "w") -1))
        (assert (== (file_open "a\u0000b" "w") -1))
        (let h (file_open path "rw"))
        (assert (file_write_all h "hello"))
        (assert (== (file_size h) 5))
        (assert (not (file_seek h -1)))
        (assert (file_seek h 1))
        (assert (file_write_all h "A"))
        (assert (file_seek h 0))
        (buf b u8 8)
        (assert (== (file_read_into h (slice b 2 7)) 5))
        (assert (== (file_read_into h b) 0))
        (assert (file_close h))
        (print (slice b 2 7))
        (let a (file_open path "a"))
        (let second (file_open path "a"))
        (assert (and (file_write_all a "!") (file_write_all second "?") (== (file_size a) 7)))
        (assert (and (file_close a) (file_close second)))
        (assert (not (file_close -1)))
        (assert (file_write "d\u03bb/new" "old"))
        (assert (file_rename path "d\u03bb/new"))
        (assert (dir_create "d\u03bb/in"))
        (assert (dir_read_all "d\u03bb" names))
        (write names)
        (list all u8)
        (append all "was:")
        (assert (not (file_read_all path all)))
        (assert (not (file_read_all "d\u03bb" all)))
        (assert (file_read_all "d\u03bb/new" all))
        (print all)
        (let w (file_open "d\u03bb/new" "w"))
        (assert (== (file_size w) 0))
        (assert (== (file_read_into w b) -1))
        (buf block u8 133000)
        (put block 132999 42)
        (assert (file_write_all w block))
        (assert (file_close w))
        (clear all)
        (assert (file_read_all "d\u03bb/new" all))
        (print (len all) " " (get all 132999))
        (assert (file_remove "d\u03bb/new"))
        (assert (not (file_remove "d\u03bb/new")))
        (assert (not (dir_read_all path names)))"#,
        b"hAllo\nhas:in/\nnew\nwas:hAllo!?\n133000 42\n",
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
    run(
        include_str!("../examples/parallel.larp"),
        b"338350\n332834500\n",
    );
    run(
        r#"(fn wide ((a u64)(b u64)(c u64)(d u64)(e u64)(f u64)(g u64)(h u64)) u64 (!) (+ a h))
        (fn task ((x u64)) u64 (!) (wide x 0 0 0 0 0 0 (len (word "a bbb" (% x 2)))))
        (print (parallel_sum task 0 100000 4))"#,
        b"5000150000\n",
    );
}

#[test]
fn service_byte_budget() {
    for (limit, expected) in [("79", true), ("78", false)] {
        let o = Command::new(env!("CARGO_BIN_EXE_larp"))
            .args([
                "run",
                "examples/sealed.larp",
                "--backend",
                "fast",
                "--max-storage",
                limit,
            ])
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
