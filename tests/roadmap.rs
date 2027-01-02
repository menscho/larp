use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn invoke(args: &[&str], src: &str) -> Output {
    let mut p = Command::new(env!("CARGO_BIN_EXE_larp"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin.take().unwrap().write_all(src.as_bytes()).unwrap();
    p.wait_with_output().unwrap()
}
fn data(args: &[&str], src: &str) -> Value {
    let p = invoke(args, src);
    let r: Value = serde_json::from_slice(&p.stdout).unwrap_or_else(|_| panic!("{p:?}"));
    assert_eq!(r["ok"], p.status.success(), "{r}");
    r
}
fn check(src: &str) -> Value {
    data(&["check", "-", "--json"], src)
}
fn reject(src: &str, code: &str) {
    let v = check(src);
    assert_eq!(v["diagnostics"][0]["code"], code, "{v}");
}
fn run(src: &str, expected: &[u8]) {
    let p = invoke(&["run", "-"], src);
    assert!(p.status.success(), "{p:?}");
    assert_eq!(p.stdout, expected);
}

#[test]
fn holes_split_merge_and_reinitialize() {
    let src = "(buf a u8 256)(buf hold u8 16)(put hold 1 77)(put a 5 88)
        (buf b u8 64)(buf c u8 192)(assert (== (get b 5) 0))(put b 63 9)(put c 9 44)
        (print(sum c))(print(sum b))(buf d u8 256)(print(sum d))(print(sum hold))";
    let r = check(src);
    assert_eq!(r["storage_bytes"], 272, "{r}");
    assert_eq!(r["buffer_bytes"], 784);
    run(src, b"44\n9\n0\n77\n");
}
#[test]
fn elements_keep_their_width_for_every_observer() {
    let s = "(buf a u64 120)(put a 0 255)(print (+ (get a 0) 18446744073709551615))(print(sum a))";
    run(s, b"254\n255\n");
    for (extra, out) in [
        ("(put a 2 4294967296)(print(sum a))", "4294967551"),
        ("(print(get(slice a 2 4)1))", "0"),
        ("(map x a (+ x 1))(print(sum a))", "375"),
        ("(put a 3 (+ 1 1))(print(sum a))", "257"),
    ] {
        run(
            &format!("{s}{extra}"),
            format!("254\n255\n{out}\n").as_bytes(),
        );
    }
    let s =
        "(fn f ((x (rw u64))) void (put x 0 65536))(buf a u64 6)(put a 1 1)(f a)(print (sum a))";
    run(s, b"65537\n");
}
#[test]
fn pointwise_fusion_preserves_intermediate_types_and_order() {
    let s = "(buf b u8 7)(map i b (+ i 255))(map j b (+ j 2))(print(sum b))";
    run(s, b"7\n");
    for (op, out) in [
        ("(get b 0)", "1785"),
        ("(/ j 2)", "889"),
        (
            "(do (print j) j)",
            "255\n255\n255\n255\n255\n255\n255\n1785",
        ),
    ] {
        let s = format!("(buf b u8 7)(map i b (+ i 255))(map j b {op})(print(sum b))");
        run(&s, format!("{out}\n").as_bytes());
    }
    let s = "(fn f () u64 (buf b u8 8)(for i 0 (len b)(put b i 42))(sum b))(print(f))";
    run(&s.replace("42", "(get b 0)"), b"0\n");
    run(s, b"336\n");
}
#[test]
fn output_is_bounded_and_flushed_on_trap() {
    let s = "(fn p ((x u64)) void (print x))(for i 0 8 (p i))(assert false)";
    assert_eq!(check(s)["output_buffer_bytes"], 8192);
    assert_eq!(
        data(&["check", "-", "--max-storage", "0", "--json"], s)["output_buffer_bytes"],
        0
    );
    let p = invoke(&["run", "-"], s);
    assert_eq!(p.status.code(), Some(101));
    assert_eq!(p.stdout, b"0\n1\n2\n3\n4\n5\n6\n7\n");
    let p = invoke(&["run", "-", "--max-output", "5"], s);
    assert_eq!(p.stdout, b"0\n1\n");
    assert_eq!(p.stderr, b"R_OUTPUT\n");
    let p = invoke(&["run", "-", "--timeout-ms", "100"], "(while true (flush))");
    assert!(
        String::from_utf8_lossy(&p.stderr).contains("E_TIMEOUT"),
        "{p:?}"
    );
}
#[test]
fn named_types_are_checked_and_propagate_errors() {
    let types = "(enum State good bad)(struct Pair (left u64)(right u64))(result Ratio u64)";
    let s = format!(
        "{types}(fn calc ((p Pair)) Ratio
        (if (== (field p right) 0)(err Ratio 7)(ok Ratio (/ (field p left)(field p right)))))
        (let r(calc(new Pair 144 12)))(print (is_ok r))(print (unwrap r))
        (print(error(calc(new Pair 4 0))))(print (!= (variant State good)(variant State bad)))"
    );
    run(&s, b"true\n12\n7\ntrue\n");
    reject(
        &format!("{types}(print (+ (variant State good)(variant State bad)))"),
        "E_TYPE",
    );
    reject(&format!("{types}(let t (new Pair 0))"), "E_ARITY");
    reject(&format!("{types}(let v (variant State missing))"), "E_NAME");
    let p = invoke(
        &["run", "-"],
        &format!("{types}(print(unwrap(err Ratio 8)))"),
    );
    assert!(p.stderr.starts_with(b"R_RESULT@"));
}
#[test]
fn text_views_and_json_roundtrip() {
    let s = r#"(let text "a\u0000\u03bb\ud83d\udc1f")
        (print(utf8_len text))(print(len text))(buf b u8 128)(buf d u8 32)
        (let m(json_quote text b))(let n(json_unquote(slice b 0 m)d))
        (print(text_eq text(slice d 0 n)))
        (let k(json_get "{\"\\u0061\":[true,{\"n\":1.2e-7}]}" "a" b))(write b k)
        (print(json_valid "[01]"))(print(json_valid "\"\\ud800\""))
        (put d 0 255)(print(utf8_valid d))"#;
    run(s, b"4\n8\ntrue\n[true,{\"n\":1.2e-7}]false\nfalse\nfalse\n");
    reject("(let a \"abc\")(put a 0 1)", "E_READONLY");
    reject("(buf a u8 5)(let n(json_quote a a))", "E_ALIAS");
}
#[test]
fn document_edits_invalidate_dependencies_and_rollback() {
    let src = "(fn a () u64 1)(fn b () u64 (a))(fn c () u64 3)(print (+ (b)(c)))";
    let reqs = [
        json!({"op":"open","source":src}),
        json!({"op":"patch","source":"(fn a () u64 12345)"}),
        json!({"op":"patch","source":"(fn a () u64 nope)"}),
        json!({"op":"get"}),
        json!({"op":"patch","source":"(fn c () u64 (b))"}),
        json!({"op":"patch","source":"(fn a () u64 (c 1))"}),
        json!({"op":"patch","source":"(fn a () u8 0)"}),
        json!({"op":"patch","source":"(fn c () u64 (buf t u8 10)(sum t))","max_storage":9}),
        json!({"op":"close"}),
        json!({"op":"get"}),
    ];
    let input = reqs
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let out = invoke(&["serve"], &input);
    let r: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(r[1]["result"]["reused_functions"], 2, "{r:?}");
    assert_eq!(r[2]["diagnostics"][0]["code"], "E_NAME");
    assert_eq!(r[3]["result"]["source"], src.replace("64 1)", "64 12345)"));
    assert_eq!(r[4]["ok"], true);
    for (i, c) in [(5, "E_ARITY"), (6, "E_TYPE"), (7, "E_STORAGE")] {
        assert_eq!(r[i]["diagnostics"][0]["code"], c, "{r:?}");
    }
    assert_eq!(r[9]["result"]["source"], "");
}
#[test]
fn ping_stats_and_find_keep_the_open_revision_across_rejected_edits() {
    let src = "(fn a () u64 1)(fn b () u64 (a))(test t (== (b) 1))(print (b))";
    let reqs = [
        json!({"op":"open","source":src}),
        json!({"op":"apply","base":"stale","edits":[{"put":"(fn a () u64 nope)"}]}),
        json!({"op":"ping"}),
        json!({"op":"stats"}),
        json!({"op":"find","text":"a"}),
    ];
    let input = reqs
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let out = invoke(&["serve"], &input);
    let r: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let rev = r[0]["result"]["rev"].as_str().unwrap();
    assert_eq!(r[1]["diagnostics"][0]["code"], "E_STALE", "{r:?}");
    assert_eq!(r[2]["result"], json!({"pong":true,"rev":rev}), "{r:?}");
    let stats = &r[3]["result"];
    assert_eq!(stats["rev"], rev);
    assert_eq!(
        stats["definitions"],
        json!({"fn":2,"test":1,"struct":0,"enum":0,"result":0,"extern":0,"import":0})
    );
    assert_eq!(stats["tests"], json!(["t"]));
    assert_eq!(stats["statements"], 1);
    assert_eq!(
        r[4]["result"]["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["a"]
    );
    assert_eq!(r[4]["result"]["tests"], json!([]));
}

#[test]
fn verified_fixes_and_advisor() {
    for s in ["(prnt 42)", "(print 1", "(print 1))", "(let n 5)(set n 42)"] {
        let r = check(s);
        let f = &r["diagnostics"][0]["fix"];
        assert!(f.is_object(), "{r}");
        let mut next = s.to_owned();
        next.replace_range(
            f["start"].as_u64().unwrap() as usize..f["end"].as_u64().unwrap() as usize,
            f["replacement"].as_str().unwrap(),
        );
        assert_eq!(check(&next)["ok"], true);
    }
    let r = data(
        &["optimize", "-", "--json"],
        "(var n 0)(set n (+ n 2))(print n)",
    );
    assert_eq!(r["suggestions"][0]["replacement"], "(+= n 2)");
    let src = "(fn f ((x i8)) i8 (+ x 1))";
    let r = data(&["gentests", "-", "--json"], src);
    assert_eq!(
        data(
            &["test", "-", "--json"],
            &format!("{src}\n{}", r["source"].as_str().unwrap())
        )["passed"],
        1
    );
}
#[test]
fn modules_are_local_bounded_and_unique() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("main.larp");
    let lib = root.path().join("lib.larp");
    std::fs::write(
        &main,
        "(import \"lib.larp\")(import \"lib.larp\")(print(double 21))",
    )
    .unwrap();
    std::fs::write(&lib, "(fn double ((x u64)) u64 (+ x x))").unwrap();
    let p = invoke(&["run", main.to_str().unwrap()], "");
    assert_eq!(p.stdout, b"42\n", "{p:?}");
    std::fs::write(&lib, "(import \"main.larp\")").unwrap();
    assert_eq!(
        data(&["check", main.to_str().unwrap(), "--json"], "")["diagnostics"][0]["code"],
        "E_IMPORT"
    );
    reject("(import \"lib.larp\")", "E_IMPORT");
}
#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn direct_matches_checked_backend_and_declines_traps() {
    for src in [
        r#"(print "a\u0000\u03bb")(print (+ 18446744073709551615 1))(print true)"#,
        "(fn sq ((x u64)) u64 (* x x))(print(sum i 0 200 (sq i)))",
        "(fn main () i32 (print 7) 13)",
        "(fn main () i32 0)",
        // The width comes from the arm that is not taken.
        "(print (- -0 1)) (print (+ (if false (u8 1) 255) 1))",
    ] {
        let b = invoke(&["eval", "-"], src);
        for backend in ["direct", "fast"] {
            let dir = tempfile::tempdir().unwrap();
            let exe = dir.path().join("program.exe");
            let args = ["build", "-", "--json", "--backend", backend, "-o"];
            let args = [&args[..], &[exe.to_str().unwrap()]].concat();
            assert_eq!(data(&args, src)["backend"], backend);
            let a = Command::new(exe).output().unwrap();
            assert!(a.stderr.is_empty(), "{a:?}");
            assert_eq!(a.status.code(), b.status.code());
            assert_eq!(a.stdout, b.stdout);
        }
    }
    for s in ["(print(/ 1 0))", "(print(sum(ints)))"] {
        assert_eq!(
            data(&["build", "-", "--backend", "direct", "--json"], s)["diagnostics"][0]["code"],
            "E_BACKEND"
        );
    }
}
#[test]
fn worker_restrictions_and_checked_platform_calls() {
    run(
        "(fn sq ((i u64)) u64 (* i i))(print(parallel_sum sq 1 101 4))(print(parallel_sum sq 3 2 4))",
        b"338350\n0\n",
    );
    for body in ["(print i)i", "(sum (ints))"] {
        reject(
            &format!(
                "(fn f ((i u64)) u64 {body})(fn g ((i u64)) u64 (f i))(print(parallel_sum g 0 9))"
            ),
            "E_EFFECT",
        );
    }
    reject(
        "(test f (buf t u8 4)(== (file_read \"x\" t) 0))",
        "E_EFFECT",
    );
    reject("(app \"hi\"(button \"x\" (let r(start_job x 1))))", "E_UI");
    reject("(app \"hi\"(meter t 102))", "E_UI");
    reject("(buf b u8 3)(print(http_get \"file:///x\" b))", "E_URL");
}

