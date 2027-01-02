use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Output, Stdio};

fn invoke(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_larp"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let data = input.to_vec();
    let writer = std::thread::spawn(move || pipe.write_all(&data));
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    out
}
fn json(args: &[&str], src: &str) -> Value {
    let o = invoke(args, src.as_bytes());
    assert!(
        o.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], o.status.success(), "{v}");
    v
}
fn check(src: &str) -> Value {
    json(&["check", "-", "--json"], src)
}
fn reject(src: &str, code: &str) {
    let data = check(src);
    assert_eq!(data["diagnostics"][0]["code"], code, "{src}\n{data}");
}
fn run(src: &str) -> Output {
    invoke(&["run", "-"], src.as_bytes())
}

fn frame(v: &Value) -> Vec<u8> {
    let text = v.to_string();
    format!("Content-Length: {}\r\n\r\n{text}", text.len()).into_bytes()
}
fn send_frame(w: &mut impl Write, v: &Value) {
    w.write_all(&frame(v)).unwrap();
    w.flush().unwrap();
}
fn read_frame(r: &mut impl BufRead) -> Value {
    let mut len = None;
    loop {
        let mut line = String::new();
        assert!(r.read_line(&mut line).unwrap() > 0);
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length: ") {
            len = Some(n.trim().parse().unwrap());
        }
    }
    let mut body = vec![0; len.expect("Content-Length")];
    r.read_exact(&mut body).unwrap();
    serde_json::from_slice(&body).unwrap()
}

