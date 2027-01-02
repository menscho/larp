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
fn the_env_and_process_modules() {
    let name = format!("LARP_PROC_TEST_{}", std::process::id());
    let src = format!(
        r#"(import "std/env")
        (import "std/process")
        (assert (env_set "{name}" "v\u00e4lue"))
        (list got u8)
        (assert (env_get "{name}" got))
        (print got)
        (assert (env_remove "{name}"))
        (clear got)
        (assert (not (env_get "{name}" got)))
        (assert (== (len got) 0))
        (assert (not (env_get "" got)))
        (buf bad u8 2)
        (put bad 0 255)
        (put bad 1 254)
        (assert (not (env_set "{name}" bad)))
        (assert (not (env_set "{name}" "a\u0000b")))
        (list dir u8)
        (assert (current_dir dir))
        (assert (> (len dir) 2))
        (list tmp u8)
        (assert (temp_dir tmp))
        (assert (> (len tmp) 2))
        (list out u8)
        (assert (== (process_run "echo hello" out) 0))
        (print out)
        (clear out)
        (assert (== (process_run "cmd /c exit 3" out) 3))
        (print (len out))
        (assert (== (process_run "a\u0000b" out) -1))
        (assert (== (len out) 0))"#
    );
    run(&src, "v\u{e4}lue\nhello\r\n\n0\n".as_bytes());
}

#[test]
fn the_sql_module() {
    let expected = "1 a'\u{fc}|0.0| 0 0 true 0 true
2 |0.5| 0.5 0 true 0 true
3 a'\u{fc}|1.0| 1 3 false 0 true
near \"selec\": syntax error
UNIQUE constraint failed: t.id
the database is not open
3 1.5
";
    run(
        r#"(import "std/sql")
        (let db (sql_open "test.db"))
        (assert (sql_is_open db))
        (assert (sql_run db "create table t (id integer primary key, name text, n real, b blob); create index i on t (name)"))
        (let add (sql_query db "insert into t (name, n, b) values (?, ?, ?)"))
        (buf raw u8 3) (put raw 0 255)
        (assert (sql_run db "begin"))
        (for i 0 3
          (assert (sql_put_text add 1 (if (== i 1) "" "a'\u00fc")))
          (assert (sql_put_f64 add 2 (* (f64 i) 0.5)))
          (if (== i 2) (do (assert (sql_put_blob add 3 raw))))
          (assert (== (sql_next add) 0))
          (assert (== (sql_changes db) 1))
          (assert (sql_again add)))
        (assert (sql_run db "commit"))
        (assert (not (sql_put_i64 add 9 1)))
        (assert (== (sql_last_row db) 3))
        (let all (sql_query db "select id, name, n, b, name is null from t where id >= ?1 order by id"))
        (assert (sql_put_i64 all 1 1))
        (list text u8)
        (while (== (sql_next all) 1)
          (clear text)
          (sql_get_text all 1 text)
          (append text "|")
          (sql_get_text all 2 text)
          (append text "|")
          (let n (len text))
          (sql_get_text all 3 text)
          (print (sql_get_i64 all 0) " " (slice text 0 n) " " (sql_get_f64 all 2) " " (- (len text) n) " "
            (sql_null all 3) " " (sql_get_i64 all 4) " " (sql_null all 77)))
        ; Wrong statements and ended handles fail without harm.
        (let bad (sql_query db "selec 1"))
        (assert (== (sql_next bad) -1))
        (clear text) (sql_error db text) (print text)
        (assert (not (sql_run db "insert into t (id) values (1)")))
        (clear text) (sql_error db text) (print text)
        (assert (not (sql_run db "select 1\u0000")))
        (assert (sql_end add))
        (assert (not (sql_end add)))
        (assert (== (sql_next add) -1))
        (assert (not (sql_put_text add 1 "x")))
        (let copied db)
        (assert (sql_close db))
        (assert (not (sql_close copied)))
        (assert (not (or (sql_is_open copied) (sql_run copied "select 1") (sql_again all))))
        (assert (and (== (sql_next all) -1) (== (sql_get_i64 all 0) 0) (sql_null all 0)))
        (sql_get_text all 1 text)
        (buf none Sql 1) (buf empty SqlQuery 1)
        (assert (not (or (sql_is_open (get none 0)) (sql_end (get empty 0)))))
        (assert (== (sql_next (sql_query copied "select 1")) -1))
        (assert (not (sql_is_open (sql_open "missing/folder.db"))))
        (assert (not (sql_is_open (sql_open ""))))
        (clear text) (sql_error copied text) (print text)
        ; The file is closed, and what was written is there.
        (let second (sql_open "test.db"))
        (let count (sql_query second "select count(*), sum(n) from t"))
        (assert (== (sql_next count) 1))
        (print (sql_get_i64 count 0) " " (sql_get_f64 count 1))
        (assert (== (sql_next count) 0))
        (assert (sql_close second))"#,
        expected.as_bytes(),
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
