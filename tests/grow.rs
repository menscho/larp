//! Recursion and memory that grows, through the evaluator and the built-in
//! generator. The C route declines these programs.
use serde_json::Value;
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

/// The common result of the evaluator and the generated code.
fn all(src: &str, input: &str) -> Output {
    let mut f = tempfile::Builder::new().suffix(".larp").tempfile().unwrap();
    f.write_all(src.as_bytes()).unwrap();
    let path = f.path().to_str().unwrap();
    let o = larp(&["eval", path], input.as_bytes());
    if cfg!(all(windows, target_arch = "x86_64")) {
        let fast = larp(&["run", path, "--backend", "fast"], input.as_bytes());
        assert_eq!(o, fast, "{src}");
    }
    o
}
fn prints(src: &str, input: &str, expected: &str) {
    let o = all(src, input);
    assert_eq!(String::from_utf8_lossy(&o.stdout), expected, "{src} {o:?}");
    assert!(o.status.success() && o.stderr.is_empty(), "{src} {o:?}");
}
/// The trap must point at the first place where `form` stands.
fn traps(src: &str, code: &str, form: &str) {
    let o = all(src, "");
    let want = format!("{code}@{}\n", src.find(form).unwrap());
    assert_eq!(String::from_utf8_lossy(&o.stderr), want, "{src}");
    assert_eq!(o.status.code(), Some(101));
}
fn check(src: &str, options: &[&str]) -> Value {
    let args = [&["check", "-", "--json"], options].concat();
    serde_json::from_slice(&larp(&args, src.as_bytes()).stdout).unwrap()
}
fn rejects(src: &str, code: &str) {
    let v = check(src, &[]);
    assert_eq!(v["diagnostics"][0]["code"], code, "{src} {v}");
}

#[test]
fn functions_call_themselves_and_each_other() {
    prints(
        "(fn fib ((n u64)) u64 (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2)))))
         (fn even ((n u64)) bool (if (== n 0) true (odd (- n 1))))
         (fn odd ((n u64)) bool (if (== n 0) false (even (- n 1))))
         (fn gcd ((a u64) (b u64)) u64 (if (== b 0) a (gcd b (% a b))))
         (print (fib 20) \" \" (even 1001) \" \" (gcd 48 180))",
        "",
        "6765 false 12\n",
    );
}

#[test]
fn every_activation_has_its_own_buffers() {
    prints(
        "(fn f ((n u64) (out (rw u64))) u64
           (buf mine u64 3) (buf flags bool 9)
           (if (> n 0) (do (put mine 2 (f (- n 1) out)) (put flags 8 true)))
           (put mine 0 n)
           (if (> n 0) (+= (get mine 0) (f (- n 1) mine)))
           (+= (get out 1) 1)
           (+ (get mine 0) (get mine 1) (get mine 2) (count_eq flags true)))
         (buf top u64 2)
         (print (f 5 top) \" \" (get top 1))",
        "",
        "145 6\n",
    );
}

#[test]
fn calls_nest_a_fixed_number_of_times() {
    let src = "(fn down ((n u64)) u64 (buf b u8 40) (put b 39 1)
                 (if (== n 0) 0 (+ (u64 (get b 39)) (down (- n 1)))))
               (print (down LIMIT))";
    prints(&src.replace("LIMIT", "99999"), "", "99999\n");
    traps(&src.replace("LIMIT", "100000"), "R_STACK", "(down (- n 1))");
    // Both functions count together, and output before the trap stays.
    let o = all(
        "(fn a ((n u64)) void (if (== n 99999) (print \"last\")) (b (+ n 1)))
         (fn b ((n u64)) void (if (== n 99999) (print \"last\")) (a (+ n 1)))
         (a 0)",
        "",
    );
    assert_eq!(o.stdout, b"last\n");
    assert!(o.stderr.starts_with(b"R_STACK@"));
}

#[test]
fn effects_and_limits_reach_around_a_cycle() {
    rejects(
        "(fn a ((n u64)) void (!) (b n)) (fn b ((n u64)) void (c n) (a n)) (fn c ((n u64)) void (print n))",
        "E_EFFECT",
    );
    rejects(
        "(fn a ((n u64)) void (a n) (b)) (fn b () void (for x (ints) (print x))) (for w (words) (a 1))",
        "E_EFFECT",
    );
    let src = "(fn a ((n u64)) u64 (buf b u8 100) (if (== n 0) (len b) (a (- n 1)))) (print (a 1))";
    let v = check(src, &[]);
    assert_eq!(v["growing_bytes"], 112 * 100_000);
    assert_eq!(v["functions"][0]["recursive"], true);
    assert_eq!(v["storage_bytes"], 0);
    let v = check(src, &["--max-storage", "4096"]);
    assert_eq!(v["diagnostics"][0]["code"], "E_STORAGE");
    rejects(
        "(fn a ((n u64)) void (buf b u8 100000000) (a n))",
        "E_LENGTH",
    );
    let o = larp(
        &["run", "-", "--backend", "cc"],
        b"(fn a ((n u64)) u64 (a n)) (print (a 1))",
    );
    assert!(String::from_utf8_lossy(&o.stderr).contains("E_BACKEND"));
}