#[test]
fn disjoint_buffers_reuse_storage_without_aliasing_active_values() {
    let src = "(fn a ((caller (ro u8))) u64
                (buf temp u8 12) (assert (== (sum temp) 0))
                (put temp 0 42) (assert (== (get caller 0) 7)) (sum temp))
               (fn b () u64 (buf flags bool 65) (sum flags))
               (buf live u8 3) (put live 0 7)
               (let saved (do (buf bits bool 32) (put bits 9 true) (sum bits)))
               (do (buf s u8 6) (assert (== (sum s) 0)) (put s 1 255))
               (do (buf clean bool 17) (assert (== (sum clean) 0)))
               (assert (== saved 1))
               (for i 0 3 (assert (== (a live) 42)) (assert (== (b) 0)))
               (print (sum live))";
    let report = check(src);
    // main uses 16 + max(32,6,17) after 80 that the siblings share for max(12,65).
    assert_eq!(report["buffer_bytes"], 135);
    assert_eq!(report["storage_bytes"], 128);
    assert_eq!(
        json(&["check", "-", "--json", "--max-storage", "128"], src)["ok"],
        true
    );
    for (flag, limit, code) in [
        ("--max-storage", "127", "E_STORAGE"),
        ("--max-bytes", "134", "E_BUDGET"),
    ] {
        assert_eq!(
            json(&["check", "-", "--json", flag, limit], src)["diagnostics"][0]["code"],
            code
        );
    }
    let out = run(src);
    assert_eq!(
        out.stdout,
        b"7\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn range_sums_keep_order_scope_and_optimization() {
    let src = "(fn f ((x u64)) u64 (var j 0) (while (< j x) (+= j 1)) j)
        (var n 0)
        (print (sum i (do (+= n 1) n) (do (+= n 10) n) (do (+= n 1) i)))
        (print n)
        (print (sum i 7 3 (/ i 0)))
        (print (sum i 1 30 (f i)))
        (print (sum i 0 4 (sum j 0 i j)))
        (+= n (do (set n 0) 3)) (print n)
        (var byte (u8 255)) (+= byte 1) (print byte)
        (print (sum i 0 3 (do (buf b u8 1) (assert (== (sum b) 0)) (put b 0 1) i)))";
    for flags in [&["run", "-"][..], &["eval", "-"]] {
        let out = invoke(flags, src.as_bytes());
        assert_eq!(
            out.stdout,
            b"55\n21\n0\n435\n4\n24\n0\n3\n",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    reject("(print (sum i 1 4 (> i 3)))", "E_TYPE");
    reject("(let n 3) (+= n 1)", "E_MUT");
    reject("(let t true) (print (sum t))", "E_BUFFER");
    reject("(fn main () i32 0) (print 3)", "E_MAIN");
    reject("(+ 2 3)", "E_TYPE");
    let old = "(fn sum ((x u64)) u64 (+ x 1)) (fn ints () u64 3)
               (for i (ints) 4 (print (sum i)))";
    assert_eq!(run(old).stdout, b"4\n");
}

#[test]
fn stream_shorthands_respect_ownership_capacity_and_break() {
    for (src, code) in [
        ("(for b (chunks) (put b 0 1))", "E_READONLY"),
        ("(for b (chunks) (for x (ints) (print x)))", "E_EFFECT"),
        ("(print (sum x (ints) (sum (chunks))))", "E_EFFECT"),
        (
            "(print (sum x (ints) (sum i 0 2 (sum (ints)))))",
            "E_EFFECT",
        ),
        (
            "(fn grab () u64 (sum (ints))) (for b (chunks) (print (grab)))",
            "E_EFFECT",
        ),
        (
            "(buf data u8 1) (for x (ints) (let n (read data)))",
            "E_EFFECT",
        ),
        ("(test t (== (sum (ints)) 0))", "E_EFFECT"),
        ("(print (sum (ints 0)))", "E_LENGTH"),
        ("(print (sum (chunks 2 3)))", "E_ARITY"),
        ("(print (sum (ints 3))) (print x)", "E_NAME"),
    ] {
        reject(src, code);
    }
    let src = "(print (sum x (ints 1) (do (if (== x 5) (break)) (* x x))))
               (for b (chunks 3) (write (slice b 0 (len b))))
               (do (buf clear u8 3) (assert (== (sum clear) 0)))";
    let report = check(src);
    assert_eq!(report["buffer_bytes"], 7);
    // The state of the stream takes 64 bytes after its buffer.
    assert_eq!(report["storage_bytes"], 80);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("input.larp");
    std::fs::write(&file, src).unwrap();
    let out = invoke(&["run", file.to_str().unwrap()], b"2 11 5 HELLO!");
    assert_eq!(
        out.stdout,
        b"125\nHELLO!",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn buffer_sums_handle_offsets_tails_widths_and_wraparound() {
    let src = "(buf bytes u8 289)
        (for i 0 (len bytes) (put bytes i (u8 (+ i 200))))
        (for i 0 7 (for j i (len bytes)
          (var expected 0)
          (for k i j (+= expected (u64 (get bytes k))))
          (assert (== (sum (slice bytes i j)) expected))))
        (var total 0)
        (for i 0 (len bytes) (set total (+ total (u64 (get bytes i)))))
        (assert (== total (sum bytes)))
        (buf bits bool 81) (put bits 0 true) (put bits 60 true) (put bits 80 true)
        (assert (== (sum (slice bits 1 80)) 1))
        (buf s i16 2) (put s 1 -11) (assert (== (sum s) -11))
        (buf v i64 2) (put v 0 9223372036854775807) (put v 1 1)
        (assert (== (sum v) -9223372036854775808))
        (buf w u32 2) (put w 0 4294967295) (put w 1 1)
        (assert (== (sum w) 4294967296))
        (buf floats f32 3) (put floats 0 16777216.0) (put floats 1 1.0)
        (put floats 2 -16777216.0) (assert (== (sum floats) 1.0))";
    for flags in [&["run", "-"][..], &["eval", "-"]] {
        let out = invoke(flags, src.as_bytes());
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn validate_returns_only_success_or_full_diagnostics() {
    let requests = [
        serde_json::json!({"id":1,"op":"validate","source":"(print (sum (ints)))","max_storage":65600}),
        serde_json::json!({"id":2,"op":"validate","source":"(print (sum (ints)))","max_storage":65535}),
        serde_json::json!({"id":3,"op":"validate","source":"(print missing)"}),
        serde_json::json!({"id":4,"op":"check","source":"(print missing)"}),
        serde_json::json!({"id":5,"op":"validate","source":"(print 1)","max_storage":-1}),
    ];
    let input = requests.map(|v| v.to_string()).join("\n");
    let out = invoke(&["serve"], input.as_bytes());
    let replies: Vec<Value> = std::str::from_utf8(&out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 5);
    assert_eq!(replies[0], serde_json::json!({"id":1,"ok":true}));
    assert_eq!(replies[1]["diagnostics"][0]["code"], "E_STORAGE");
    assert_eq!(replies[2]["diagnostics"], replies[3]["diagnostics"]);
    assert_eq!(replies[4]["diagnostics"][0]["code"], "E_REQUEST");
}

#[test]
fn reductions_keep_bounds_tails_and_per_lane_state() {
    let src = "(fn total ((lo u64) (hi u64)) u64
        (var sum 0xfffffffffffffffe)
        (for i lo hi (set sum (+ (series i) sum)))
        sum)
      (fn series ((i u64)) u64
        (let end (% i 17))
        (var j 0)
        (var acc i)
        (set acc (+ acc 7))
        (while (< j end)
          (let m (+ j i))
          (set acc (+ acc m))
          (set j (+ j 1)))
        acc)
      (fn main () i32
        (for a 0 30
          (for z 0 32
            (var expected 0xfffffffffffffffe)
            (for j a z (let v (series j)) (set expected (+ v expected)))
            (assert (== (total a z) expected))))
        (var n 9)
        (for i 0 n (set n (+ n (series i))))
        (assert (== n (+ 11 (total 0 9))))
        (let top 0xffffffffffffffff)
        (var m 0xfffffffffffffffe)
        (for i (- top 11) top (let v (series i)) (set m (+ m v)))
        (assert (== m (total (- top 11) top)))
        (assert (== (total top 2) 0xfffffffffffffffe))
        0)";
    for args in [&["run", "-"][..], &["eval", "-"]] {
        let out = invoke(args, src.as_bytes());
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn reductions_replay_failed_checks_in_source_order_and_exclude_effects() {
    // The second lane divides by zero before the first reaches its assert.
    let src = "(fn f ((x u64)) u64
        (var j 0)
        (while (< j 3)
          (assert (< j 2))
          (set j (+ j (/ 1 (- 2 x)))))
        j)
      (fn main () i32 (var sum 0) (for i 1 10 (set sum (+ sum (f i)))) 0)";
    let out = run(src);
    assert_eq!(out.status.code(), Some(101));
    assert_eq!(
        out.stderr,
        format!("R_ASSERT@{}\n", src.find("(assert").unwrap()).as_bytes()
    );
    for extra in [
        "(print x)",
        "(buf a u8 5)",
        "(let k (g x))",
        "(break)",
        "(do (set j 1))",
    ] {
        let src = format!(
            "(fn g ((x u64)) u64 x)
          (fn f ((x u64)) u64 (var j 0) (while (< j 1) {extra} (set j 1)) j)
          (fn main () i32 (var n 0) (for i 1 6 (set n (+ n (f i)))) 0)"
        );
        let expected = match extra {
            "(print x)" => &b"1\n2\n3\n4\n5\n"[..],
            _ => b"",
        };
        let out = run(&src);
        assert!(out.status.success(), "{extra}");
        assert_eq!(out.stdout, expected, "{extra}");
    }
}

#[test]
fn shifts_check_the_saved_bit_count_operand() {
    let ok = run("(fn main () i32
        (var x 16) (let k (ctz x)) (set x 0)
        (assert (== (>> 80 k) 5))
        (var m (clz x)) (set m 3)
        (assert (== (<< 3 m) 24))
        (assert (== (>> 256 (ctz (u8 0))) 1))
        (assert (== (>> 42 (popcnt 0)) 42))
        0)");
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    for expr in ["(ctz x)", "(clz x)", "(popcnt 0xffffffffffffffff)"] {
        let out = run(&format!(
            "(fn main () i32 (var x 0) (let k {expr}) (set x 1)
           (print (>> x k)) 0)"
        ));
        assert_eq!(out.status.code(), Some(101));
        assert!(out.stderr.starts_with(b"R_SHIFT@"));
    }
}

#[test]
fn bit_filters_observe_mutations_and_preserve_bounds_traps() {
    let src = r#"
    (fn visit ((b (rw bool)) (start u64)) void
      (var changes 0)
      (for i start (len b)
        (if (get b i) (continue))
        (set changes (+ changes 1))
        (if (< (+ i 1) (len b)) (put b (+ i 1) true)))
      (assert (== changes (/ (+ (- (len b) start) 1) 2)))
      (var found 0)
      (for i start (len b)
        (if (not (get b i)) (continue))
        (assert (== (% (- i start) 2) 1))
        (set found (+ found 1)))
      (assert (== found (/ (- (len b) start) 2))))
    (fn main () i32
      (for start 0 70
        (buf bits bool 451)
        (visit (slice bits start 450) start)
        (for i 0 999 (if (get bits i) (continue)) (break)))
      (buf flags bool 8193)
      (put flags 8192 true)
      (for i 0 8193
        (if (not (get flags i)) (continue))
        (assert (== i 8192)))
      0)"#;
    let out = run(src);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = run("(fn main () i32 (buf b bool 7)
       (for i 0 8 (if (not (get b i)) (continue))) 0)");
    assert_eq!(out.status.code(), Some(101));
    assert!(out.stderr.starts_with(b"R_BOUNDS@"));
}

#[test]
fn strided_bit_fills_preserve_slices_tails_and_the_loop_counter() {
    let src = r#"
    (fn fill ((b (rw bool)) (start u64) (step u64)) u64
      (var j start)
      (while (< j (len b)) (put b j true) (set j (+ j step)))
      j)
    (fn clear ((b (rw bool)) (start u64) (step u64) (end u64)) u64
      (var j start)
      (while (< j end) (put b j false) (set j (+ j step)))
      j)
    (fn main () i32
      (buf data bool 1280)
      (put data 0 true)
      (put data 1279 true)
      (for step 1 146
        (for offset 1 66
          (let start (% offset 19))
          (let end (- 1200 offset))
          (let next (fill (slice data offset 1200) start step))
          (assert (and (>= next end) (< (- next end) step)))
          (assert (== (% (- next start) step) 0))
          (for i 1 1279
            (let first (+ offset start))
            (assert (== (get data i)
              (and (and (>= i first) (< i 1200)) (== (% (- i first) step) 0)))))
          (assert (== (clear (slice data offset 1200) start step end) next))
          (assert (== (count_eq data true) 2))))
      (assert (and (get data 0) (get data 1279)))
      (assert (== (fill data 0xffffffffffffffff 1) 0xffffffffffffffff))
      (assert (== (fill data 1 0xfffffffffffffffe) 0xffffffffffffffff))
      (assert (get data 1))
      (put data 1 false)
      (var i 1)
      (while (< i 1024) (put data i true) (set i (+ i i)))
      (assert (== (count_eq data true) 12))
      0)"#;
    for opts in [&["run", "-"][..], &["eval", "-"]] {
        let out = invoke(opts, src.as_bytes());
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let out = run("(fn main () i32 (buf b bool 600) (var i 0)
       (while (< i 700) (put b i true) (set i (+ i 2))) 0)");
    assert_eq!(out.status.code(), Some(101));
    assert!(out.stderr.starts_with(b"R_BOUNDS@"));
}

#[test]
fn rejects_bad_forms_and_calls() {
    for (s, code) in [
        ("", "E_TOP"),
        ("(fn main () i32 0", "E_PAREN"),
        ("(fn 1bad () void (do))", "E_NAME"),
        ("(fn main () u64 0)", "E_MAIN"),
        ("(fn f () u8 256)", "E_NUMBER"),
        ("(fn f () i64 9223372036854775808)", "E_NUMBER"),
        ("(fn f () bool (== 1 false))", "E_TYPE"),
        ("(fn f () bool (not 2))", "E_TYPE"),
        ("(fn f () u64 (foo 9))", "E_FN"),
        ("(fn f () u64 (/ 1 2 3))", "E_ARITY"),
        ("(fn f () u64 (let x 1) (set x 2) x)", "E_MUT"),
        ("(fn f () u64 (let x 1) (var x 2) x)", "E_DUP"),
        ("(fn f () u64 5 6)", "E_UNUSED"),
        ("(fn f () void (break))", "E_LOOP"),
        ("(fn f () u64 (if true 2))", "E_BRANCH"),
        ("(fn f () u64 (do (let x 1)) x)", "E_NAME"),
        ("(fn f () u64 (buf a u64 3) (get a 3))", "E_BOUNDS"),
        ("(fn f () void (buf a u8 0))", "E_LENGTH"),
        ("(fn f ((a (ro u8))) void (put a 0 42))", "E_READONLY"),
        ("(fn f ((a (ro u8))) u64 a)", "E_BUFFER"),
        (
            "(fn f ((a (ro u8)) (b (rw u8))) void (do)) (test t (buf a u8 5) (f a a) true)",
            "E_ALIAS",
        ),
        (
            "(fn f () void (!) (g)) (fn g () void (print 3))",
            "E_EFFECT",
        ),
        ("(test t (print 2) true)", "E_EFFECT"),
        ("(fn f () void (print \"\\q\"))", "E_STRING"),
        ("(fn f () u32 (bitnot 0.1))", "E_NUMBER"),
    ] {
        reject(s, code);
    }
}

#[test]
fn byte_spans_preserve_utf8_and_crlf() {
    let src = "; π\r\n(fn main () i32\r\n  unknown)";
    let e = &check(src)["diagnostics"][0];
    assert_eq!(e["line"], 3);
    assert_eq!(e["column"], 3);
    assert_eq!(e["start"], src.find("unknown").unwrap());
    assert_eq!(e["end"], src.find("unknown").unwrap() + 7);
}
#[test]
fn effects_and_storage_follow_reachable_functions_once() {
    let src = "(fn main () i32 (use) (use) 0)
             (fn use () void (buf data f32 12) (put data 0 4.5) (print (get data 0)))
             (fn dead () void (buf unused u8 900))";
    let report = check(src);
    assert_eq!(
        report["functions"][0]["effects"],
        serde_json::json!(["out"])
    );
    assert_eq!(report["buffer_bytes"], 48);
    assert_eq!(report["max_call_depth"], 2);
    let b = json(&["check", "-", "--json", "--max-bytes", "47"], src);
    assert_eq!(b["diagnostics"][0]["code"], "E_BUDGET");
}
#[test]
fn spec_and_compact_are_executable() {
    let s = invoke(&["spec"], b"");
    let spec: Value = serde_json::from_slice(&s.stdout).unwrap();
    assert_eq!(spec["version"], env!("CARGO_PKG_VERSION"));
    let input = spec["example"].as_str().unwrap();
    let a = invoke(&["compact", "-"], input.as_bytes());
    assert!(a.status.success());
    assert!(a.stdout.len() < input.len());
    let b = invoke(&["compact", "-"], &a.stdout);
    assert_eq!(a.stdout, b.stdout);
    assert_eq!(check(input), check(std::str::from_utf8(&a.stdout).unwrap()));
    assert_eq!(
        run(std::str::from_utf8(&a.stdout).unwrap()).stdout,
        b"144\n"
    );
}
#[test]
fn recipes_print_and_every_larp_snippet_checks() {
    let all = invoke(&["recipes"], b"");
    assert!(all.status.success());
    let text = String::from_utf8(all.stdout).unwrap();
    assert_eq!(text, include_str!("../docs/recipes.md"));
    let filtered = invoke(&["recipes", "json"], b"");
    assert!(filtered.status.success());
    let filtered = String::from_utf8(filtered.stdout).unwrap();
    assert!(filtered.contains("## JSON: parse with std/json"));
    assert!(!filtered.contains("## Input: sum integers from stdin"));
    let missing = invoke(&["recipes", "no such recipe"], b"");
    assert_eq!(missing.status.code(), Some(1));
    let help = invoke(&["--help"], b"");
    assert!(String::from_utf8_lossy(&help.stdout).contains("larp recipes [NAME]"));
    let spec = invoke(&["spec"], b"");
    let spec: Value = serde_json::from_slice(&spec.stdout).unwrap();
    assert!(
        spec["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c.as_str() == Some("larp recipes [NAME]"))
    );
    let mut inside = false;
    let mut block = String::new();
    let mut blocks = 0;
    for line in include_str!("../docs/recipes.md").lines() {
        if line == "```larp" {
            inside = true;
            block.clear();
        } else if line == "```" && inside {
            inside = false;
            blocks += 1;
            let report = check(&block);
            assert_eq!(report["ok"], true, "{block}\n{report}");
        } else if inside {
            block.push_str(line);
            block.push('\n');
        }
    }
    assert!(blocks >= 30);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("recipe.larp");
    std::fs::write(&file, "(print (sum (ints)))").unwrap();
    let out = invoke(&["run", file.to_str().unwrap()], b"1 2 3");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"6\n");
}

#[test]
fn deep_input_has_a_controlled_error() {
    let ok = format!(
        "(fn f () bool {}true{})",
        "(not ".repeat(63),
        ")".repeat(63)
    );
    assert_eq!(check(&ok)["ok"], true);
    reject(&"(".repeat(20000), "E_LIMIT");
    let double = |i| format!("(struct S{} (a S{i}) (b S{i}))", i + 1);
    let nested: String = (0..40).map(double).collect();
    reject(&format!("(struct S0 (a u8)){nested}(print 1)"), "E_LIMIT");
}
#[test]
fn loops_borrows_order_and_conversions() {
    let s = r#"
    (fn sum ((a (ro u16)) (b (ro u16))) u16 (+ (get a 0) (get b 0)))
    (fn reset ((v u16)) u16 (buf a u16 5) (let prev (get a 0)) (put a 0 v) prev)
    (fn main () i32 (! out)
        (let i (i8 127))
        (print (+ i 1))
        (print (+ 0xffffffffffffffff 1))
        (print (* (u16 65535) 65535))
        (print (>> (i16 -8) 1))
        (print (neg -1.5))
        (print -9223372036854775808)
        (print (and false (== (/ 1 0) 0)))
        (print (or true (== 1 0)))
        (var x 3)
        (print (+ x (do (set x 8) x)))
        (buf a u16 10)
        (put a 0 4)
        (print (sum a a))
        (print (reset 42))
        (print (reset 99))
        (for j 0 7
          (buf b u8 8)
          (assert (== (get b 0) 0))
          (put b 0 44)
          (if (== j 2) (continue))
          (if (== j 5) (break))
          (set x (+ x j)))
        (print x)
        (print "A\u0000λ😀")
        7)
    "#;
    let o = run(s);
    assert_eq!(
        o.status.code(),
        Some(7),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(
        String::from_utf8(o.stdout).unwrap(),
        "-128\n0\n1\n-4\n1.5\n-9223372036854775808\nfalse\ntrue\n11\n8\n0\n0\n16\nA\0λ😀\n"
    );
}
#[test]
fn traps_are_named_and_fail_closed() {
    for (body, code) in [
        ("(let i 2) (buf a u8 2) (print (get a i))", "R_BOUNDS"),
        ("(print (/ 3 0))", "R_ZERO"),
        ("(print (% (i8 -128) -1))", "R_DIV_OVERFLOW"),
        ("(print (<< 1 64))", "R_SHIFT"),
        ("(assert false)", "R_ASSERT"),
        ("(print (u8 256.0))", "R_CAST"),
    ] {
        let o = run(&format!("(fn main () i32 {body} 0)"));
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            err.starts_with(&format!("{code}@")),
            "{body} failed with {err}"
        );
        assert_eq!(o.status.code(), Some(101));
    }
}
#[test]
fn builtin_tests_report_failures() {
    let r = json(
        &["test", "--json", "-"],
        "(test one true)(test two false)(test three true)",
    );
    assert_eq!(r["passed"], 2);
    assert_eq!(r["failed"], "two");
    assert_eq!(r["failures"].as_array().unwrap().len(), 1);
    let r = json(&["test", "--json", "-"], "(test trap (assert false) true)");
    assert_eq!(r["failed"], "trap");
    assert!(
        r["runtime_error"]
            .as_str()
            .unwrap()
            .starts_with("R_ASSERT@")
    );
}
#[test]
fn examples_execute() {
    let input: Vec<u8> = (0..180100).map(|i| (i % 251) as u8).collect();
    for (file, data, output) in [
        ("examples/lines.larp", &input[..], b"718\n".as_slice()),
        ("examples/lines.larp", &[][..], b"0\n".as_slice()),
        ("examples/copy.larp", &input[..], &input[..]),
        ("examples/sieve.larp", &[][..], b"78498\n".as_slice()),
        ("examples/scale.larp", &[][..], b"4064\n".as_slice()),
    ] {
        let o = invoke(&["run", file], data);
        assert!(
            o.status.success(),
            "{file}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert_eq!(o.stdout.len(), output.len(), "{file}");
        assert_eq!(o.stdout, output, "{file}");
    }
}
#[test]
fn output_paths_create_folders() {
    let temp = tempfile::tempdir().unwrap();
    let dest = temp
        .path()
        .join(format!("sub folder/demo{}", std::env::consts::EXE_SUFFIX));
    let r = json(
        &[
            "build",
            "examples/hello.larp",
            "-o",
            dest.to_str().unwrap(),
            "--json",
        ],
        "",
    );
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["binary_bytes"], dest.metadata().unwrap().len());
    assert_eq!(Command::new(dest).output().unwrap().stdout, b"larp\n144\n");
}

#[test]
fn agent_checks_recover_without_host_execution() {
    let rows = [
        r#"{"op":"spec","id":0}"#,
        "invalid JSON",
        r#"{"op":"build","id":2,"source":"(fn main () i32 0)"}"#,
        r#"{"op":"check","id":3,"source":"(fn main () i32 (buf a u8 5) 0)","max_bytes":4}"#,
        r#"{"op":"compact","id":4,"source":"(fn main () i32 0)"}"#,
        r#"{"op":"check","id":"small","source":"(fn main () i32 0)","max_bytes":0}"#,
    ];
    let out = invoke(&["serve"], rows.join("\r\n").as_bytes());
    assert!(out.status.success());
    let result: Vec<Value> = std::str::from_utf8(&out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows.len(), result.len());
    assert_eq!(result[0]["result"]["language"], "larp");
    for r in &result[1..3] {
        assert_eq!(r["diagnostics"][0]["code"], "E_REQUEST");
    }
    assert_eq!(result[3]["diagnostics"][0]["code"], "E_BUDGET");
    assert_eq!(result[4]["result"]["source"], "(fn main()i32 0)");
    assert_eq!(result[5]["id"], "small");
    assert_eq!(result[5]["ok"], true);
}

#[test]
fn slices_alias_their_parent_and_enforce_bounds() {
    let src = "(fn set1 ((dst (rw u32))) void (put dst 0 42))
             (fn main () i32 (buf a u32 4)
               (set1 (slice (slice a 1 4) 1 2))
               (print (get a 2))
               (print (len (slice a 4 4))) 0)";
    assert_eq!(check(src)["buffer_bytes"], 16);
    assert_eq!(run(src).stdout, b"42\n0\n");
    reject(
        "(fn f ((a (ro u8)) (b (rw u8))) void (do))
            (test t (buf a u8 5) (f a (slice a 1 3)) true)",
        "E_ALIAS",
    );
    reject(
        "(fn f ((a (ro u8))) void (put (slice a 0 2) 0 1))",
        "E_READONLY",
    );
    reject(
        "(test t (buf a u8 5) (== (len (slice a 0 6)) 1))",
        "E_BOUNDS",
    );
    let o = run("(fn main () i32 (buf a u8 5) (let e 6) (print (len (slice a 0 e))) 0)");
    assert_eq!(o.status.code(), Some(101));
    assert!(o.stderr.starts_with(b"R_BOUNDS@"));
}

#[test]
fn buffers_in_repeated_conditions_reset() {
    let src = "(fn main () i32 (var i 0)
        (while (do (buf b u8 1) (assert (== (get b 0) 0))
                   (put b 0 1) (< i 3))
           (set i (+ i 1)))
        (print i) 0)";
    assert_eq!(run(src).stdout, b"3\n");
}

#[test]
fn flags_keep_their_slices() {
    let src = "(fn flip ((v (rw bool))) void
               (for i 0 (len v) (put v i (not (get v i)))))
             (fn ones ((v (ro bool))) u64 (count_eq v true))
             (fn main () i32
               (buf a bool 137)
               (flip (slice (slice a 1 136) 2 131))
               (assert (and (not (get a 2)) (get a 3)))
               (assert (and (get a 131) (not (get a 132))))
               (assert (== (ones a) 129))
               (assert (== (ones (slice a 137 137)) 0))
               (for first 0 138
                 (for end first 138
                   (var expected 0)
                   (for j first end (set expected (+ expected (u64 (get a j)))))
                   (assert (== (ones (slice a first end)) expected))
                   (assert (== (count_eq (slice a first end) false) (- (- end first) expected)))))
               (flip (slice a 4 131))
               (print (ones a))
               0)";
    let report = check(src);
    assert_eq!(report["buffer_bytes"], 137);
    assert_eq!(
        json(&["check", "-", "--json", "--max-bytes", "136"], src)["ok"],
        false
    );
    let out = run(src);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"2\n");
    reject(
        "(fn f ((x (rw bool)) (y (ro bool))) void (do))
            (test t (buf a bool 13) (f (slice a 2 4) a) true)",
        "E_ALIAS",
    );
}

#[test]
fn bit_counts_are_defined_at_zero_and_sign_boundaries() {
    let o = run("(fn main () i32
        (print (clz (u8 0))) (print (ctz (i16 0))) (print (ctz 0))
        (print (popcnt (i8 -1))) (print (popcnt (i32 -1)))
        (print (clz (u16 2))) (print (ctz (i64 -16))) 0)");
    assert_eq!(o.stdout, b"8\n16\n64\n8\n32\n14\n4\n");
    reject("(fn f () u64 (popcnt true))", "E_TYPE");
    reject("(fn f () u64 (ctz 1.0))", "E_TYPE");
}

#[test]
fn bulk_count_preserves_loop_order_and_tail_bytes() {
    let src = "(fn freq ((a (ro u8)) (v u8)) u64
                (var n 4)
                (for i 0 (len a) (set n (+ n (u64 (== (get a i) v)))))
                n)
             (fn main () i32
                (buf bytes u8 291)
                (for i 0 291 (put bytes i (u8 (% i 7))))
                (for k 0 8
                  (for n 0 284
                    (var count 0)
                    (for j k (+ k n) (if (== (get bytes j) 5) (set count (+ count 1))))
                    (assert (== (freq (slice bytes k (+ k n)) 5) (+ count 4)))))
                (buf signed i8 15)
                (put signed 3 -1)
                (print (count_eq signed -1))
                (buf ints i32 8)
                (print (count_eq ints 0))
                0)";
    for flags in [&["run", "-"][..], &["eval", "-"]] {
        let out = invoke(flags, src.as_bytes());
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.stdout, b"1\n8\n");
    }
    let changing = "(fn main () i32 (buf a u8 4) (var n 0)
        (for i 0 (len a) (set n (+ n (u64 (== (get a i) (u8 n))))))
        (print n) 0)";
    assert_eq!(run(changing).stdout, b"1\n");
}