#[test]
fn a_patch_checks_only_what_it_can_change() {
    let source = "(fn n () u64 1)(fn sq ((x u64)) u64 (* x x))(fn div ((x u64)) u64 (/ 42 x))(print(sq(div(n))))";
    let edited = source.replacen("u64 1)", "u64 1234)", 1);
    let reqs = [
        json!({"op":"open","source":source}),
        json!({"op":"patch","source":"(fn n () u64 1234)"}),
        json!({"op":"open","source":edited}),
    ];
    let input = reqs
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let out = invoke(&["serve"], &input);
    let mut rows = out
        .stdout
        .split(|&v| v == b'\n')
        .skip(1)
        .map(|row| serde_json::from_slice::<Value>(row).unwrap()["result"].take());
    let (mut patched, mut fresh) = (rows.next().unwrap(), rows.next().unwrap());
    assert_eq!(patched["reused_functions"], 2);
    for r in [&mut patched, &mut fresh] {
        let r = r.as_object_mut().unwrap();
        r.remove("reused_functions");
        r.remove("checked_functions");
    }
    assert_eq!(patched, fresh);
}

#[test]
fn single_use_copy_elision_observes_bounds_and_late_reads() {
    let src = "(buf tmp u8 256)(write tmp (copy \"abc\" tmp))";
    run(src, b"abc");
    let late = format!("{src}(print(get tmp 0))");
    run(&late, b"abc97\n");
    let trap = invoke(&["run", "-"], &src.replace("256", "2"));
    assert_eq!(trap.status.code(), Some(101));
    assert!(trap.stderr.starts_with(b"R_BOUNDS"));
}

#[test]
fn skipped_arms_still_set_the_result_width() {
    let source = "(fn f () u8 1)
        (print (- (if false (i8 1) 0) 1))
        (print (+ (if false (f) 255) 1))
        (print (- (if false -1 0) 1))
        (print (/ (if false 1.0 1) 2))";
    run(source, b"-1\n0\n-1\n0.5\n");
}

#[test]
fn doc_topics_suggest_the_nearest_entry() {
    let out = invoke(&["doc", "prnt"], "");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("print"));
    let input = json!({"id":1,"op":"doc","name":"prnt"}).to_string();
    let out = invoke(&["serve"], &input);
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["diagnostics"][0]["similar"], "print", "{r}");
    let known = invoke(&["doc", "forms"], "");
    assert!(known.status.success());
    let unknown = invoke(&["doc", "zzzzzz"], "");
    assert_eq!(unknown.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&unknown.stderr).contains("did you mean"));
}
