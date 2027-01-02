//! Language forms through the evaluator, the generator and the editing protocol.
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn larp(args: &[&str], input: &[u8]) -> Output {
    let mut p = Command::new(env!("CARGO_BIN_EXE_larp"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A program may end before it reads everything.
    let _ = p.stdin.take().unwrap().write_all(input);
    p.wait_with_output().unwrap()
}

/// The stderr of the program, without the location line that `eval` adds.
fn program_err(bytes: &[u8]) -> Vec<&[u8]> {
    bytes
        .split(|&c| c == b'\n')
        .filter(|row| !row.starts_with(b"  at ") && !row.starts_with(b"  hint "))
        .collect()
}

struct Program(tempfile::NamedTempFile);
impl Program {
    fn new(src: &str) -> Self {
        let mut f = tempfile::Builder::new().suffix(".larp").tempfile().unwrap();
        f.write_all(src.as_bytes()).unwrap();
        Self(f)
    }
    fn all(&self, input: &[u8], args: &[&str]) -> Output {
        let path = self.0.path().to_str().unwrap();
        let mut modes = vec![vec!["eval", path]];
        if cfg!(any(
            larp_jit,
            all(
                target_os = "macos",
                any(target_arch = "aarch64", target_arch = "x86_64")
            )
        )) {
            modes.push(vec!["run", path, "--backend", "fast"]);
        }
        let mut first: Option<Output> = None;
        for mut mode in modes {
            mode.push("--");
            mode.extend(args);
            let o = larp(&mode, input);
            if let Some(first) = &first {
                // `eval` adds its own `  at FILE:LINE:COL  SOURCE` line after a
                // trap. Every line the program wrote must still agree.
                assert_eq!(first.status, o.status, "{mode:?}");
                assert_eq!(first.stdout, o.stdout, "{mode:?}");
                assert_eq!(
                    program_err(&first.stderr),
                    program_err(&o.stderr),
                    "{mode:?}"
                );
            }
            first = Some(o);
        }
        first.unwrap()
    }
}

fn prints(src: &str, input: &str, expected: &str) {
    let o = Program::new(src).all(input.as_bytes(), &[]);
    assert_eq!(String::from_utf8_lossy(&o.stdout), expected, "{src} {o:?}");
    assert!(o.status.success() && o.stderr.is_empty(), "{src} {o:?}");
}
fn traps(src: &str, input: &str, code: &str) {
    let o = Program::new(src).all(input.as_bytes(), &[]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.starts_with(&format!("{code}@")), "{src} {o:?}");
    assert_eq!(o.status.code(), Some(101));
}
fn rejects(src: &str, code: &str) {
    let o = larp(&["check", "-", "--json"], src.as_bytes());
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["diagnostics"][0]["code"], code, "{src} {v}");
}

#[test]
fn extern_checks_calls_and_declarations() {
    let decl = r#"(extern "a.dll" (move_bytes ((to (rw u8)) (from (ro u8)) (n i32)) void))
                  (buf b u8 8)"#;
    for (call, code) in [
        ("(move_bytes b b 8)", "E_ALIAS"),
        ("(move_bytes (slice b 0 4) (slice b 4 8) 4)", "E_ALIAS"),
        (r#"(move_bytes "a" b 1)"#, "E_READONLY"),
        (r#"(move_bytes b "a" (u64 1))"#, "E_TYPE"),
        ("(buf a i8 8) (move_bytes b a 8)", "E_TYPE"),
        (r#"(move_bytes b "a")"#, "E_ARITY"),
    ] {
        rejects(&format!("{decl} {call}"), code);
    }
    for (src, code) in [
        (r#"(extern "a.dll" (print () void))"#, "E_NAME"),
        (r#"(extern "a.dll" (main () i32))"#, "E_MAIN"),
        (r#"(extern "a.dll" (f () i32)) (fn f () i32 0)"#, "E_DUP"),
        (r#"(extern "a.dll" (f ((x u8) (x bool)) void))"#, "E_DUP"),
        (
            r#"(extern "a.dll" (f ((n (len b)) (b (ro u8)) (n u32)) void))"#,
            "E_DUP",
        ),
        (r#"(extern "a.dll" (f ((b (rw bool))) void))"#, "E_TYPE"),
        (r#"(extern "a.dll" (f ((x (list u8))) void))"#, "E_PARAM"),
        (r#"(extern "a.dll" (f ((n (len x))) void))"#, "E_PARAM"),
        (r#"(extern "a.dll" net (f () void))"#, "E_EFFECT"),
        (r#"(extern "../a.dll" (f () void))"#, "E_EXTERN"),
        (
            r#"(extern "a.dll" (f ((s (text u8))) void)) (f "a\u0000b")"#,
            "E_TYPE",
        ),
        (
            r#"(struct S (n i32)) (extern "a.dll" (f ((x S)) void))"#,
            "E_TYPE",
        ),
        (r#"(struct S (n i32)) (extern "a.dll" (f () S))"#, "E_TYPE"),
    ] {
        rejects(src, code);
    }
}

#[test]
fn extern_effect_reaches_callers_and_eval_names_the_call() {
    let src = r#"(extern "kernel32.dll" (GetTickCount64 () u64))
                 (extern "larp_unused.dll" (unused () void))
                 (fn tick () u64 (! native) (GetTickCount64))
                 (fn now () u64 (tick))
                 (print 7)
                 (print (now))"#;
    rejects(&src.replace("u64 (tick)", "u64 (!) (tick)"), "E_EFFECT");
    let checked = larp(&["check", "-", "--json"], src.as_bytes());
    let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
    let replies = serve(&[
        json!({"op":"check", "source":src}),
        json!({"op":"run", "source":src, "run":{}}),
    ]);
    for v in [&report, &replies[0]["result"]] {
        assert_eq!(
            v["libraries"],
            json!({"kernel32.dll":["GetTickCount64"]}),
            "{v}"
        );
        for name in ["tick", "now", "main"] {
            let f = v["functions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["name"] == name)
                .unwrap();
            assert!(
                f["effects"].as_array().unwrap().contains(&json!("native")),
                "{f}"
            );
        }
    }
    let run = &replies[1]["result"];
    assert_eq!(run["status"], "native", "{replies:?}");
    assert_eq!(run["call"], "GetTickCount64");
    assert_eq!(run["stdout"], "7\n");
    let out = larp(&["eval", "-"], src.as_bytes());
    assert_eq!(out.stdout, b"7\n");
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(text.contains(":1:25  E_EVAL"), "{text}");
    for target in ["linux-x64", "linux-arm64", "wasm32-wasi"] {
        let out = larp(
            &["build", "-", "--target", target, "--json"],
            src.as_bytes(),
        );
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["diagnostics"][0]["code"], "E_PLATFORM", "{target} {v}");
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn native_prints(src: &str, expected: &[u8]) {
    let p = Program::new(src);
    let file = p.0.path().to_str().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("native.exe");
    let build = larp(
        &[
            "build",
            file,
            "--backend",
            "fast",
            "--fresh",
            "-o",
            exe.to_str().unwrap(),
        ],
        b"",
    );
    assert!(build.status.success(), "{build:?}");
    for out in [
        larp(&["run", file, "--backend", "fast"], b""),
        Command::new(exe).output().unwrap(),
    ] {
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.stdout, expected, "{out:?}");
    }
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn extern_clock_writes_a_struct() {
    native_prints(
        r#"
        (struct FileTime (low u32) (high u32))
        (extern "larp_unused.dll" (unused () void))
        (extern "kernel32.dll"
          (GetSystemTimeAsFileTime ((out (rw FileTime))) void)
          (GetTickCount64 () u64))
        (buf t FileTime 2)
        (let start (GetTickCount64))
        (GetSystemTimeAsFileTime (slice t 1 2))
        (assert (>= (GetTickCount64) start))
        (assert (== (get t 0 high) 0))
        (print (> (get t 1 high) 0))"#,
        b"true\n",
    );
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn extern_float_registers_stack_and_narrow_results() {
    native_prints(
        r#"
        (extern "msvcrt.dll"
          (pow ((x f64) (y f64)) f64)
          (powf ((x f32) (y f32)) f32)
          (_ecvt_s ((dst (rw u8)) (size u64) (x f64) (digits i32)
                    (point (rw i32)) (sign (rw i32))) i32)
          (strcmp ((a (text u8)) (b (text u8))) i32))
        (extern "ntdll.dll" (RtlUpperChar ((c i8)) i8))
        (buf b u8 8) (buf point i32 1) (buf sign i32 1)
        (let x (pow 2.0 3.0))
        (let y (powf 3.0 2.0))
        (assert (== (_ecvt_s b (len b) -12.5 3 point sign) 0))
        (assert (< (strcmp "a" "z") 0))
        (assert (== (RtlUpperChar -1) -1))
        (print x " " y " " (slice b 0 3) " " (get point 0) " " (get sign 0))"#,
        b"8 9 125 2 1\n",
    );
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn extern_reads_a_bool_slice_as_bytes() {
    native_prints(
        r#"
        (extern "msvcrt.dll"
          (memcmp ((flags (ro bool)) (bytes (ro u8)) (n (len flags))) i32))
        (buf flags bool 4)
        (put flags 1 true)
        (put flags 3 true)
        (print (memcmp (slice flags 1 4) "\u0001\u0000\u0001"))"#,
        b"0\n",
    );
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn extern_uses_the_signature_of_each_call() {
    // The impossible branch must not decide how the second call passes floats.
    native_prints(
        r#"
        (extern "msvcrt.dll"
          (other "pow" ((a i64) (b i64)) i64)
          (pow ((a f64) (b f64)) f64))
        (if false (print (other 1 2)))
        (print (pow 2.0 3.0))"#,
        b"8\n",
    );
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn extern_stack_floats_and_windows_booleans() {
    native_prints(
        r#"
        (extern "gdi32.dll"
          (CreateCompatibleDC ((source u64)) u64)
          (AngleArc ((dc u64) (x i32) (y i32) (radius u32) (start f32) (sweep f32)) bool)
          (GetCurrentPositionEx ((dc u64) (point (rw i32))) bool)
          (DeleteDC ((dc u64)) bool))
        (let dc (CreateCompatibleDC 0))
        (assert (!= dc 0))
        (buf p i32 2)
        (assert (AngleArc dc 21 30 10 30.0 60.0))
        (assert (GetCurrentPositionEx dc p))
        (assert (DeleteDC dc))
        (print (get p 0) " " (get p 1))"#,
        b"21 20\n",
    );
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn extern_passes_lengths_and_null_pointers() {
    native_prints(
        r#"
        (extern "kernel32.dll"
          (utf8 "WideCharToMultiByte" ((page u32) (flags u32) (s (text u16)) (n (len s))
                                      (out (rw u8)) (size (len out))
                                      (fallback (ro u8)) (used (rw i32))) i32))
        (buf b u8 8)
        (assert (== (utf8 65001 0 "a\u03bb" null null null) 3))
        (let n (utf8 65001 0 "a\u03bb" (slice b 2 5) null null))
        (assert (== n 3))
        (print (slice b 2 5))"#,
        "aλ\n".as_bytes(),
    );
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn extern_text_requires_a_terminator() {
    let p = Program::new(
        r#"
        (extern "msvcrt.dll" (strlen ((s (text u8))) u64))
        (buf b u8 2)
        (put b 0 97)
        (print (strlen b))
        (print (strlen (slice b 0 1)))"#,
    );
    let out = larp(
        &["run", p.0.path().to_str().unwrap(), "--backend", "fast"],
        b"",
    );
    assert_eq!(out.status.code(), Some(101), "{out:?}");
    assert_eq!(out.stdout, b"1\n");
    assert!(out.stderr.starts_with(b"R_BOUNDS@"), "{out:?}");
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn extern_reports_missing_imports_before_execution() {
    rejects(
        r#"(extern "kernel32.dll" (LarpMissingSymbol () void))"#,
        "E_LIBRARY",
    );
    for (dll, name, missing) in [
        ("larp_missing_library.dll", "f", "larp_missing_library.dll"),
        ("kernel32.dll", "LarpMissingSymbol", "LarpMissingSymbol"),
    ] {
        let p = Program::new(&format!(
            r#"(extern "{dll}" ({name} () void)) (print 1) ({name})"#
        ));
        let out = larp(
            &["run", p.0.path().to_str().unwrap(), "--backend", "fast"],
            b"",
        );
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(missing),
            "{out:?}"
        );
    }
}

/// An explicit choice of the generator must run it. Tests rely on that.
#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn only_automatic_builds_store_a_known_result() {
    let p = Program::new("(print 42)");
    let dir = tempfile::tempdir().unwrap();
    let build = |backend| {
        let exe = dir.path().join(format!("{backend}.exe"));
        let args = [
            "build",
            p.0.path().to_str().unwrap(),
            "--backend",
            backend,
            "-o",
            exe.to_str().unwrap(),
        ];
        assert!(larp(&args, b"").status.success());
        std::fs::read(exe).unwrap()
    };
    let known = build("direct");
    assert_eq!(known, build("auto"));
    assert_ne!(known, build("fast"));
}

#[test]
fn literals_round_once_and_reject_signed_hex() {
    prints(
        "(let a (f32 0.0)) (print (+ a 1.000000059604644775390625000001))",
        "",
        "1.0000001\n",
    );
    for s in ["0x-5", "0x+5", "0x"] {
        rejects(&format!("(print {s})"), "E_NUMBER");
    }
    prints(
        r#"(print 'a' " " '\n' " " '\'' " " '"') (print (+ 'a' 1)) (let n (u64 5)) (print (+ n '0'))"#,
        "",
        "97 10 39 34\n98\n53\n",
    );
    rejects("(print 'ab')", "E_CHAR");
}

#[test]
fn floats_print_the_shortest_exact_text() {
    for (value, text) in [
        ("0.1", "0.1"),
        ("(+ 0.1 0.2)", "0.30000000000000004"),
        ("100.0", "100"),
        ("-0.0", "-0"),
        ("1e16", "10000000000000000"),
        ("1e17", "1e+17"),
        ("0.0001", "0.0001"),
        ("0.00001", "1e-05"),
        ("5e-324", "5e-324"),
        ("1.7976931348623157e308", "1.7976931348623157e+308"),
        ("(f32 0.1)", "0.1"),
        ("(f32 16777216.0)", "16777216"),
        ("(/ 0.0 0.0)", "nan"),
        ("(/ -1.0 0.0)", "-inf"),
        ("(fixed 2.675 2)", "2.67"),
        ("(fixed 0.5 0)", "0"),
        ("(fixed 1.5 0)", "2"),
        ("(fixed -0.001 2)", "-0.00"),
        ("(fixed 1e22 1)", "10000000000000000000000.0"),
    ] {
        prints(&format!("(print {value})"), "", &format!("{text}\n"));
    }
    // The upper half of a computed f32 is not defined and must not show.
    prints(
        "(result R f32) (let r (parse R \"1e10\"))
         (list a u8 99) (append a 1 (min (unwrap r) 3)) (append a (max (unwrap r) 3)) (print a)",
        "",
        "1310000000000\n",
    );
}

#[test]
fn minimum_and_maximum_do_not_depend_on_order() {
    for ty in ["f32", "f64"] {
        prints(
            &format!(
                "(let n ({ty} (/ 0.0 0.0))) (let z ({ty} 0.0)) (let m ({ty} -0.0))
                 (print (min n 1.0) (max n 1.0)) (let o ({ty} 1.0)) (print (min o n) (max o n))
                 (print (min z m) \" \" (min m z) \" \" (max z m) \" \" (max m z)) (print (min n n))"
            ),
            "",
            "11\n11\n-0 -0 0 0\nnan\n",
        );
    }
}

#[test]
fn printing_joins_items_after_evaluating_all_of_them() {
    prints(
        r#"(let v (slice "hello" 1 3)) (print "a" 1 " " -2 " " true " " 1.5 v) (print)"#,
        "",
        "a1 -2 true 1.5el\n\n",
    );
    traps(r#"(print "x" (/ 1 0))"#, "", "R_ZERO");
    let o = Program::new(r#"(print "x") (print "y" (/ 1 0))"#).all(b"", &[]);
    assert_eq!(o.stdout, b"x\n");
    let o = Program::new(r#"(eprint "to " 2) (print "one")"#).all(b"", &[]);
    assert_eq!(
        (&o.stdout[..], &o.stderr[..]),
        (&b"one\n"[..], &b"to 2\n"[..])
    );
}

#[test]
fn exit_flushes_and_ends_with_its_status() {
    let o = Program::new("(for i 0 3 (print i)) (exit 7) (print 9)").all(b"", &[]);
    assert_eq!(
        (o.status.code(), &o.stdout[..]),
        (Some(7), &b"0\n1\n2\n"[..])
    );
    rejects("(fn f () void (!) (exit 1))", "E_EFFECT");
}

#[test]
fn serve_keeps_the_full_exit_status() {
    let src = "(print 42)(exit 2147483647)";
    let replies = serve(&[json!({"op":"run","source":src,"run":{}})]);
    assert_eq!(replies[0]["result"]["exit"], i32::MAX);
    let o = Program::new(src).all(b"", &[]);
    let status = if cfg!(unix) { 255 } else { i32::MAX };
    assert_eq!(o.status.code(), Some(status));
    assert_eq!(o.stdout, b"42\n");
    assert!(o.stderr.is_empty());
}

#[test]
fn return_and_cond_choose_one_path() {
    prints(
        "(fn sign ((x i64)) i64 (if (< x 0) (return -1)) (cond ((== x 0) 0) (else 1)))
         (fn first ((b (ro u8)) (k u8)) u64 (for i 0 (len b) (if (== (get b i) k) (return i))) (len b))
         (fn log ((x u64)) void (if (== x 0) (return)) (print x))
         (print (sign -5) (sign (i64 0)) (sign (i64 9))) (print (first \"abc\" 'c') (first \"abc\" 'z'))
         (log 0) (log 4)",
        "",
        "-101\n23\n4\n",
    );
    rejects("(fn f () u64 (return)) (print (f))", "E_ARITY");
    rejects("(fn f () void (return 1)) (f)", "E_ARITY");
    rejects("(print (cond (true 1)))", "E_BRANCH");
}

#[test]
fn operators_take_several_operands_and_update_in_place() {
    prints(
        "(print (+ 1 2 3 4) \" \" (- 10 1 2) \" \" (* 2 3 4) \" \" (min 5 2 9) \" \" (max 5 2 9))
         (print (and true true false) (or false false true)) (let x (i64 5)) (print (- x))
         (var a 100) (-= a 1) (*= a 2) (/= a 3) (%= a 50) (&= a 28) (|= a 3) (^= a 1) (<<= a 4) (>>= a 1) (print a)",
        "",
        "10 7 24 2 9\nfalsetrue\n-5\n144\n",
    );
}

#[test]
fn loops_visit_buffers_and_views() {
    prints(
        "(buf b i32 4) (for i 0 4 (put b i (- (i32 i) 2))) (for x b (if (== x 0) (continue)) (print x))
         (let v (slice b 1 3)) (for x v (print x)) (print (sum x b (* (i64 x) (i64 x))))
         (for c \"hi\" (print c)) (print (sum x b (f64 x)))",
        "",
        "-2\n-1\n1\n-1\n0\n6\n104\n105\n-2\n",
    );
}

#[test]
fn typed_streams_check_every_value() {
    prints(
        "(for x (ints i8) (print x))",
        " -128\t127\r\n",
        "-128\n127\n",
    );
    prints("(print (sum (ints i64)))", "-5 3 -0", "-2\n");
    for (ty, bad) in [
        ("i8", "128"),
        ("i8", "-129"),
        ("u8", "256"),
        ("u8", "-1"),
        ("u64", "18446744073709551616"),
        ("i64", "9223372036854775808"),
        ("i64", "-"),
        ("i64", "--1"),
        ("i64", "1-"),
        ("u32", "+1"),
    ] {
        traps(&format!("(for x (ints {ty}) (print x))"), bad, "R_DECIMAL");
    }
    // Without a type, numbers wrap at 2^64.
    prints("(print (sum (ints)))", "18446744073709551616", "0\n");
}

#[test]
fn lines_and_words_are_bounded_views() {
    prints(
        "(for l (lines) (print \"[\" l \"]\"))",
        "a b\r\n\nlast",
        "[a b]\n[]\n[last]\n",
    );
    prints(
        "(var n 0) (for w (words) (+= n (len w))) (print n)",
        " ab\tc\r\n def ",
        "6\n",
    );
    prints("(for l (lines 3) (print l))", "abc\r\nde\n", "abc\nde\n");
    traps("(for l (lines 3) (print (len l)))", "abc\r\r\n", "R_LINE");
    traps("(for l (lines 3) (print l))", "abcd\n", "R_LINE");
    traps("(for l (words 3) (print l))", "abcd", "R_WORD");
}

#[test]
fn a_line_can_hold_a_mebibyte() {
    let long = "x".repeat(1 << 20);
    let count = "(for l (lines) (print (len l)))";
    prints(
        count,
        &format!("a\n{long}\n{long}\r\nb"),
        "1\n1048576\n1048576\n1\n",
    );
}

#[test]
fn parsing_reports_malformed_and_out_of_range_text() {
    prints(
        "(result N i32) (for w (words) (let r (parse N w)) (if (is_ok r) (print (unwrap r)) (print \"error \" (error r))))",
        "5 -7 x 2147483648 -2147483648 1.0 -",
        "5\n-7\nerror 1\nerror 2\n-2147483648\nerror 1\nerror 1\n",
    );
    prints(
        "(for w (words) (print (parse f64 w)))",
        "0.1 1e-400 9007199254740993 -0",
        "0.1\n0\n9007199254740992\n-0\n",
    );
    traps("(print (parse u8 \"256\"))", "", "R_PARSE");
    traps("(print (parse f64 \"1.\"))", "", "R_PARSE");
}

#[test]
fn checked_arithmetic_traps_instead_of_wrapping() {
    let all = "(let a (i8 100)) (print (+! a 27) \" \" (-! a 1 2) \" \" (*! a -1))
        (let b (u64 4294967296)) (print (*! b 4294967295) \" \" (-! b b) \" \" (+! b 1 2))
        (let c (i64 -3037000499)) (print (*! c c) \" \" (*! c -2 1))";
    prints(
        all,
        "",
        "127 97 -100\n18446744069414584320 0 4294967299\n9223372030926249001 6074000998\n",
    );
    for (ty, op, a, b) in [
        ("u8", "+!", "255", "1"),
        ("u32", "-!", "0", "1"),
        ("i16", "*!", "-32768", "-1"),
        ("u64", "+!", "18446744073709551615", "1"),
        ("u64", "*!", "4294967296", "4294967296"),
        ("i64", "+!", "-9223372036854775808", "-1"),
        ("i64", "-!", "0", "-9223372036854775808"),
        ("i64", "*!", "-1", "-9223372036854775808"),
        ("i64", "*!", "3037000500", "3037000500"),
    ] {
        let f = format!("(fn f ((a {ty}) (b {ty})) {ty} ({op} a ");
        traps(&format!("{f}b)) (print (f {a} {b}))"), "", "R_OVERFLOW");
        traps(&format!("{f}{b})) (print (f {a} 0))"), "", "R_OVERFLOW");
    }
    rejects("(print (+! 1.5 2.5))", "E_TYPE");
    rejects("(print (/! 1 2))", "E_ARITY");
}

#[test]
fn branches_that_leave_fit_any_type() {
    let all = "(result Num i64)
        (fn sign ((x i64)) i64 (cond ((< x 0) (return -1)) ((== x 0) (return 0)) (else (return 1))))
        (fn first ((b (ro u64))) u64 (for x b (if (> x 2) (return x) 0)) (exit 3))
        (fn spin ((n u64)) u64 (var i 0) (while true (+= i 1) (if (>= i n) (return i))))
        (fn pick ((t (ro u8))) i64 (let r (parse Num t)) (if (is_ok r) (unwrap r) (return -7)))
        (print (sign -5) (sign 0) (sign 9) (spin 4) (pick \"12\") (pick \"x\"))
        (buf b u64 4) (put b 2 9) (var k (first b))
        (if (== k 1) 0 (set k 5)) (if (== k 5) (+= k 1) 0) (cond ((== k 6) (+= k 1)) (else 0))
        (let q (cond ((== k 9) (exit 1)) ((== k 7) 70) (else (exit 2))))
        (let y (if (== k 7) (+ (if (> k 7) (exit 9) 2.5) 1) (exit 9)))
        (print k q (fixed y 1)) (put b 2 1) (print (first b))";
    let o = Program::new(all).all(b"", &[]);
    assert_eq!(String::from_utf8_lossy(&o.stdout), "-101412-7\n7703.5\n");
    assert_eq!(o.status.code(), Some(3));
    rejects("(if true 0 (+ 1 2)) (print 1)", "E_UNUSED");
    rejects("(cond (true 1) (else 2)) (print 1)", "E_UNUSED");
    rejects("(fn f () u64 (while true (break))) (print (f))", "E_TYPE");
}

#[test]
fn parameters_of_unreachable_code_leave_the_others_alone() {
    prints(
        "(result R i64)
         (fn f ((a i64) (b u8)) u64
           (print (do (let r (parse R \"1.5\")) a))
           (print (cond ((return 28) 2) (else 1)))
           (if (== b 69) 2 1))
         (fn g ((a u64) (b f64) (c f64)) u64
           (print (do (let r (parse R \"1.5\")) b))
           (print (cond ((return a) 2) (else 1)))
           (if (== c 69.0) 2 1))
         (print (f 10 255) \" \" (g 10 2.5 7.5))",
        "",
        "10\n2.5\n28 10\n",
    );
}

#[test]
fn definitions_can_follow_statements() {
    prints(
        "(let k 3) (print (f k)) (struct P (x i64)) (fn f ((x u64)) u64 (+ x 1))
         (print (field (g) x)) (fn g () P (new P 1)) (test t (== (f 1) 2)) (print k)",
        "",
        "4\n1\n3\n",
    );
    let hidden = "(let k 3) (fn f () u64 k) (print (f))";
    let o = larp(&["check", "-"], hidden.as_bytes());
    assert!(String::from_utf8_lossy(&o.stderr).contains("pass it as a parameter"));
    let r = serve(&[
        json!({"op":"open","reply":"brief","source":"(print (f 1)) ; one\n(fn f ((x u64)) u64 x)\n(print 2)\n(test t true)\n(print 3)"}),
        json!({"op":"apply","edits":[{"put":"(fn f ((x u64)) u64 (+ x 7)) (struct S (x u8)) (fn g () u64 5)"}],"run":{}}),
        json!({"op":"apply","edits":[{"script":"(print (g))"}],"run":{}}),
        json!({"op":"get"}),
    ]);
    assert_eq!(r[1]["result"]["run"]["stdout"], "8\n2\n3\n", "{r:?}");
    assert_eq!(r[2]["result"]["run"]["stdout"], "5\n", "{r:?}");
    let text = r[3]["result"]["source"].as_str().unwrap();
    assert!(
        !text.contains("(print 2)") && text.contains("(test t true)"),
        "{text}"
    );
}

#[test]
fn layout_points_at_the_wrong_parenthesis() {
    let spare = "(fn f ((x u64)) u64\n  (for i 0 x\n    (print i)))\n  (+ x 1))\n(print (f 1))\n";
    let missing =
        "(fn f ((x u64)) u64\n  (for i 0 x\n    (print i))\n  (+ x 1)\n(print (f 1))\n(print 2)";
    for (src, line) in [(spare, "line 3"), (missing, "line 4")] {
        let o = larp(&["check", "-", "--json"], src.as_bytes());
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let d = &v["diagnostics"][0];
        assert!(d["message"].as_str().unwrap().contains(line), "{d}");
        let at = |k: &str| d["fix"][k].as_u64().unwrap() as usize;
        let mut fixed = src.to_owned();
        fixed.replace_range(
            at("start")..at("end"),
            d["fix"]["replacement"].as_str().unwrap(),
        );
        assert!(
            larp(&["check", "-"], fixed.as_bytes()).status.success(),
            "{fixed}"
        );
    }
}

#[test]
fn copying_and_adding_keys_need_no_binding() {
    prints(
        "(fn f ((b (rw u8))) void (copy \"abc\" b)) (buf b u8 3) (dict d 9) (slot d 3)
         (for i 0 3 (if (> i 1) (slot d i) (f b))) (cond ((> 1 2) (slot d 4)) (else (slot d 9)))
         (if (== (len b) 3) (copy \"x\" b)) (print b (len d))",
        "",
        "xbc3\n",
    );
    rejects("(buf b u8 3) (len b) (print 1)", "E_UNUSED");
    rejects("(if true (+ 1 2) 3) (print 1)", "E_UNUSED");
}

#[test]
fn a_function_wins_over_a_library_name() {
    prints(
        "(fn flush ((x u64)) u64 (+ x 1)) (fn popcnt ((x u64)) u64 (* x 2)) (fn neg ((x u64)) u64 x)
         (var t 0) (for i 0 4 (+= t (popcnt i))) (print (flush t) \" \" (neg 3))",
        "",
        "13 3\n",
    );
    rejects("(fn max ((a u64)) u64 a)", "E_NAME");
}

#[test]
fn absolute_values_and_roots() {
    prints(
        "(let a (sum x (ints i64) x))
         (print (abs a) \" \" (abs (i8 a)) \" \" (abs (f64 a)) \" \" (sqrt (f64 (abs a))) \" \" (sqrt (f32 2)) \" \" (sqrt (f64 a)))",
        "-128",
        "128 -128 128 11.313708498984761 1.4142135 nan\n",
    );
    prints("(fn abs ((x u64)) u64 (+ x 1)) (print (abs 1))", "", "2\n");
    rejects("(print (abs (- 1 2)))", "E_TYPE");
    prints("(print (sqrt 2))", "", "1.4142135623730951\n");
    rejects("(let n 2) (print (sqrt n))", "E_TYPE");
}

#[test]
fn texts_come_apart_into_views() {
    prints(
        "(for l (lines)
           (let name (part l ',' 0))
           (print \"[\" (word l 0) \"][\" (word l 1) \"][\" name \"][\" (part l ',' 2) \"][\" (part (part l ',' 1) ' ' 1) \"]\"))",
        "  a b,c d,e\n\n,,x\ny\n",
        "[a][b,c][  a b][e][d]\n[][][][][]\n[,,x][][][x][]\n[y][][y][][]\n",
    );
    prints(
        "(let t \"k=v\") (print (text_eq (part t '=' 1) \"v\") (len (part t '=' 18446744073709551615)))
         (buf b u8 3) (let w (word b 0)) (put b 1 ' ') (buf c u8 3) (put c 0 9) (print (len w) (get c 1) (len (word b 1)))",
        "",
        "true0\n301\n",
    );
    traps(
        "(let w (word \"a b\" 1)) (let i (sum (ints))) (print (get w i))",
        "1",
        "R_BOUNDS",
    );
    rejects("(buf b u8 9) (put (word b 0) 0 1)", "E_READONLY");
    rejects("(buf b u32 9) (print (word b 0))", "E_TYPE");
    rejects("(print (part \"a,b\" \",\" 0))", "E_TYPE");
}

#[test]
fn elements_update_in_place() {
    let src = "(buf b u8 3) (buf f bool 9) (buf x f64 2)
        (+= (get b 1) 250) (+= (get b 1) 10) (set (get b 2) 7) (<<= (get b 2) 1)
        (set (get f 8) (not (get f 8))) (set (get (slice x 1 2) 0) 2.5) (*= (get x 1) 2.0)
        (print (get b 0) ' ' (get b 1) ' ' (get b 2) ' ' (get f 8) ' ' (get x 1))";
    prints(&src.replace("' '", "\" \""), "", "0 4 14 true 5\n");
    // The index is evaluated once and the old value is read before the operand.
    prints(
        "(fn next ((n (rw u64))) u64 (+= (get n 0) 1) (get n 0))
         (buf n u64 1) (buf b u64 4) (put b 1 10)
         (-= (get b (next n)) (do (put b 1 99) 3))
         (print (get b 1) \" \" (get n 0))",
        "",
        "7 1\n",
    );
    // Updates can exceed every constant that the program stores.
    prints(
        "(buf b u64 2) (put b 0 3) (for i 0 9 (*= (get b 0) 100)) (print (get b 0))",
        "",
        "3000000000000000000\n",
    );
    traps(
        "(buf b u8 2) (let i (sum (ints))) (+= (get b i) (u8 (/ 1 0)))",
        "2",
        "R_BOUNDS",
    );
    traps(
        "(buf b u8 2) (/= (get b 1) (u8 (sum (ints))))",
        "0",
        "R_ZERO",
    );
    rejects("(buf b u8 2) (+= (get b 2) 1)", "E_BOUNDS");
    rejects("(buf b u8 2) (+= (get b 1) 1.5)", "E_NUMBER");
    rejects("(let t \"abc\") (set (get t 0) 1)", "E_READONLY");
}

#[test]
fn dicts_number_distinct_keys() {
    prints(
        "(dict d 100) (buf n u64 100)
         (for w (words) (+= (get n (slot d w)) 1))
         (for i 0 (len d) (print (key d i) \" \" (get n i)))
         (print (find d \"b\") \" \" (find d \"none\") \" \" (len d))",
        "a b a longer-than-sixteen-bytes \u{e9} b a longer-than-sixteen-byteS\n",
        "a 3\nb 2\nlonger-than-sixteen-bytes 1\n\u{e9} 1\nlonger-than-sixteen-byteS 1\n1 5 5\n",
    );
    // An integer key is its value in 64 bits, and the empty text is a key.
    prints(
        "(dict d 8)
         (print (slot d (i32 -1)) (slot d 1) (slot d (i8 -1)) (slot d (u8 1)) (slot d \"\") (slot d \"\"))
         (let k (key d 0)) (print (len k) \" \" (get k 7) \" \" (len d))",
        "",
        "010122\n8 255 3\n",
    );
    // Every declaration starts empty, also in a loop and a reused function.
    prints(
        "(fn f ((n u64)) u64 (dict d 64) (for i 0 n (let s (slot d (% i 50))) (assert (== s (% i 50)))) (len d))
         (for i 0 3 (dict d 2) (print (len d) (slot d i) (len d))) (print (f 70) \" \" (f 3))",
        "",
        "001\n001\n001\n50 3\n",
    );
    traps(
        "(dict d 2) (for w (words) (slot d w))"
            .replace("(slot d w)", "(print (slot d w))")
            .as_str(),
        "a b a c",
        "R_DICT",
    );
    traps(
        "(dict d 9 3) (for w (words) (print (slot d w)))",
        "ab c ab d",
        "R_DICT",
    );
    traps(
        "(dict d 2) (let a (slot d 1)) (print a (key d (+ a 1)))",
        "",
        "R_BOUNDS",
    );
    // A function can still be called slot.
    prints(
        "(fn slot ((a u64) (b u64)) u64 (+ a b)) (print (slot 1 2))",
        "",
        "3\n",
    );
    rejects("(dict d 0)", "E_LENGTH");
    rejects("(dict d 2000000000)", "E_LENGTH");
    rejects("(dict d 4) (print (slot d 1.5))", "E_TYPE");
    rejects("(dict d 4) (let e d)", "E_BUFFER");
    rejects("(buf b u32 4) (dict d 4) (print (slot d b))", "E_TYPE");
    rejects(
        "(dict d 4) (let a (slot d 1)) (put (key d a) 0 1)",
        "E_READONLY",
    );
}

#[test]
fn sorting_uses_a_total_order() {
    prints(
        "(buf b f64 5) (put b 0 (/ 0.0 0.0)) (put b 1 0.0) (put b 2 -0.0) (put b 3 -1.5) (put b 4 9.0) (sort b)
         (for x b (print x)) (buf s i8 3) (put s 0 5) (put s 1 -5) (sort (slice s 0 2)) (for x s (print x))",
        "",
        "-1.5\n-0\n0\n9\nnan\n-5\n5\n0\n",
    );
}

#[test]
fn arguments_arrive_unchanged() {
    let p = Program::new("(for i 0 (arg_count) (print (len (arg i)) \" \" (arg i)))");
    let args = [
        "plain",
        "",
        "two words",
        "q\"uote",
        "back\\",
        "both\\\"x",
        "ä€😀",
    ];
    let o = p.all(b"", &args);
    let expected: String = args.iter().map(|a| format!("{} {a}\n", a.len())).collect();
    assert_eq!(String::from_utf8_lossy(&o.stdout), expected);
    let o = Program::new("(print (arg 2))").all(b"", &["a", "b"]);
    assert!(o.stderr.starts_with(b"R_BOUNDS@"), "{o:?}");
    rejects("(fn f () u64 (!) (arg_count))", "E_EFFECT");
}

#[test]
fn index_is_checked_before_the_value() {
    traps(
        "(buf b u8 4) (for i 9 10 (put b i (u8 (/ 1 0))))",
        "",
        "R_BOUNDS",
    );
}

#[test]
fn every_body_reports_its_own_error() {
    let src = "(fn a () u64 (+ 1 x)) (fn b ((count_all u64)) u64 (+ count_al 1)) (print (b 1 2))";
    let o = larp(&["check", "-", "--json"], src.as_bytes());
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    let d = v["diagnostics"].as_array().unwrap();
    assert_eq!(d.len(), 3, "{v}");
    assert_eq!(d[1]["similar"], "count_all");
    assert_eq!(d[1]["fix"]["replacement"], "count_all");
    assert_eq!(d[2]["usage"], "(b (count_all u64)) -> u64");
}

#[test]
fn standard_import_from_stdin_and_serve() {
    let src = r#"(import "std/time") (print (time_ms))"#;
    let out = larp(&["check", "-", "--json"], src.as_bytes());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let dup = r#"(import "std/time") (fn time_ms () i64 0)"#;
    let r = serve(&[
        json!({"op":"check","source":src}),
        json!({"op":"check","source":dup}),
        json!({"op":"run","source":src,"run":{}}),
        json!({"op":"check","source":"(print (time_ms))"}),
    ]);
    for v in [&report, &r[0]["result"]] {
        assert_eq!(v["functions"][0]["effects"], json!(["out", "time"]), "{v}");
        assert_eq!(
            v["libraries"],
            json!({"kernel32.dll":["GetSystemTimePreciseAsFileTime"]})
        );
    }
    let d = &r[1]["diagnostics"][0];
    assert_eq!(d["code"], "E_DUP");
    assert_eq!(d["start"], dup.find("time_ms").unwrap());
    assert_eq!(r[2]["result"]["call"], "GetSystemTimePreciseAsFileTime");
    let d = &r[3]["diagnostics"][0];
    assert_eq!(d["code"], "E_FN");
    assert!(
        d["message"]
            .as_str()
            .unwrap()
            .contains(r#"add (import "std/time")"#),
        "{d}"
    );
}

#[test]
fn small_forms_and_edge_cases() {
    prints(
        r#"(result R i64)
           (assert (is_err (err R 1)))
           (assert (not (is_err (ok R 1))))
           (assert (== (clamp 15 0 10) 10))
           (assert (== (clamp -5 0 10) 0))
           (assert (== (clamp 5 0 10) 5))
           (assert (== (clamp 1.5 0.0 1.0) 1.0))
           (assert (== (min 5) 5))
           (assert (== (max 5) 5))
           (assert (and))
           (assert (not (or)))
           (assert (and true))
           (assert (not (or false)))
           (buf b u16 4)
           (put b 0 1) (put b 3 2)
           (zero b)
           (assert (== (sum b) 0))
           (print "ok")"#,
        "",
        "ok\n",
    );
}

#[test]
fn typed_let_and_var_are_short_forms() {
    prints(
        "(var n u64 0) (let x i64 -5) (let f f64 1.5)
         (fn g () u64 (var a u64 2) (let b u64 3) (+ a b))
         (assert (== n 0)) (assert (== x -5)) (assert (== f 1.5))
         (assert (== (g) 5)) (print \"ok\")",
        "",
        "ok\n",
    );
    rejects("(let x u64 1 2)", "E_ARITY");
}

#[test]
fn a_long_cycle_of_calls_is_allowed() {
    let n = 200;
    let mut src = String::new();
    for i in 0..n {
        src.push_str(&format!(
            "(fn g{i} ((x u64)) u64 (if (== x 0) {i} (g{} (- x 1))))\n",
            (i + 1) % n
        ));
    }
    src.push_str(&format!("(print (g0 {n}))"));
    prints(&src, "", "0\n");
}

#[test]
fn a_long_chain_of_calls_is_still_limited() {
    let n = 200;
    let mut src = String::new();
    for i in 0..n {
        src.push_str(&format!("(fn h{i} ((x u64)) u64 (h{} x))\n", i + 1));
    }
    src.push_str(&format!("(fn h{n} ((x u64)) u64 x)\n(print (h0 1))"));
    let out = larp(&["check", "-", "--json"], src.as_bytes());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["diagnostics"][0]["code"], "E_LIMIT", "{v}");
    assert!(
        v["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("128"),
        "{v}"
    );
}

#[test]
fn the_text_module() {
    let src = r#"(import "std/text")
(list out u8)
(text_lower "HeLLo, Welt" out)
(assert (text_eq (slice out 0 (len out)) "hello, welt"))
(clear out) (text_upper "aBc" out)
(assert (text_eq (slice out 0 (len out)) "ABC"))
(clear out) (text_trim "  hi  " out)
(assert (text_eq (slice out 0 (len out)) "hi"))
(assert (text_starts "hello" "he"))
(assert (not (text_starts "hello" "lo")))
(assert (text_ends "hello" "lo"))
(assert (not (text_ends "hello" "he")))
(assert (text_has "hello world" "world"))
(assert (not (text_has "hello" "xyz")))
(assert (== (text_find "abcabc" "bc") 1))
(assert (== (text_find "abc" "zz") (len "abc")))
(assert (== (text_find "abc" "") 0))
(assert (text_has "x" ""))
(print "ok")"#;
    prints(src, "", "ok\n");
}

#[test]
fn the_text_helpers() {
    let src = r#"(import "std/text")
(list out u8)
(text_repeat "ab" 3 out)
(assert (text_eq (slice out 0 (len out)) "ababab"))
(clear out) (text_repeat "" 4 out)
(assert (== (len out) 0))
(clear out) (text_repeat "x" 0 out)
(assert (== (len out) 0))
(clear out) (text_pad_left "ab" 5 '-' out)
(assert (text_eq (slice out 0 (len out)) "---ab"))
(clear out) (text_pad_left "abcdef" 3 '-' out)
(assert (text_eq (slice out 0 (len out)) "abcdef"))
(clear out) (text_pad_left "" 2 ' ' out)
(assert (text_eq (slice out 0 (len out)) "  "))
(clear out) (text_pad_right "ab" 5 '-' out)
(assert (text_eq (slice out 0 (len out)) "ab---"))
(clear out) (text_pad_right "abcdef" 3 '-' out)
(assert (text_eq (slice out 0 (len out)) "abcdef"))
(clear out) (text_pad_right "" 2 ' ' out)
(assert (text_eq (slice out 0 (len out)) "  "))
(clear out) (text_replace "a-b-a" "-" "+" out)
(assert (text_eq (slice out 0 (len out)) "a+b+a"))
(clear out) (text_replace "abc" "zz" "x" out)
(assert (text_eq (slice out 0 (len out)) "abc"))
(clear out) (text_replace "aaa" "aa" "b" out)
(assert (text_eq (slice out 0 (len out)) "ba"))
(clear out) (text_replace "abc" "" "x" out)
(assert (text_eq (slice out 0 (len out)) "abc"))
(clear out) (text_replace "" "a" "b" out)
(assert (== (len out) 0))
(clear out) (text_replace "abc" "b" "" out)
(assert (text_eq (slice out 0 (len out)) "ac"))
(assert (== (text_count "aaa" "aa") 1))
(assert (== (text_count "abababa" "aba") 2))
(assert (== (text_count "abc" "zz") 0))
(assert (== (text_count "abc" "") 0))
(assert (== (text_count "" "a") 0))
(assert (text_equal_ignore_case "HeLLo" "hello"))
(assert (not (text_equal_ignore_case "hello" "hell")))
(assert (not (text_equal_ignore_case "hello" "hallo")))
(assert (text_equal_ignore_case "" ""))
(assert (text_equal_ignore_case "ä" "ä"))
(clear out) (text_trim_start "  hi  " out)
(assert (text_eq (slice out 0 (len out)) "hi  "))
(clear out) (text_trim_start "" out)
(assert (== (len out) 0))
(clear out) (text_trim_end "  hi  " out)
(assert (text_eq (slice out 0 (len out)) "  hi"))
(clear out) (text_trim_end "  " out)
(assert (== (len out) 0))
(assert (== (text_index_of_any "hello" "lW") 2))
(assert (== (text_index_of_any "hello" "xyz") (len "hello")))
(assert (== (text_index_of_any "hello" "") (len "hello")))
(assert (== (text_index_of_any "" "a") 0))
(assert (text_has_any "hello" "ol"))
(assert (not (text_has_any "hello" "xyz")))
(assert (not (text_has_any "hello" "")))
(assert (not (text_has_any "" "a")))
(print "ok")"#;
    prints(src, "", "ok\n");
}

#[test]
fn the_list_module() {
    let src = r#"(import "std/list")
(list xs u64)
(for i 1 6 (push xs i))
(assert (== (list_first xs) 1))
(assert (== (list_last xs) 5))
(assert (list_contains xs 3))
(assert (not (list_contains xs 9)))
(assert (== (list_index xs 3) 2))
(assert (== (list_index xs 9) (len xs)))
(assert (== (list_sum xs) 15))
(assert (== (list_min xs) 1))
(assert (== (list_max xs) 5))
(list_reverse xs)
(assert (== (list_first xs) 5))
(assert (== (list_last xs) 1))
(assert (== (get xs 1) 4))
(list_clear xs)
(assert (== (len xs) 0))
(assert (== (list_sum xs) 0))
(list empty u64)
(assert (== (list_sum empty) 0))
(assert (not (list_contains empty 1)))
(assert (== (list_index empty 1) (len empty)))
(list_reverse empty)
(assert (== (len empty) 0))
(list_clear empty)
(assert (== (len empty) 0))
(list one u64)
(push one 7)
(list_reverse one)
(assert (== (list_first one) 7))
(list signed i64)
(push signed 2) (push signed -1) (push signed 4)
(assert (== (list_sum signed) 5))
(assert (== (list_min signed) -1))
(assert (== (list_max signed) 4))
(list floats f64)
(push floats 1.5) (push floats -2.5)
(assert (== (list_sum floats) -1.0))
(assert (== (list_min floats) -2.5))
(assert (== (list_max floats) 1.5))
(buf bs u64 3)
(put bs 0 1) (put bs 1 2) (put bs 2 3)
(list_reverse bs)
(assert (and (== (get bs 0) 3) (== (get bs 2) 1)))
(enum Kind a b)
(list kinds Kind)
(push kinds a) (push kinds b)
(assert (list_contains kinds b))
(assert (== (list_index kinds b) 1))
(print "ok")"#;
    prints(src, "", "ok\n");
}

#[test]
fn empty_list_extremes_trap() {
    for call in ["list_first", "list_last", "list_min", "list_max"] {
        traps(
            &format!(r#"(import "std/list") (list xs u64) (print ({call} xs))"#),
            "",
            "R_BOUNDS",
        );
    }
}

#[test]
fn assertions_compare_two_values() {
    prints(
        "(assert_eq 1 1) (assert_ne 1 2) (let x 3) (assert_eq x 3) (print \"ok\")",
        "",
        "ok\n",
    );
    traps("(assert_eq 1 2)", "", "R_ASSERT_EQ");
    traps("(assert_ne 1 1)", "", "R_ASSERT_NE");
}

#[test]
fn the_json_module() {
    let src = r#"(import "std/json")
(list ns Json)
(list out u8)
(for line (lines)
  (clear out)
  (if (not (json_parse line ns)) (do (print "invalid") (continue)))
  (let user (json_find line ns 0 "user"))
  (let named (json_text line ns (json_find line ns user "na\"me") out))
  (print (json_count ns 0) " " named " " out)
  (let age (json_i64 line ns (json_find line ns user "age")))
  (if (is_ok age) (print (unwrap age)))
  (let second (json_item ns (json_find line ns 0 "all") 1))
  (if (< second (len ns))
    (print (unwrap (json_f64 line ns second)) " " (get ns second next)))
  (clear out)
  (json_append out (slice line 0 (min (len line) 9)))
  (print out))"#;
    let input = r#"{"user":{"na\u0022me":"\ud83d\ude00\n","age":1,"age":-7}}
{"all":[[1,{}],2.5e1]}
["\\",	3]
[1,2,]
[01]
"a
"#;
    let output = r#"1 true 😀

-7
"{\"user\":{"
1 false 
25 7
"{\"all\":[["
2 false 
"[\"\\\\\",\u00093]"
invalid
invalid
invalid
"#;
    prints(src, input, output);
}

#[test]
fn moments_as_text() {
    let src = r#"(import "std/time")
(list out u8)
(for line (lines)
  (clear out)
  (let r (time_read line))
  (if (not (is_ok r)) (do (print "bad") (continue)))
  (assert (time_text (unwrap r) out))
  (print (unwrap r) " " out))
(assert (not (time_text 253402300800000 out)))"#;
    for (text, expected) in [
        ("1970-01-01", "0 1970-01-01T00:00:00.000Z"),
        ("0001-01-01", "-62135596800000 0001-01-01T00:00:00.000Z"),
        (
            "2024-02-29T23:59:59.9996",
            "1709251199999 2024-02-29T23:59:59.999Z",
        ),
        (
            "2000-03-01 00:30+01:00",
            "951867000000 2000-02-29T23:30:00.000Z",
        ),
        (
            "9999-12-31T23:59:59.999Z",
            "253402300799999 9999-12-31T23:59:59.999Z",
        ),
        ("2023-02-29", "bad"),
        ("2023-04-31", "bad"),
        ("2023-13-01", "bad"),
        ("2023-1-01", "bad"),
        ("2023-01-01T24:00", "bad"),
        ("2023-01-01T10:00:00.", "bad"),
        ("2023-01-01T10:00+1:00", "bad"),
        ("2023-01-01T10:00Zx", "bad"),
    ] {
        prints(src, text, &format!("{expected}\n"));
    }
}

#[test]
fn modules_keep_their_declarations_to_themselves() {
    rejects(r#"(import "std/file") (print (_file_error))"#, "E_FN");
    rejects(
        r#"(import "std/time") (print (parallel_sum _time_sleep 0 4))"#,
        "E_FN",
    );
    let src = r#"(import "std/file") (let _ (file_remove "x"))"#;
    let out = larp(&["check", "-", "--json"], src.as_bytes());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["functions"][0]["effects"], json!(["fs"]), "{v}");
}

#[test]
fn standard_import_from_a_local_module() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.larp");
    std::fs::write(&file, r#"(import "lib.larp") (print (now))"#).unwrap();
    std::fs::write(
        dir.path().join("lib.larp"),
        r#"(import "std/time") (fn now () i64 (! time) (time_ms))"#,
    )
    .unwrap();
    let out = larp(&["check", file.to_str().unwrap(), "--json"], b"");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["libraries"],
        json!({"kernel32.dll":["GetSystemTimePreciseAsFileTime"]}),
        "{v}"
    );
}

#[test]
fn serve_replaces_and_drops_library_declarations() {
    let import = r#"(import "std/time")"#;
    let decl = r#"(extern "a.dll" (f () u32))"#;
    let replacement = r#"(extern "a.dll" (f () i32))"#;
    for (src, put, drop) in [
        (
            format!("{decl} {import} (print (f))"),
            replacement,
            "std/time",
        ),
        (format!("{decl} (print 1)"), import, "a.dll"),
    ] {
        let open = json!({"op":"open","source":src});
        let rev = serve(std::slice::from_ref(&open))[0]["result"]["rev"].clone();
        let r = serve(&[
            open,
            json!({"op":"apply","base":rev,"edits":[{"put":put},{"drop":drop}]}),
            json!({"op":"get"}),
        ]);
        assert_eq!(r[1]["ok"], true, "{r:?}");
        let edited = r[2]["result"]["source"].as_str().unwrap();
        assert!(edited.contains(put) && !edited.contains(drop), "{edited}");
    }
}

#[test]
fn an_error_in_an_import_names_that_file() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.larp");
    let lib = dir.path().join("lib.larp");
    std::fs::write(&main, "(import \"lib.larp\")\n(print (sq 3))").unwrap();
    for (text, code, line) in [
        ("(fn sq ((x u64)) u64\n  (* x y))", "E_NAME", 2),
        ("\u{feff}; note\n(fn sq ((x u64)) u64 (* x x)", "E_PAREN", 2),
    ] {
        std::fs::write(&lib, text).unwrap();
        let o = larp(&["check", main.to_str().unwrap(), "--json"], b"");
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let d = &v["diagnostics"][0];
        assert_eq!(
            (d["code"].as_str(), d["line"].as_u64()),
            (Some(code), Some(line)),
            "{v}"
        );
        assert!(d["file"].as_str().unwrap().ends_with("lib.larp"), "{v}");
    }
    std::fs::write(&lib, "(fn sq ((x u64)) u64 (* x x))").unwrap();
    std::fs::write(&main, "(import \"lib.larp\")\n(print (sq 3 4))").unwrap();
    let o = larp(&["check", main.to_str().unwrap(), "--json"], b"");
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["diagnostics"][0]["line"], 2);
    assert!(v["diagnostics"][0]["file"].is_null());
}

fn serve(requests: &[Value]) -> Vec<Value> {
    let lines: String = requests.iter().map(|r| format!("{r}\n")).collect();
    let o = larp(&["serve"], lines.as_bytes());
    let replies: Vec<Value> = String::from_utf8(o.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), requests.len());
    replies
}

const PAIR: &str = "(fn scale ((x u64)) u64 (* x 3))\r\n; größer\r\n(fn total ((a u64) (b u64)) u64 (+ (scale a) (scale b)))\r\n(print (total 1 2))";

#[test]
fn several_edits_apply_together_or_not_at_all() {
    let open = serve(&[json!({"id":1,"op":"open","source":PAIR,"reply":"brief"})]);
    let rev = open[0]["result"]["rev"].as_str().unwrap().to_owned();
    let wide = json!({"put":"(fn scale ((x u64) (k u64)) u64 (* x k))"});
    let calls = json!({"put":"(fn total ((a u64) (b u64)) u64 (+ (scale a 3) (scale b 3)))"});
    let both = json!({"id":3,"op":"apply","base":rev,"edits":[wide, calls],"run":{"stdin":""}});
    let r = serve(&[
        json!({"id":1,"op":"open","source":PAIR,"reply":"brief"}),
        json!({"id":2,"op":"apply","base":rev,"edits":[wide]}),
        both.clone(),
        both,
        json!({"id":5,"op":"apply","base":rev,"edits":[{"drop":"scale"}]}),
        json!({"id":6,"op":"get"}),
    ]);
    assert_eq!(r[1]["diagnostics"][0]["code"], "E_ARITY", "{}", r[1]);
    assert_eq!(r[2]["ok"], true, "{}", r[2]);
    assert_eq!(r[2]["result"]["run"]["stdout"], "9\n");
    // A repeated request has the same answer and no second effect.
    assert_eq!(r[2]["result"], r[3]["result"]);
    assert_eq!(r[4]["diagnostics"][0]["code"], "E_STALE");
    let source = r[5]["result"]["source"].as_str().unwrap();
    assert!(
        source.contains("; größer\r\n") && source.contains("(scale b 3)"),
        "{source}"
    );
}

#[test]
fn limits_persist_and_unknown_fields_fail() {
    let r = serve(&[
        json!({"op":"open","source":"(fn f () u64 1) (print (f))","max_storage":64}),
        json!({"op":"apply","edits":[{"put":"(fn f () u64 (buf b u8 9000) (len b))"}]}),
        json!({"op":"check","source":"(print 1)","max_byte":0}),
        json!({"op":"apply","edits":[{"put":"(fn f () u64 (g)) (fn g () u64 (f 1))"}]}),
        json!({"op":"apply","edits":[{"drop":"f"}]}),
        json!({"op":"apply","edits":[{"put":"(fn f () u64 2)"},{"drop":"f"}]}),
        json!({"op":"get"}),
    ]);
    let codes: Vec<_> = r
        .iter()
        .map(|r| r["diagnostics"][0]["code"].as_str().unwrap_or("-"))
        .collect();
    assert_eq!(
        codes[..6],
        [
            "-",
            "E_STORAGE",
            "E_REQUEST",
            "E_ARITY",
            "E_FN",
            "E_REQUEST"
        ]
    );
    assert!(
        r[2]["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("max_byte")
    );
    assert_eq!(r[6]["result"]["source"], "(fn f () u64 1) (print (f))");
}

#[test]
fn evaluation_is_bounded_and_names_what_it_declines() {
    let run = |src: &str, run: Value| json!({"op":"run","source":src,"run":run});
    let r = serve(&[
        run(
            "(print (count x (ints) (>= x 200)))",
            json!({"stdin":"199 200 200 201"}),
        ),
        run("(var i 0) (while true (+= i 1))", json!({})),
        run("(print 42) (print (/ 1 0))", json!({})),
        run("(print (+ (if false (u8 1) 255) 1))", json!({})),
        run("(buf b u8 32) (random_bytes b)", json!({})),
        run("(for i 0 1000000 (print i))", json!({"max_output":100})),
        run("(print (arg 0))", json!({"args":["x y"]})),
    ]);
    let r: Vec<&Value> = r.iter().map(|r| &r["result"]).collect();
    assert_eq!(
        (&r[0]["status"], &r[0]["stdout"]),
        (&json!("exited"), &json!("3\n"))
    );
    assert_eq!(r[1]["status"], "fuel");
    assert_eq!(
        (&r[2]["stdout"], &r[2]["exit"]),
        (&json!("42\n"), &json!(101))
    );
    assert_eq!(r[3]["stdout"], "0\n");
    assert_eq!(
        (&r[4]["status"], &r[4]["op"]),
        (&json!("declined"), &json!("random_bytes"))
    );
    assert_eq!(r[5]["status"], "output");
    assert_eq!(r[6]["stdout"], "x y\n");
}

#[test]
fn an_edit_shows_the_smallest_changed_result() {
    let scale = "(fn scale ((x u64)) u64 (* x 3))";
    let total = "(fn total ((a u64) (b u64)) u64 (+ (scale a) (scale b)))";
    let div = "(fn div ((a i32) (b i32)) i32 (if (== b 0) 0 (/ a b)))";
    let show = "(fn show ((x u64)) void (print x))";
    let diff = |text: &str| json!({"op":"apply","diff":true,"edits":[{"put":text}]});
    let r = serve(&[
        json!({"op":"open","reply":"brief","source":format!("{scale}{total}{div}{show}(print (total 1 2))")}),
        diff("(fn scale ((x u64)) u64 (+ x (+ x x)))"),
        diff("(fn scale ((x u64)) u64 (if (> x 9000) 0 (* x 3)))"),
        diff("(fn div ((a i32) (b i32)) i32 (/ a b))"),
        diff("(fn show ((x u64)) void (print x x))"),
        diff("(fn div ((a i32)) i32 a)"),
        diff("(fn div ((a i32)) i32 (var i a) (while (== a 7) (set i a)) a)"),
    ]);
    let d: Vec<&Value> = r.iter().map(|r| &r["result"]["diff"]).collect();
    assert!(d[1]["scale"]["same"].as_u64().unwrap() > 50);
    assert!(d[1].get("total").is_none());
    for (key, want) in [
        ("args", json!(["9001"])),
        ("old", json!("27003")),
        ("new", json!("0")),
    ] {
        assert_eq!(d[2]["scale"][key], want);
    }
    assert!(d[2]["total"]["old"].is_string());
    assert_eq!(d[3]["div"]["new"], "R_ZERO");
    assert_eq!(d[4]["show"]["skipped"], "uses out");
    assert_eq!(d[5]["div"]["skipped"], "signature changed");
    assert!(d[6]["div"]["new"].as_str().unwrap().contains("steps"));
}

#[test]
fn files_compare_and_observed_results_become_tests() {
    let old = Program::new("(fn f ((x u8)) u8 (if (> x 200) 1 2)) (fn gone () u64 1) (print 1)");
    let new = Program::new("(fn f ((x u8)) u8 (if (>= x 200) 1 2)) (print 1)");
    let path = |p: &Program| p.0.path().to_str().unwrap().to_owned();
    let o = larp(&["diff", &path(&old), &path(&new)], b"");
    let text = String::from_utf8(o.stdout).unwrap();
    assert!(text.contains("(f 200) was 2, now 1"), "{text}");
    assert!(text.contains("gone  not compared, removed"), "{text}");
    assert_eq!(o.status.code(), Some(1));
    assert!(
        larp(&["diff", &path(&old), &path(&old)], b"")
            .status
            .success()
    );

    let tests = larp(&["gentests", &path(&old)], b"").stdout;
    let tests = String::from_utf8(tests).unwrap();
    let with = |f: &str| larp(&["test", "-"], format!("{f}\n{tests}").as_bytes());
    let gone = "(fn gone () u64 1)";
    assert!(
        with(&format!("(fn f ((x u8)) u8 (if (> x 200) 1 2)) {gone}"))
            .status
            .success()
    );
    assert!(
        !with(&format!("(fn f ((x u8)) u8 (if (> x 201) 1 2)) {gone}"))
            .status
            .success()
    );
}

#[test]
fn parts_have_their_own_storage_and_know_their_place() {
    // More parts than elements, buffers, lists, dicts, recursion, second
    // results of services and more calls than threads.
    let src = r#"
        (result Number u64)
        (fn down ((n u64) (xs (list u64))) u64
          (buf b u8 64) (put b (% n 64) 1) (push xs n)
          (if (== n 0) (len xs) (+ (u64 (get b (% n 64))) (down (- n 1) xs))))
        (fn work ((out (rw u64)) (names (ro u8)) (add u64) (at u64)) void
          (if (== (len out) 0) (return))
          (dict d) (list xs u64)
          (for i 0 500 (slot d (word names (% i 5))))
          (let size (len (key d (% at 5))))
          (let n (unwrap (parse Number (part "10,20,30" ',' (% at 3)))))
          (put out 0 (+ (* 1000 (+ n size)) (down at xs) add)))
        (buf out u64 12)
        (parallel 64 work out "a bb ccc dddd e" 7)
        (for x out (print x))
        (for i 0 200 (parallel 3 work (slice out 1 4) "a b c d e" i))
        (print (get out 1) " " (get out 2) " " (get out 3) " " (get out 4))
        (fn own ((i u64)) u64 (buf t u64 9) (put t (% i 9) i) (sum t))
        (print (parallel_sum own 5 105 7) " " (parallel_sum own 9 9))"#;
    let first = (0..12).map(|at| {
        let size = [1, 2, 3, 4, 1][at % 5];
        let n = [10, 20, 30][at % 3];
        1000 * (n + size) + 2 * at + 1 + 7
    });
    let mut expected: String = first.map(|v| format!("{v}\n")).collect();
    expected += "11200 21202 31204 21016\n";
    expected += &format!("{} 0\n", (5..105).sum::<u64>());
    prints(src, "", &expected);
}

#[test]
fn the_first_part_that_traps_ends_the_program() {
    // Part 1 takes longer than the others that trap.
    let src = "(fn late ((part (rw u8)) (at u64)) void
          (if (== at 1) (do (var n 0) (while (< n 30000000) (+= n (+ 1 (& n 1)))) (assert (== n 0))))
          (if (>= at 2) (put part 9 1)))
        (buf xs u8 4) (print 1) (parallel 4 late xs) (print 2)";
    let o = Program::new(src).all(b"", &[]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.starts_with("R_ASSERT@"), "{err}");
    assert_eq!(o.stdout, b"1\n");
    for n in ["(- (len xs) 1)", "(+ 64 (len xs))"] {
        let f = "(fn f ((part (rw u8)) (at u64)) void (put part 0 1)) (buf xs u8 1)";
        traps(&format!("{f} (parallel {n} f xs)"), "", "R_BOUNDS");
    }
}

#[test]
fn has_swap_first_last_inc_and_dec() {
    let src = r#"
        (struct P (x i64) (y i64))
        (enum E one two)
        (buf b u8 5)
        (put b 2 7)
        (print (has b 7) " " (has b 9) " " (has (slice b 0 2) 7))
        (swap b 0 2)
        (print (get b 0) " " (get b 2) " " (first b) " " (last b))
        (print (first "abc") " " (last "abc"))
        (list xs u8)
        (push xs 1) (push xs 2)
        (swap xs 0 1)
        (print (first xs) " " (last xs))
        (buf ps P 2)
        (put ps 0 (new P 1 2))
        (put ps 1 (new P 3 4))
        (swap ps 0 1)
        (print (field (first ps) x) " " (field (last ps) y))
        (buf qs P 2)
        (put qs 0 (new P 4 5))
        (inc (field (get qs 0) x))
        (dec (field (get qs 0) y))
        (print (field (get qs 0) x) " " (field (get qs 0) y))
        (buf es E 2)
        (put es 0 one) (put es 1 two)
        (print (has es two) " " (first es))
        (swap es 0 1)
        (print (last es) " " (has es one))
        (buf bs bool 3)
        (put bs 0 true) (put bs 1 false) (put bs 2 true)
        (swap bs 0 1)
        (print (get bs 0) " " (get bs 1) " " (first bs) " " (last bs))
        (var n 5)
        (inc n) (dec n) (inc n)
        (print n)
        (var z (i8 127))
        (inc z)
        (print z)
        (var f (f32 1.5))
        (inc f) (dec f) (inc f)
        (print (fixed f 2))
        (var p (new P 10 20))
        (inc (field p x)) (dec (field p y))
        (print (field p x) " " (field p y))
        (buf c u8 2)
        (inc (get c 1)) (dec (get c 0))
        (print (get c 1) " " (get c 0))
        (buf d u8 3)
        (put d 0 1) (put d 1 2) (put d 2 3)
        (swap d 0 2)
        (print (first d) " " (last d))
    "#;
    let expected = "\
true false false
7 0 7 0
97 99
2 1
3 2
5 4
true one
one true
false true false true
6
-128
2.50
11 19
1 255
3 1
";
    prints(src, "", expected);
    traps("(buf b u8 1) (print (first (slice b 0 0)))", "", "R_BOUNDS");
    traps("(buf b u8 1) (print (last (slice b 0 0)))", "", "R_BOUNDS");
    traps("(buf b u8 2) (var i 2) (swap b i 0)", "", "R_BOUNDS");
    traps("(buf b u8 2) (var j 2) (swap b 0 j)", "", "R_BOUNDS");
    traps("(buf b u8 2) (var j 3) (swap b 1 j)", "", "R_BOUNDS");
    rejects("(buf b u8 2) (swap b 0 2)", "E_BOUNDS");
    rejects("(buf b u8 2) (has b true)", "E_TYPE");
    rejects("(struct P (x i64)) (buf b P 2) (has b (new P 1))", "E_TYPE");
    rejects("(buf b u8 2) (inc b)", "E_MUT");
    rejects("(let n 5) (inc n)", "E_MUT");
    rejects("(var n true) (inc n)", "E_TYPE");
    rejects("(var n 5) (inc (field n x))", "E_TYPE");
    rejects("(buf b u8 2) (swap b true 0)", "E_TYPE");
    rejects("(fn f ((b (ro u8))) void (swap b 0 1))", "E_READONLY");
}

#[test]
fn unwrap_or_keeps_the_payload_or_the_fallback() {
    let src = r#"
        (struct P (x i64) (y i64))
        (result Num i64)
        (result Rp P)
        (fn show ((r Num)) i64 (unwrap_or r -1))
        (print (show (ok Num 7)) " " (show (err Num 3)))
        (print (unwrap_or (parse Num "12") 0) " " (unwrap_or (parse Num "x") 9))
        (let r (parse Num "bad"))
        (print (unwrap_or r 5) " " (is_err r))
        (var count 0)
        (print (unwrap_or (ok Num 4) (do (inc count) 0)) " " count)
        (print (unwrap_or (err Num 0) (do (inc count) 2)) " " count)
        (print (field (unwrap_or (ok Rp (new P 3 4)) (new P 0 0)) x) " "
               (field (unwrap_or (err Rp 7) (new P 5 6)) y))
    "#;
    let expected = "\
7 -1
12 9
5 true
4 0
2 1
3 6
";
    prints(src, "", expected);
    rejects("(unwrap_or 5 1)", "E_TYPE");
    rejects("(result Num i64) (unwrap_or (ok Num 1) true)", "E_TYPE");
}

#[test]
fn parts_share_nothing_that_one_of_them_writes() {
    let f = "(fn f ((part (rw u8)) (x (ro u8)) (at u64)) void (put part 0 (get x 0)))";
    let main = "(buf a u8 8) (buf b u8 8)";
    rejects(&format!("{f} {main} (parallel 2 f a a)"), "E_ALIAS");
    rejects(&format!("{f} {main} (parallel 2 f a)"), "E_ARITY");
    rejects(&format!("{f} {main} (parallel 65 f a b)"), "E_LENGTH");
    rejects(&format!("{f} {main} (parallel 2 f \"a\" b)"), "E_READONLY");
    for (params, body, code) in [
        (
            "(part (rw u8)) (other (rw u8)) (at u64)",
            "(return)",
            "E_TYPE",
        ),
        (
            "(part (rw u8)) (other (list u8)) (at u64)",
            "(return)",
            "E_TYPE",
        ),
        ("(part (ro u8)) (at u64)", "(return)", "E_TYPE"),
        ("(part (rw u8)) (at u8)", "(return)", "E_TYPE"),
        ("(part (rw u8)) (at u64)", "(print at)", "E_EFFECT"),
        ("(part (rw u8)) (at u64)", "(parallel 2 f part)", "E_EFFECT"),
        ("(part (rw u8)) (at u64)", "(exit 1)", "E_EFFECT"),
    ] {
        let g = "(fn f ((part (rw u8)) (at u64)) void (put part 0 1))";
        let src = format!("{g} (fn g ({params}) void {body}) {main} (parallel 2 g a)");
        rejects(&src, code);
    }
}
#[test]
fn the_base64_module() {
    let src = r#"(import "std/base64")
(fn same ((b (ro u8)) (text (ro u8))) bool (text_eq b text))
(list out u8)
(clear out) (base64_encode "" out)
(assert (same out ""))
(clear out) (base64_encode "f" out)
(assert (same out "Zg=="))
(clear out) (base64_encode "fo" out)
(assert (same out "Zm8="))
(clear out) (base64_encode "foo" out)
(assert (same out "Zm9v"))
(clear out) (base64_encode "foob" out)
(assert (same out "Zm9vYg=="))
(clear out) (base64_encode "fooba" out)
(assert (same out "Zm9vYmE="))
(clear out) (base64_encode "foobar" out)
(assert (same out "Zm9vYmFy"))
(clear out) (base64_encode "??" out)
(assert (same out "Pz8="))
(clear out) (base64_encode "fb" out)
(assert (same out "ZmI="))
(clear out) (append out "pre") (base64_encode "f" out)
(assert (same out "preZg=="))
(clear out)
(assert (base64_decode "" out))
(assert (== (len out) 0))
(clear out)
(assert (base64_decode "Zg==" out))
(assert (same out "f"))
(clear out)
(assert (base64_decode "Zm8=" out))
(assert (same out "fo"))
(clear out)
(assert (base64_decode "Zm9v" out))
(assert (same out "foo"))
(clear out)
(assert (base64_decode " Zm 9v\n" out))
(assert (same out "foo"))
(clear out)
(assert (base64_decode "Zg==\r\n" out))
(assert (same out "f"))
(clear out)
(assert (base64_decode "+/8=" out))
(assert (== (len out) 2))
(assert (== (get out 0) (u8 251)))
(assert (== (get out 1) (u8 255)))
(list alphabet u8)
(append alphabet "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/")
(list quad u8)
(list dec u8)
(for i 0 64
  (clear quad)
  (clear dec)
  (let c (get alphabet i))
  (push quad c)
  (push quad c)
  (push quad c)
  (push quad c)
  (assert (base64_decode quad dec))
  (assert (== (len dec) 3))
  (assert (== (get dec 0) (u8 (| (<< i 2) (>> i 4)))))
  (assert (== (get dec 1) (u8 (| (<< (& i 15) 4) (>> i 2)))))
  (assert (== (get dec 2) (u8 (| (<< (& i 3) 6) i)))))
(list bytes u8)
(list enc u8)
(for i 0 256 (push bytes (u8 i)))
(base64_encode bytes enc)
(assert (== (len enc) 344))
(clear dec)
(assert (base64_decode enc dec))
(assert (== (len dec) 256))
(for i 0 256 (assert (== (get dec i) (get bytes i))))
(clear out)
(append out "keep")
(assert (not (base64_decode "A" out)))
(assert (not (base64_decode "AA" out)))
(assert (not (base64_decode "AAA" out)))
(assert (not (base64_decode "Zg=" out)))
(assert (not (base64_decode "Z===" out)))
(assert (not (base64_decode "Zm=9" out)))
(assert (not (base64_decode "Zg===" out)))
(assert (not (base64_decode "Zg=a" out)))
(assert (not (base64_decode "AAAAA" out)))
(assert (not (base64_decode "!" out)))
(assert (not (base64_decode "Zm9v!" out)))
(assert (not (base64_decode "=AAA" out)))
(assert (same out "keep"))
(print "ok")"#;
    prints(src, "", "ok\n");
}

#[test]
fn the_url_module() {
    let src = r#"(import "std/url")
(fn same ((b (ro u8)) (text (ro u8))) bool (text_eq b text))
(list out u8)
(clear out) (url_encode "" out) (assert (== (len out) 0))
(clear out) (url_encode "AZaz09-._~" out) (assert (same out "AZaz09-._~"))
(clear out) (url_encode "a b" out) (assert (same out "a%20b"))
(clear out) (url_encode "a/b?c=d&e+f" out)
(assert (same out "a%2Fb%3Fc%3Dd%26e%2Bf"))
(clear out) (url_encode "é" out) (assert (same out "%C3%A9"))
(list bytes u8)
(list enc u8)
(list dec u8)
(for i 0 256 (push bytes (u8 i)))
(url_encode bytes enc)
(clear dec)
(assert (url_decode enc dec))
(assert (== (len dec) 256))
(for i 0 256 (assert (== (get dec i) (get bytes i))))
(clear out)
(assert (url_decode "" out))
(assert (== (len out) 0))
(clear out)
(assert (url_decode "%20%2f%41" out))
(assert (same out " /A"))
(clear out)
(assert (url_decode "a+b" out))
(assert (same out "a+b"))
(clear out)
(append out "keep")
(assert (not (url_decode "%" out)))
(assert (not (url_decode "%2" out)))
(assert (not (url_decode "%zz" out)))
(assert (not (url_decode "%2g" out)))
(assert (not (url_decode "%0G" out)))
(assert (same out "keep"))
(clear out)
(assert (url_query "http://example.com/p?a=1&b=two&c=" "a" out))
(assert (same out "1"))
(clear out)
(assert (url_query "http://example.com/p?a=1&b=two&c=" "b" out))
(assert (same out "two"))
(clear out)
(assert (url_query "http://example.com/p?a=1&b=two&c=" "c" out))
(assert (== (len out) 0))
(clear out)
(assert (not (url_query "http://example.com/p?a=1&b=two&c=" "nope" out)))
(assert (== (len out) 0))
(clear out)
(assert (url_query "x=1&y=2" "y" out))
(assert (same out "2"))
(clear out)
(assert (url_query "?a=&b=2&&flag&" "a" out))
(assert (== (len out) 0))
(clear out)
(assert (url_query "?a=&b=2&&flag&" "flag" out))
(assert (== (len out) 0))
(clear out)
(assert (url_query "?a=&b=2&&flag&" "b" out))
(assert (same out "2"))
(clear out)
(assert (url_query "?q=a%20b%2Bc" "q" out))
(assert (same out "a b+c"))
(clear out)
(assert (url_query "?q=a+b" "q" out))
(assert (same out "a+b"))
(clear out)
(assert (url_query "?a=1?2" "a" out))
(assert (same out "1?2"))
(clear out)
(assert (url_query "?a%20b=1" "a%20b" out))
(assert (same out "1"))
(clear out)
(assert (not (url_query "?a%20b=1" "a b" out)))
(assert (== (len out) 0))
(clear out)
(assert (url_query "?a=1#frag" "a" out))
(assert (same out "1"))
(clear out)
(assert (url_query "?a=b%23c#f" "a" out))
(assert (same out "b#c"))
(clear out)
(assert (not (url_query "" "a" out)))
(assert (== (len out) 0))
(clear out)
(append out "keep")
(assert (not (url_query "?q=%zz&b=2" "q" out)))
(assert (same out "keep"))
(clear out)
(assert (url_query "?q=%zz&b=2" "b" out))
(assert (same out "2"))
(clear out)
(assert (url_query "?x=1&x=2" "x" out))
(assert (same out "1"))
(clear out)
(append out "pre")
(assert (url_query "?a=1" "a" out))
(assert (same out "pre1"))
(print "ok")"#;
    prints(src, "", "ok\n");
}

#[test]
fn the_csv_module() {
    let src = r#"(import "std/csv")
(fn same ((b (ro u8)) (text (ro u8))) bool (text_eq b text))
(fn pull ((text (ro u8)) (row u64) (col u64) (out (list u8))) bool
  (clear out)
  (csv_read_field text row col out))
(list out u8)
(clear out)
(assert (== (csv_row_count "") 0))
(assert (== (csv_col_count "" 0) 0))
(assert (not (pull "" 0 0 out)))
(assert (== (len out) 0))
(assert (== (csv_row_count "a,b,c\nd,e,f\n") 2))
(assert (== (csv_col_count "a,b,c\nd,e,f\n" 0) 3))
(assert (== (csv_col_count "a,b,c\nd,e,f\n" 1) 3))
(assert (== (csv_col_count "a,b,c\nd,e,f\n" 2) 0))
(assert (pull "a,b,c\nd,e,f\n" 0 0 out))
(assert (same out "a"))
(assert (pull "a,b,c\nd,e,f\n" 0 2 out))
(assert (same out "c"))
(assert (pull "a,b,c\nd,e,f\n" 1 1 out))
(assert (same out "e"))
(clear out)
(append out "keep")
(assert (not (csv_read_field "a,b,c\nd,e,f\n" 0 3 out)))
(assert (same out "keep"))
(assert (not (csv_read_field "a,b,c\nd,e,f\n" 2 0 out)))
(assert (same out "keep"))
(let tricky "\"a,b\",\"say \"\"hi\"\"\"\n\"line1\nline2\",z\n")
(assert (== (csv_row_count tricky) 2))
(assert (pull tricky 0 0 out))
(assert (same out "a,b"))
(assert (pull tricky 0 1 out))
(assert (same out "say \"hi\""))
(assert (pull tricky 1 0 out))
(assert (same out "line1\nline2"))
(assert (pull tricky 1 1 out))
(assert (same out "z"))
(assert (== (csv_col_count tricky 0) 2))
(assert (== (csv_col_count tricky 1) 2))
(let crlf "\"a\r\nb\",c\r\nd,e")
(assert (== (csv_row_count crlf) 2))
(assert (pull crlf 0 0 out))
(assert (same out "a\r\nb"))
(assert (pull crlf 0 1 out))
(assert (same out "c"))
(assert (pull crlf 1 0 out))
(assert (same out "d"))
(assert (pull crlf 1 1 out))
(assert (same out "e"))
(let cr "a,b\rc,d\re\nf")
(assert (== (csv_row_count cr) 4))
(assert (== (csv_col_count cr 2) 1))
(assert (pull cr 3 0 out))
(assert (same out "f"))
(assert (== (csv_row_count "a,b\n") 1))
(assert (== (csv_row_count "a,b") 1))
(assert (== (csv_row_count "\n") 1))
(assert (== (csv_row_count "a\n\n") 2))
(assert (== (csv_row_count "a\n\nb") 3))
(assert (== (csv_col_count "a\n\nb" 1) 1))
(assert (pull "\n" 0 0 out))
(assert (same out ""))
(assert (pull "a\n\nb" 1 0 out))
(assert (same out ""))
(assert (== (csv_col_count "\"\",x" 0) 2))
(assert (pull "\"\",x" 0 0 out))
(assert (same out ""))
(assert (pull "\"\",x" 0 1 out))
(assert (same out "x"))
(assert (== (csv_col_count "a,,b," 0) 4))
(assert (pull "a,,b," 0 1 out))
(assert (same out ""))
(assert (pull "a,,b," 0 3 out))
(assert (same out ""))
(assert (not (pull "a,,b," 0 4 out)))
(assert (== (csv_col_count "a,,b," 1) 0))
(assert (pull "a\"b,c" 0 0 out))
(assert (same out "a\"b"))
(clear out)
(append out "keep")
(assert (not (csv_read_field "\"abc" 0 0 out)))
(assert (same out "keep"))
(assert (not (csv_read_field "\"a\"x,b" 0 0 out)))
(assert (same out "keep"))
(assert (== (csv_row_count "\"abc") 1))
(assert (== (csv_col_count "\"abc" 0) 1))
(assert (pull "ä,€" 0 0 out))
(assert (same out "ä"))
(assert (pull "ä,€" 0 1 out))
(assert (same out "€"))
(assert (== (csv_col_count "ä,€" 0) 2))
(clear out) (csv_escape "" out) (assert (same out ""))
(clear out) (csv_escape "abc" out) (assert (same out "abc"))
(clear out) (csv_escape "a,b" out) (assert (same out "\"a,b\""))
(clear out) (csv_escape "a\"b" out) (assert (same out "\"a\"\"b\""))
(clear out) (csv_escape "a\nb" out) (assert (same out "\"a\nb\""))
(clear out) (csv_escape "a\rb" out) (assert (same out "\"a\rb\""))
(clear out) (csv_escape "a,\"b" out) (assert (same out "\"a,\"\"b\""))
(clear out) (csv_write_field "a,b" out) (assert (same out "\"a,b\""))
(list raw u8)
(list esc u8)
(list back u8)
(clear raw) (append raw "a,\"b\"\n,c")
(clear esc) (csv_escape raw esc)
(clear back)
(assert (csv_read_field esc 0 0 back))
(assert (same back "a,\"b\"\n,c"))
(clear out)
(append out "pre")
(assert (csv_read_field "a,b" 0 1 out))
(assert (same out "preb"))
(print "ok")"#;
    prints(src, "", "ok\n");
}