#[test]
fn scanner_keeps_exclusive_access_to_stdin_and_scratch() {
    reject(
        "(fn f ((b (rw u8))) void (for_u64 i b (put b 0 7)))",
        "E_ALIAS",
    );
    reject(
        "(fn f ((b (rw u8))) void (for_u64 i b (buf a u8 1) (let n (read a))))",
        "E_EFFECT",
    );
    reject(
        "(fn read2 () u64 (buf b u8 4) (read b))
            (fn wrap () u64 (read2))
            (fn f () void (buf a u8 42) (for_u64 n a (print (wrap))))",
        "E_EFFECT",
    );
    reject(
        "(fn f () void (!) (buf b u8 42) (for_u64 i b (do)))",
        "E_EFFECT",
    );
    let code = "(fn main () i32 (buf b u8 12) (for_u64 n b (print n)) 0)";
    assert_eq!(
        check(code)["functions"][0]["effects"],
        serde_json::json!(["in", "out"])
    );
}

#[test]
fn vector_decimal_windows_keep_only_the_current_token() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = tmp
        .path()
        .join(format!("decimal{}", std::env::consts::EXE_SUFFIX));
    let build = invoke(
        &[
            "build",
            "examples/numbers.larp",
            "--native",
            "-o",
            exe.to_str().unwrap(),
        ],
        &[],
    );
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let mut data = Vec::new();
    let mut sum = 0u64;
    for offset in 0..64 {
        for len in 1..=20 {
            data.extend_from_slice(b"1234567890123456 ");
            sum = sum.wrapping_add(1234567890123456);
            while data.len() % 64 != offset {
                data.push(b' ');
            }
            let mut n = 0u64;
            for i in 0..len {
                let digit = ((i + offset * 3) % 10) as u8;
                data.push(b'0' + digit);
                n = n.wrapping_mul(10).wrapping_add(digit.into());
            }
            sum = sum.wrapping_add(n);
            data.push(b'\n');
        }
    }
    let file = tmp.path().join("numbers");
    std::fs::write(&file, data).unwrap();
    let out = Command::new(exe)
        .stdin(std::fs::File::open(file).unwrap())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, format!("{sum}\n").as_bytes());
    // Future invalid tokens in the loaded vector aren't consumed on break.
    let src = "(fn main () i32 (buf b u8 256) (for_u64 x b (print x) (break)) 0)";
    let file = tmp.path().join("early.larp");
    std::fs::write(&file, src).unwrap();
    let out = invoke(
        &["run", file.to_str().unwrap()],
        "42 ? ".repeat(40).as_bytes(),
    );
    assert!(out.status.success());
    assert_eq!(out.stdout, b"42\n");
}

#[test]
fn integer_input_is_exact_across_chunks() {
    let mut data = b" \r\n\t".to_vec();
    let mut expected = Vec::new();
    for len in (1..=144).chain([6000]) {
        let mut value = 0u64;
        for i in 0..len {
            let digit = ((len * 47 + i * 3) % 10) as u8;
            data.push(b'0' + digit);
            value = value.wrapping_mul(10).wrapping_add(digit.into());
        }
        writeln!(expected, "{value}").unwrap();
        if len != 6000 {
            data.extend_from_slice(b"\t \n\r");
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let exe = tmp
        .path()
        .join(format!("scan{}", std::env::consts::EXE_SUFFIX));
    for (cap, flags) in [
        (1, &[][..]),
        (63, &[][..]),
        (67, &["--native"][..]),
        (128, &["--native"][..]),
        (8192, &["--native"][..]),
    ] {
        let src = format!("(fn main () i32 (buf b u8 {cap}) (for_u64 x b (print x)) 0)");
        let mut args = vec!["build", "-", "-o", exe.to_str().unwrap()];
        args.extend_from_slice(flags);
        let build = invoke(&args, src.as_bytes());
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let input = tmp.path().join("input.bin");
        std::fs::write(&input, &data).unwrap();
        let out = Command::new(&exe)
            .stdin(std::fs::File::open(input).unwrap())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.stdout, expected, "cap={cap}");
    }
    let invalid = invoke(
        &["run", "examples/numbers.larp"],
        &[b'9'; 100].into_iter().chain([0xff]).collect::<Vec<_>>(),
    );
    assert_eq!(invalid.status.code(), Some(101));
    assert!(invalid.stderr.starts_with(b"R_DECIMAL@"));
}

#[test]
fn last_use_in_one_scope_releases_slots_and_keeps_snapshots() {
    let code = "(buf a u8 1024) (put a 1000 128)
        (let old (get (slice a 900 1024) 100))
        (buf bits bool 8191) (assert (== (sum bits) 0))
        (put bits 3 true) (print (find_eq bits true))
        (buf b u8 1024) (print (sum b)) (print old)";
    let report = check(code);
    assert_eq!(report["buffer_bytes"], 10239);
    assert_eq!(report["storage_bytes"], 8191);
    assert_eq!(run(code).stdout, b"3\n0\n128\n");
    assert_eq!(
        json(&["check", "-", "--json", "--max-storage", "8190"], code)["diagnostics"][0]["code"],
        "E_STORAGE"
    );
}

#[test]
fn last_use_keeps_outer_buffers_across_iterations_and_calls() {
    let code = "(fn peek ((a (ro u8))) u8 (get a 0))
        (buf a u8 32) (put a 29 99)
        (buf b u8 32)
        (for i 0 3
           (assert (== (peek (slice a 29 32)) 99))
           (buf c u8 32) (put c 29 13)
           (put b i (get c 29)))
        (print (sum b))
        (buf d u8 96)(print (sum d))";
    assert_eq!(check(code)["storage_bytes"], 96);
    assert_eq!(run(code).stdout, b"39\n0\n");
    reject("(buf a u8 5)(print (sum a))(buf a u8 5)", "E_DUP");
}

#[test]
fn find_and_count_use_correct_bytes_at_every_vector_tail() {
    let code = "(fn first ((b (ro u8))) u64
        (var found 999)
        (for i 0 (len b) (if (== (get b i) 255) (do (set found i) (break))))
        found)
        (buf a u8 300)
        (for i 0 140
          (put a (+ i 3) 255)
          (assert (== (first (slice a 3 (+ 3 i))) 999))
          (assert (== (first (slice a 3 300)) i))
          (assert (== (find_eq (slice a 3 300) 255) i))
          (assert (== (find_eq (slice a 3 (+ 3 i)) 255) i))
          (assert (== (count x (slice a 3 300) (== x 255)) 1))
          (put a (+ i 3) 0))
        (buf signed i8 73)(put signed 71 -1)(print (find_eq signed -1))
        (buf wide u32 3)(put wide 2 1234)(print(find_eq wide 1234))
        (print(find_eq wide 37))";
    for args in [&["run", "-"][..], &["eval", "-"]] {
        let o = invoke(args, code.as_bytes());
        assert_eq!(
            o.stdout,
            b"71\n2\n3\n",
            "{}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    let effect = "(buf b u8 4) (var pos 12) (var n (u8 1))
        (for i 0 (len b) (if (== (get b i) (do (+= n 1) n)) (do (set pos i)(break))))
        (print n) (print pos)";
    assert_eq!(run(effect).stdout, b"5\n12\n");
}

#[test]
fn single_pass_transform_and_stream_predicates() {
    let code = "(buf bits bool 141)(put bits 0 true)(put bits 140 true)
        (for i 5 138 (put bits i (== (% i 7) 0)))
        (map b (slice bits 5 138) (not b))
        (let n (filter x (slice bits 5 138) x))
        (assert (and (get bits 0) (get bits 140)))
        (print n) (print (sum (slice bits 5 (+ n 5))))
        (print (find_eq (slice bits 5 (+ n 5)) false))
        (buf a i8 4)(put a 1 -1)(map x a (+ x 1))
        (print (filter x a (!= x 0)))(print (sum (slice a 0 3)))
        (print (count i 0 10 (== (% i 2) 1)))
        (print (count x (ints 2) (>= x 200)))";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.larp");
    std::fs::write(&path, code).unwrap();
    let o = invoke(&["run", path.to_str().unwrap()], b"0 199 200 201 25 700");
    assert_eq!(
        o.stdout,
        b"114\n114\n114\n3\n3\n5\n3\n",
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(
        invoke(&["run", "examples/filter.larp"], b"ab6Cr\xffz").stdout,
        b"ABRZ"
    );
    reject("(for b (chunks) (map x b x))", "E_READONLY");
    reject("(print(count x (ints) (== (sum(ints)) 0)))", "E_EFFECT");
    reject("(buf b u8 7) (print(filter x b x))", "E_TYPE");
    reject("(buf b u8 7) (map x b true)", "E_TYPE");
}

#[cfg(windows)]
#[test]
fn crypto_known_answers_and_dynamic_bounds() {
    let code = r#"(buf key u8 20) (map x key 11)
       (buf out u8 34) (put out 0 7)(put out 33 8)
       (hmac_sha256 key "Hi There" (slice out 1 33))
       (print_hex (slice out 1 33))
       (sha256 "abc" (slice out 1 33))
       (print_hex (slice out 1 33))
       (wipe (slice out 1 33))
       (print (sum out))"#;
    let hmac = "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7";
    let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(run(code).stdout, format!("{hmac}\n{sha}\n15\n").as_bytes());
    assert_eq!(
        invoke(&["run", "examples/sha256.larp"], b"").stdout,
        b"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n"
    );
    let r = run("(fn digest ((dst (rw u8))) void (sha256 \"abc\" dst))(buf out u8 31)(digest out)");
    assert_eq!(r.status.code(), Some(101));
    assert!(r.stderr.starts_with(b"R_BOUNDS@"));
    let o = invoke(&["run", "examples/token.larp"], b"");
    assert_eq!(o.stdout.len(), 65);
    assert!(o.stdout[..64].iter().all(u8::is_ascii_hexdigit));
}

#[test]
fn crypto_checks_effects_types_and_output_ownership() {
    reject("(buf b u8 32)(sha256 b b)", "E_ALIAS");
    reject("(buf b u8 32)(hmac_sha256 b \"abc\" b)", "E_ALIAS");
    reject("(buf b u8 8)(sha256 \"\" b)", "E_LENGTH");
    reject("(buf b u16 32)(random_bytes b)", "E_TYPE");
    reject("(fn f ((b (ro u8))) void (wipe b))", "E_READONLY");
    reject(
        "(fn f () void (!) (g)) (fn g () void (buf r u8 8) (random_bytes r))",
        "E_EFFECT",
    );
    reject(
        "(test t (buf r u8 32) (sha256 (chunks) r) true)",
        "E_EFFECT",
    );
    reject("(buf r u8 32)(for x (ints)(sha256 (chunks) r))", "E_EFFECT");
    assert_eq!(
        check("(buf r u8 32) (sha256 (chunks 17) r)")["storage_bytes"],
        49
    );
    let code = "(fn hidden () void (buf r u8 32)(random_bytes r))(print 42)";
    assert_eq!(
        check(code)["functions"][1]["effects"],
        serde_json::json!(["out"])
    );
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("unused.exe");
    let built = invoke(
        &["build", "-", "-o", exe.to_str().unwrap()],
        code.as_bytes(),
    );
    assert!(built.status.success());
    let image = std::fs::read(exe).unwrap();
    assert!(!image.windows(6).any(|w| w == b"BCrypt" || w == b"bcrypt"));
}

#[test]
fn ui_checks_layout_handlers_and_effects() {
    for s in [
        "(window \"x\")",
        "(window \"x\"(button b \"A\"))",
        "(window \"x\"(label a \"A\")(label a \"B\"))",
        "(window \"x\"(row))",
        "(window \"x\"(button \"A\"))",
        "(window \"x\"(print 1))",
        "(window \"x\"(input a \"\")(on start (show a 42)))",
        "(window \"x\"(label a \"\")(on start (show b 42)))",
        "(window \"x\"(button a \"\")(on a(close))(on a(close)))",
        "(window \"x\"(label t \"\")(on t(close)))",
        "(window \"x\"(label t \"\")(on start(window \"y\"(input i \"\"))))",
        "(fn g () void (window \"y\"(label a \"\")))(window \"x\"(label a \"\")(on start(g)))",
        "(show a 4)",
        "(window \"a\\u0000b\"(label t \"\"))",
    ] {
        reject(s, "E_UI");
    }
    reject("(test u (window \"x\"(label a \"\")) true)", "E_EFFECT");
    reject(
        "(while true (window \"x\"(label t \"\")(on start (break))))",
        "E_LOOP",
    );
    let r = check("(window \"x\" (label t \"\")(on start (show t true) (close)))");
    assert_eq!(r["subsystem"], "windows");
    assert_eq!(r["functions"][0]["effects"], serde_json::json!(["ui"]));
    assert_eq!(
        check("(print 1)(window \"x\"(label t \"\"))")["subsystem"],
        "console"
    );
}

#[test]
fn aes_enforces_key_packet_and_alias_rules() {
    reject(
        "(buf k u8 31)(buf p u8 2)(buf out u8 30)(aes_seal k p out)",
        "E_LENGTH",
    );
    reject(
        "(buf k u8 32)(buf p u8 2)(buf out u8 29)(aes_seal k p out)",
        "E_LENGTH",
    );
    reject(
        "(buf k u8 32)(buf p u8 2)(buf out u8 30)(aes_seal k p out out)",
        "E_ALIAS",
    );
    reject(
        "(buf k u8 32)(buf p u8 2)(buf out u8 30)(aes_open k out p)",
        "E_TYPE",
    );
    reject(
        "(test t (buf k u8 32)(buf p u8 2)(buf out u8 30)(aes_seal k p out)true)",
        "E_EFFECT",
    );
    let r = check("(buf k u8 32)(buf p u8 2)(buf out u8 30)(aes_seal k p out)");
    assert_eq!(r["functions"][0]["effects"], serde_json::json!(["random"]));
}

#[cfg(windows)]
#[test]
fn aes_requires_authentication_before_plaintext_is_observable() {
    let code = "(buf key u8 32)(random_bytes key)
       (buf msg u8 7) (map x msg 90)
       (buf packet u8 35) (buf aad u8 1)
       (aes_seal key msg aad packet)
       (wipe msg)
       (assert (aes_open key packet aad msg)) (print (sum msg))
       (put aad 0 1)
       (assert (not (aes_open key packet aad msg))) (print (sum msg))
       (wipe key)";
    let o = run(code);
    let error = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.stdout, b"630\n0\n", "{error}");
}

#[test]
fn validate_keeps_limits_without_emitting_a_report() {
    let cases = [
        serde_json::json!({"id":1,"op":"validate","source":"(buf a u8 7)(print(sum a))(buf b u8 7)","max_storage":7}),
        serde_json::json!({"id":2,"op":"validate","source":"(buf a u8 7)(print(sum a))(buf b u8 7)","max_bytes":7}),
        serde_json::json!({"id":3,"op":"validate","source":"(fn g () void (buf a u8 8))(print 7)","max_bytes":0}),
        serde_json::json!({"id":4,"op":"validate","source":"(buf a u8 7)(buf b u8 7)(print(sum a))","max_storage":7}),
    ];
    let raw = cases
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let out = invoke(&["serve"], raw.as_bytes());
    let replies: Vec<Value> = std::str::from_utf8(&out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[0], serde_json::json!({"id":1,"ok":true}));
    assert_eq!(replies[1]["diagnostics"][0]["code"], "E_BUDGET");
    assert_eq!(replies[2], serde_json::json!({"id":3,"ok":true}));
    assert_eq!(replies[3]["diagnostics"][0]["code"], "E_STORAGE");
}
#[cfg(all(windows, target_env = "msvc"))]
#[test]
fn the_compiler_needs_only_system_libraries() {
    let image = std::fs::read(env!("CARGO_BIN_EXE_larp")).unwrap();
    for name in ["VCRUNTIME140.dll", "api-ms-win-crt-runtime-l1-1-0.dll"] {
        let found = image.windows(name.len()).any(|w| w == name.as_bytes());
        assert!(!found, "larp.exe asks for {name}");
    }
}
/// The request id comes back unchanged, so it shows what the own JSON code
/// reads and writes. serde_json is the independent opinion.
#[test]
fn json_agrees_with_an_independent_reader() {
    let good = [
        r#"null"#,
        r#"[true,false,0,-0,-1,18446744073709551615,-9223372036854775808]"#,
        r#"[18446744073709551616,1.5,-2.25e3,1E5,0.1]"#,
        r#""\"\\\/\b\f\n\r\t\u0000\u001f\u007f \u00e4\u20ac\ud83d\ude00 ä€😀""#,
        "{\"b\" : [ ] ,\t\"a\":{ },\"b\":{\"z\":1,\"y\":[[],[{}]]}}",
        r#"{"":"","ä":1,"Z":2,"a":3}"#,
    ];
    let bad = [
        "",
        "nul",
        "01",
        "1.",
        ".5",
        "+1",
        "1e",
        "-",
        "[1,]",
        "[1 2]",
        "{\"a\":1,}",
        "{\"a\" 1}",
        "{a:1}",
        "\"a",
        "\"\\x\"",
        "\"\\u12g4\"",
        "\"\\ud800\"",
        "\"\\ud800\\u0041\"",
        "\"\\udc00\"",
        "\"\t\"",
        "{} {}",
        "\"\\",
        "[",
    ];
    let mut lines = String::new();
    for id in good.iter().chain(&bad) {
        lines += &format!("{{\"op\":\"close\",\"id\":{id}}}\n");
    }
    let deep = |n: usize| "[".repeat(n) + &"]".repeat(n);
    lines += &format!(
        "{{\"op\":\"close\",\"id\":{}}}\n{}\n",
        deep(90),
        deep(50_000)
    );
    let o = invoke(&["serve"], lines.as_bytes());
    let replies = String::from_utf8(o.stdout).unwrap();
    let replies: Vec<&str> = replies.lines().collect();
    assert_eq!(replies.len(), good.len() + bad.len() + 2);
    for (text, reply) in good.iter().zip(&replies) {
        let want: Value = serde_json::from_str(text).unwrap();
        let got: Value = serde_json::from_str(reply).unwrap();
        assert_eq!(got["id"], want, "{reply}");
        assert_eq!(got["ok"], true);
    }
    for (text, reply) in bad.iter().zip(&replies[good.len()..]) {
        assert!(serde_json::from_str::<Value>(text).is_err(), "{text}");
        let got: Value = serde_json::from_str(reply).unwrap();
        assert_eq!(got["diagnostics"][0]["code"], "E_REQUEST", "{text}");
    }
    let n = replies.len();
    assert!(replies[n - 2].contains(&deep(90)));
    assert!(replies[n - 1].contains("E_REQUEST"));
}

#[test]
fn tests_name_the_line_of_a_runtime_trap() {
    let src = "(test ok (== 1 1)) (test zero (== (/ 1 0) 1)) (test two (== (/ 2 0) 1))";
    let out = invoke(&["test", "-", "--json"], src.as_bytes());
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["passed"], 1);
    assert_eq!(v["failed"], "zero");
    let first = &v["failures"][0];
    assert_eq!(first["code"], "R_ZERO");
    assert_eq!(first["line"], 1);
    let at = first["start"].as_u64().unwrap() as usize;
    assert_eq!(&src[at..at + 1], "0");
    assert_eq!(first["column"], (at + 1) as u64);
    assert!(first["text"].as_str().unwrap().contains("(/ 1 0)"));
    assert_eq!(first["error"], format!("R_ZERO@{at}"));
    let second = &v["failures"][1];
    assert_eq!(second["test"], "two");
    assert_eq!(second["line"], 1);
    let at = second["start"].as_u64().unwrap() as usize;
    assert_eq!(&src[at..at + 1], "0");
    assert!(second["text"].as_str().unwrap().contains("(/ 2 0)"));
}

#[test]
fn eval_names_the_source_of_a_trap() {
    let src = "(fn f ((x u64)) u64 (/ 100 x)) (print (f 0))";
    let out = invoke(&["eval", "-"], src.as_bytes());
    assert_eq!(out.status.code(), Some(101));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("R_ZERO@"), "{err}");
    assert!(err.contains("  at -:1:"), "{err}");
    assert!(err.contains("(/ 100 x)"), "{err}");
    assert!(
        err.contains("  hint  division or remainder by zero"),
        "{err}"
    );
}

#[test]
fn eval_points_a_trap_at_the_imported_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("helper.larp"),
        "(fn boom ((x u64)) u64 (/ 100 x))",
    )
    .unwrap();
    let main = dir.path().join("main.larp");
    std::fs::write(&main, "(import \"helper.larp\")\n(print (boom 0))").unwrap();
    let out = invoke(&["eval", main.to_str().unwrap()], b"");
    assert_eq!(out.status.code(), Some(101));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("  at "), "{err}");
    assert!(err.contains("helper.larp:1:"), "{err}");
    assert!(err.contains("(/ 100 x)"), "{err}");
}

#[test]
fn tests_filter_and_list_by_name() {
    let src = "(test one (== 1 1)) (test two (== 2 3)) (test three (== 3 3))";
    let listed = invoke(&["test", "-", "--list", "--json"], src.as_bytes());
    assert!(listed.status.success());
    let v: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(v["tests"], serde_json::json!(["one", "two", "three"]));

    let one = invoke(&["test", "-", "-k", "one", "--json"], src.as_bytes());
    assert!(one.status.success());
    let v: Value = serde_json::from_slice(&one.stdout).unwrap();
    assert_eq!(v["total"], 1);
    assert_eq!(v["tests"], serde_json::json!(["one"]));

    let two = invoke(&["test", "-", "-k", "two", "--json"], src.as_bytes());
    assert_eq!(two.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&two.stdout).unwrap();
    assert_eq!(v["failed"], "two");
    assert_eq!(v["total"], 1);

    let jobs = invoke(
        &["test", "-", "-k", "one", "--jobs", "2", "--json"],
        src.as_bytes(),
    );
    assert!(jobs.status.success());
    assert!(
        !invoke(&["test", "-", "--jobs", "0"], src.as_bytes())
            .status
            .success()
    );

    let bad = invoke(&["check", "-", "-k", "x"], b"(print 1)");
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("require test"));
}

#[test]
fn test_can_run_generated_code() {
    let ok = "(test one (== (sum i 1 101 i) 5050)) (test two (== 2 2))";
    let out = invoke(&["test", "-", "--backend", "fast", "--json"], ok.as_bytes());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["passed"], 2);
    assert_eq!(v["failures"], serde_json::json!([]));

    let bad = "(test ok (== 1 1)) (test bad (== (/ 1 0) 1))";
    let out = invoke(
        &["test", "-", "--backend", "fast", "--json"],
        bad.as_bytes(),
    );
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["failed"], "bad");
    assert_eq!(v["failures"][0]["test"], "bad");
    assert_eq!(v["failures"][0]["code"], "R_ZERO");
    assert!(
        v["failures"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("division")
    );

    let no = invoke(
        &["test", "-", "--backend", "fast", "-k", "x"],
        b"(test a true)",
    );
    assert!(!no.status.success());
}

#[test]
fn serve_lists_definitions_with_signatures() {
    let lines = "{\"id\":1,\"op\":\"open\",\"source\":\"(fn f ((a u64)) u64 (+ a 1)) (test t (== (f 1) 2))\",\"reply\":\"brief\"}\n{\"id\":2,\"op\":\"list\"}\n";
    let o = invoke(&["serve"], lines.as_bytes());
    let text = String::from_utf8(o.stdout).unwrap();
    let v: Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["result"]["definitions"][0]["name"], "f");
    assert_eq!(v["result"]["definitions"][0]["params"], "((a u64))");
    assert_eq!(v["result"]["definitions"][1]["kind"], "test");
    assert_eq!(v["result"]["tests"], serde_json::json!(["t"]));
}

#[test]
fn serve_pings_counts_finds_and_snippets_without_compiling() {
    let source = "(struct Reading (total u64)) (enum Status ready) (result Average u64) \
        (fn scale ((x u64)) u64 (* x 3)) (test scale_ok (== (scale 2) 6)) (print (scale 1))";
    let reqs = [
        serde_json::json!({"id":1,"op":"open","source":source,"reply":"brief"}),
        serde_json::json!({"id":2,"op":"ping"}),
        serde_json::json!({"id":3,"op":"stats"}),
        serde_json::json!({"id":4,"op":"find","text":"scale"}),
        serde_json::json!({"id":5,"op":"find","text":"Reading"}),
        serde_json::json!({"id":6,"op":"find","text":"Scale"}),
        serde_json::json!({"id":7,"op":"snippet","name":"if"}),
        serde_json::json!({"id":8,"op":"snippet","name":"not"}),
        serde_json::json!({"id":9,"op":"snippet","name":"prnt"}),
        serde_json::json!({"id":10,"op":"find","text":"a","extra":1}),
    ];
    let input = reqs
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let out = invoke(&["serve"], input.as_bytes());
    let r: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(r.len(), reqs.len());
    let rev = r[0]["result"]["rev"].as_str().unwrap();
    assert_eq!(r[1]["result"], serde_json::json!({"pong":true,"rev":rev}));

    let stats = &r[2]["result"];
    assert_eq!(stats["source_bytes"], source.len());
    assert_eq!(stats["rev"], rev);
    assert_eq!(
        stats["definitions"],
        serde_json::json!({"fn":1,"test":1,"struct":1,"enum":1,"result":1,"extern":0,"import":0})
    );
    assert_eq!(stats["tests"], serde_json::json!(["scale_ok"]));
    assert_eq!(stats["test_count"], 1);
    assert_eq!(stats["statements"], 1);

    let found = &r[3]["result"];
    assert_eq!(
        found["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["scale", "scale_ok"]
    );
    assert_eq!(
        found["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["fn", "test"]
    );
    assert_eq!(found["tests"], serde_json::json!(["scale_ok"]));
    for d in found["definitions"].as_array().unwrap() {
        let start = d["start"].as_u64().unwrap() as usize;
        assert_eq!(d["line"], 1);
        assert_eq!(d["column"], start + 1);
        assert!(d["end"].as_u64().unwrap() > start as u64);
    }
    let reading = &r[4]["result"];
    assert_eq!(reading["definitions"][0]["name"], "Reading");
    assert_eq!(reading["definitions"][0]["kind"], "struct");
    assert_eq!(reading["tests"], serde_json::json!([]));
    assert_eq!(r[5]["result"]["definitions"], serde_json::json!([]));

    assert_eq!(r[6]["result"]["name"], "if");
    assert_eq!(r[6]["result"]["section"], "forms");
    assert!(r[6]["result"]["usage"].as_str().unwrap().contains("(if "));
    assert_eq!(r[7]["result"]["section"], "unary");
    assert!(
        r[7]["result"]["usage"]
            .as_str()
            .unwrap()
            .contains("(not BOOL)")
    );
    assert_eq!(r[8]["diagnostics"][0]["code"], "E_NAME");
    assert_eq!(r[8]["diagnostics"][0]["similar"], "print");
    assert!(
        r[8]["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("print")
    );
    assert_eq!(r[9]["diagnostics"][0]["code"], "E_REQUEST");
}

#[test]
fn serve_filters_tests() {
    let req = serde_json::json!({
        "id": 1,
        "op": "open",
        "source": "(test a (== 1 1)) (test b (== 2 3))",
        "reply": "brief",
        "run": {"tests": true, "filter": "a"},
    });
    let o = invoke(&["serve"], format!("{req}\n").as_bytes());
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["result"]["run"]["tests"]["passed"], 1, "{v}");
    assert_eq!(
        v["result"]["run"]["tests"]["failed"],
        serde_json::json!([]),
        "{v}"
    );
}

#[test]
fn diagnostic_hints_name_an_action_for_common_errors() {
    for (src, code, hint) in [
        ("(let n 3) (+= n 1)", "E_MUT", "change let to var"),
        (
            "(fn f () void (!) (g)) (fn g () void (print 3))",
            "E_EFFECT",
            "add the effect to the signature or split the function",
        ),
        ("(fn f () u64 (let x 1) (var x 2) x)", "E_DUP", "rename one"),
        ("(fn f () u64 5 6)", "E_UNUSED", "remove or use the value"),
        ("(fn f () u64 (if true 2))", "E_BRANCH", "add an else"),
        (
            "(fn main () u64 0)",
            "E_MAIN",
            "top-level statements or main only",
        ),
        ("(import 3)", "E_IMPORT", "expected a relative .larp path"),
        (
            "(struct S (x u8))(print (field (new S 1) y))",
            "E_NAME",
            "check the field name",
        ),
    ] {
        let d = &check(src)["diagnostics"][0];
        assert_eq!(d["code"], code, "{src}\n{d}");
        assert_eq!(d["hint"], hint, "{src}\n{d}");
    }
    let d = &check("(fn f () bool (== 1 false))")["diagnostics"][0];
    assert_eq!(d["hint"], "convert with (u64 VALUE)", "{d}");
    let d = &check("(fn f () u64 (/ 1 2 3))")["diagnostics"][0];
    assert_eq!(d["code"], "E_ARITY", "{d}");
    assert_eq!(d["hint"], d["usage"], "{d}");
    assert!(d["hint"].as_str().unwrap().contains("(/ A B)"), "{d}");
    let d = &check("(fn f ((a (ro u8)) (b (rw u8))) void (do)) (test t (buf a u8 5) (f a a) true)")
        ["diagnostics"][0];
    assert_eq!(d["code"], "E_ALIAS", "{d}");
    assert_eq!(
        d["hint"], "a writable argument must be the sole reference; pass a different buffer",
        "{d}"
    );
}

#[test]
fn common_aliases_suggest_larp_names() {
    for (call, name) in [
        (r#"(fn f () u64 (starts_with "a" "b"))"#, "text_starts"),
        (r#"(fn f () u64 (ends_with "a" "b"))"#, "text_ends"),
        ("(fn f () u64 (push_back 1 2))", "push"),
        ("(fn f () u64 (pop_back 1))", "pop"),
        ("(fn f () u64 (contains_key 1 2))", "find"),
        ("(fn f () u64 (get_or_insert 1 2))", "slot"),
        ("(fn f () u64 (substring 1 2 3))", "slice"),
        ("(fn f () u64 (index_of 1 2))", "find_eq"),
        ("(fn f () u64 (parse_int 1))", "parse"),
        ("(fn f () u64 (parseInt 1))", "parse"),
        ("(fn f () u64 (to_u64 1))", "u64"),
        ("(fn f () u64 (expect 1))", "unwrap"),
        ("(fn f () u64 (Some 1))", "ok"),
        ("(fn f () u64 (None))", "err"),
        ("(fn f () u64 (mut 1))", "var"),
        ("(fn f () u64 (println! 1))", "print"),
        ("(fn f () u64 (len_of 1))", "len"),
        ("(fn f () u64 (insert_at 1 2 3))", "put"),
        ("(fn f () u64 (remove_at 1 2))", "pop"),
        ("(fn f () u64 (swap_values 1 2))", "set"),
    ] {
        let d = &check(call)["diagnostics"][0];
        assert_eq!(d["code"], "E_FN", "{call}\n{d}");
        assert_eq!(d["similar"], name, "{call}\n{d}");
    }
}

#[test]
fn doc_unknown_topic_suggests_the_nearest_entry() {
    let out = invoke(&["doc", "prnt"], b"");
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("print"), "{err}");
    let v = json(&["doc", "prnt", "--json"], "");
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["diagnostics"][0]["code"], "E_NAME", "{v}");
    assert_eq!(v["diagnostics"][0]["similar"], "print", "{v}");
    let line = serde_json::json!({"id":1,"op":"doc","name":"prnt"}).to_string();
    let out = invoke(&["serve"], line.as_bytes());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["diagnostics"][0]["similar"], "print", "{v}");
    let known = invoke(&["doc", "print"], b"");
    assert!(known.status.success());
    assert!(String::from_utf8_lossy(&known.stdout).contains("print"));
    let far = invoke(&["doc", "zzzzzz"], b"");
    assert_eq!(far.status.code(), Some(1));
}

#[test]
fn lsp_publishes_diagnostics_and_answers_requests() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_larp"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let uri = "file:///bad.larp";
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"capabilities": {"textDocument": {}}}
        }),
    );
    let init = read_frame(&mut output);
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["serverInfo"]["name"], "larp");
    assert_eq!(
        init["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(init["result"]["capabilities"]["textDocumentSync"], 1);
    assert_eq!(init["result"]["capabilities"]["hoverProvider"], true);
    assert!(init["result"]["capabilities"]["completionProvider"].is_object());
    assert_eq!(init["result"]["capabilities"]["definitionProvider"], true);
    send_frame(
        &mut input,
        &serde_json::json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
    );
    let bad = "(fn f () u64\n  missing)\n";
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": {"textDocument": {
                "uri": uri, "languageId": "larp", "version": 1, "text": bad
            }}
        }),
    );
    let diag = read_frame(&mut output);
    assert_eq!(diag["method"], "textDocument/publishDiagnostics");
    assert_eq!(diag["params"]["uri"], uri);
    assert_eq!(diag["params"]["version"], 1);
    let first = &diag["params"]["diagnostics"][0];
    assert_eq!(first["code"], "E_NAME");
    assert_eq!(first["severity"], 1);
    assert_eq!(first["source"], "larp");
    assert_eq!(first["range"]["start"]["line"], 1);
    assert_eq!(first["range"]["start"]["character"], 2);
    assert_eq!(first["range"]["end"]["line"], 1);
    assert_eq!(first["range"]["end"]["character"], 9);
    assert!(first["message"].as_str().unwrap().contains("missing"));
    // Full sync replaces the text and clears the diagnostics.
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "method": "textDocument/didChange",
            "params": {
                "textDocument": {"uri": uri, "version": 2},
                "contentChanges": [{"text": "(fn f () u64\n  1)\n"}]
            }
        }),
    );
    let cleared = read_frame(&mut output);
    assert_eq!(cleared["method"], "textDocument/publishDiagnostics");
    assert_eq!(cleared["params"]["version"], 2);
    assert_eq!(cleared["params"]["diagnostics"], serde_json::json!([]));
    send_frame(
        &mut input,
        &serde_json::json!({"jsonrpc": "2.0", "method": "$/unknown", "params": {}}),
    );
    send_frame(
        &mut input,
        &serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "larp/unknown", "params": {}}),
    );
    let err = read_frame(&mut output);
    assert_eq!(err["id"], 2);
    assert_eq!(err["error"]["code"], -32601);
    send_frame(
        &mut input,
        &serde_json::json!({"jsonrpc": "2.0", "method": "textDocument/didClose",
            "params": {"textDocument": {"uri": uri}}}),
    );
    let closed = read_frame(&mut output);
    assert_eq!(closed["method"], "textDocument/publishDiagnostics");
    assert_eq!(closed["params"]["uri"], uri);
    assert_eq!(closed["params"]["diagnostics"], serde_json::json!([]));
    send_frame(
        &mut input,
        &serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null}),
    );
    let done = read_frame(&mut output);
    assert_eq!(done["id"], 3);
    assert!(done["result"].is_null());
    send_frame(
        &mut input,
        &serde_json::json!({"jsonrpc": "2.0", "method": "exit"}),
    );
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn lsp_hovers_completes_and_finds_definitions() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_larp"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let uri = "file:///ok.larp";
    let src = "(fn helper ((x u64)) u64 (+ x 1))\n(print (helper 1))\n";
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"capabilities": {}}
        }),
    );
    assert_eq!(read_frame(&mut output)["id"], 1);
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": {"textDocument": {
                "uri": uri, "languageId": "larp", "version": 1, "text": src
            }}
        }),
    );
    let diag = read_frame(&mut output);
    assert_eq!(diag["params"]["diagnostics"], serde_json::json!([]));
    // Hover over the definition and over a built-in form.
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/hover",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 0, "character": 4}}
        }),
    );
    let hover = read_frame(&mut output);
    assert_eq!(hover["id"], 2);
    assert_eq!(hover["result"]["contents"]["kind"], "markdown");
    let text = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(text.contains("helper") && text.contains("u64"), "{text}");
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "id": 3, "method": "textDocument/hover",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 1, "character": 1}}
        }),
    );
    let hover = read_frame(&mut output);
    let text = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(text.contains("print"), "{text}");
    // Completion includes forms, modules and the document's own definition.
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "id": 4, "method": "textDocument/completion",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 0, "character": 1}}
        }),
    );
    let items = read_frame(&mut output)["result"]
        .as_array()
        .unwrap()
        .clone();
    let find = |name: &str| {
        items
            .iter()
            .find(|item| item["label"] == name)
            .unwrap_or_else(|| panic!("missing completion {name}"))
    };
    assert_eq!(find("print")["kind"], 14);
    assert_eq!(find("helper")["kind"], 3);
    assert_eq!(find("std/json")["kind"], 14);
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "id": 5, "method": "textDocument/completion",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 0, "character": 6}}
        }),
    );
    let filtered = read_frame(&mut output)["result"]
        .as_array()
        .unwrap()
        .clone();
    assert!(filtered.iter().any(|item| item["label"] == "helper"));
    assert!(!filtered.iter().any(|item| item["label"] == "print"));
    // Definition of the call points at the top-level form.
    send_frame(
        &mut input,
        &serde_json::json!({
            "jsonrpc": "2.0", "id": 6, "method": "textDocument/definition",
            "params": {"textDocument": {"uri": uri}, "position": {"line": 1, "character": 9}}
        }),
    );
    let location = read_frame(&mut output);
    assert_eq!(location["result"]["uri"], uri);
    assert_eq!(location["result"]["range"]["start"]["line"], 0);
    assert_eq!(location["result"]["range"]["start"]["character"], 0);
    assert_eq!(location["result"]["range"]["end"]["line"], 0);
    assert_eq!(
        location["result"]["range"]["end"]["character"],
        src.lines().next().unwrap().len()
    );
    send_frame(
        &mut input,
        &serde_json::json!({"jsonrpc": "2.0", "id": 7, "method": "shutdown", "params": null}),
    );
    assert_eq!(read_frame(&mut output)["id"], 7);
    send_frame(
        &mut input,
        &serde_json::json!({"jsonrpc": "2.0", "method": "exit"}),
    );
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn lsp_exits_cleanly_on_malformed_framing() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_larp"))
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"Content-Length: nope\r\n\r\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
}
