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

#[test]
fn lists_grow_without_moving() {
    prints(
        "(list xs u64)
         (for i 0 100000 (push xs (* i i)))
         (let some (slice xs 3 5))
         (print (len xs) \" \" (sum xs) \" \" (pop xs) \" \" (len xs))
         (clear xs)
         (print (len xs) \" \" (get some 0) \" \" (get some 1))
         (print (push xs 7) \" \" (push xs 5) \" \" (get xs 0))
         (resize xs 4) (+= (get xs 3) 2) (put xs 2 9) (sort xs)
         (for x xs (print x))",
        "",
        "100000 333328333350000 9999800001 99999\n0 9 16\n0 1 7\n2\n5\n7\n9\n",
    );
    // What is resized away and back is zero again, and every pass is empty.
    prints(
        "(for k 0 2 (list xs i32) (print (len xs)) (push xs -1) (resize xs 0) (resize xs 1)
           (print (get xs 0)))",
        "",
        "0\n0\n0\n0\n",
    );
}

#[test]
fn a_list_has_a_limit() {
    let full = "(list xs u8 3) (push xs 1) (push xs 2) (push xs 3) (print 1) ";
    traps(&format!("{full} (push xs 4)"), "R_LIST", "(push xs 4)");
    traps(&format!("{full} (resize xs 4)"), "R_LIST", "(resize xs 4)");
    traps(&format!("{full} (append xs \"a\")"), "R_LIST", "(append xs");
    traps("(list xs u8) (pop xs)", "R_BOUNDS", "(pop xs)");
    traps("(list xs u8) (print (get xs 0))", "R_BOUNDS", "0))");
    rejects("(list xs u8 0)", "E_LENGTH");
    rejects("(list xs u64 999999999999999)", "E_LENGTH");
    rejects("(list xs u8) (push xs true)", "E_TYPE");
    rejects("(list xs u8) (append xs (slice xs 0 0))", "E_ALIAS");
    rejects("(list xs u32) (append xs 5)", "E_TYPE");
    rejects("(buf b u8 4) (push b 1)", "E_BUFFER");
}

#[test]
fn text_grows_by_appending() {
    prints(
        "(list out u8) (let t \"x y\")
         (append out \"n=\" 12 \" \" -7 \" \" 1.5 \" \" (f32 0.1) \" \" (fixed 2.5 0) \" \" true t)
         (push out '!')
         (print out) (write (slice out 0 4)) (print) (print (len (word out 1)))
         (for b (chunks 2) (append out b))
         (print out)",
        "abcde",
        "n=12 -7 1.5 0.1 2 truex y!\nn=12\n2\nn=12 -7 1.5 0.1 2 truex y!abcde\n",
    );
}

#[test]
fn lists_and_dicts_are_parameters() {
    prints(
        "(fn primes ((xs (list u64)) (n u64)) void
           (for i 2 n (if (== (count p xs (== (% i p) 0)) 0) (push xs i))))
         (fn total ((xs (ro u64))) u64 (sum xs))
         (fn id ((d dict) (names (list u64)) (w (ro u8))) u64
           (let k (slot d w)) (if (== k (len names)) (push names 0)) (+= (get names k) 1) k)
         (list ps u64) (primes ps 30) (print (len ps) \" \" (total ps) \" \" (total (slice ps 0 3)))
         (dict big) (list n u64) (dict small 2) (list m u64)
         (for w (words) (let k (id big n w)))
         (print (len big) \" \" (key big 1) \" \" (get n 0) \" \" (find big \"zz\"))
         (print (id small m \"q\") (id small m \"r\") (id small m \"q\"))",
        "a b a c a",
        "10 129 10\n3 b 3 3\n010\n",
    );
    traps(
        "(fn id ((d dict) (k u64)) u64 (slot d k)) (dict d 1) (print (id d 1) (id d 2))",
        "R_DICT",
        "(slot d k)",
    );
    let f = "(fn f ((a (list u8)) (b (ro u8))) void (push a 1)) ";
    rejects(
        &format!("{f} (list xs u8) (f xs (slice xs 0 0))"),
        "E_ALIAS",
    );
    rejects(&format!("{f} (buf xs u8 3) (f xs \"\")"), "E_BUFFER");
    rejects(&format!("{f} (list xs i8) (f xs \"\")"), "E_TYPE");
}

#[test]
fn a_dict_without_a_size_grows() {
    prints(
        "(dict d)
         (for i 0 200000 (assert (== (slot d (* i 7)) i)))
         (for i 0 200000 (assert (== (find d (* i 7)) i)))
         (print (len d) \" \" (find d 1) \" \" (slot d \"text\") \" \" (key d 200000))
         (for k 0 2 (dict e) (slot e k) (print (len e) (find e 0)))",
        "",
        "200000 200000 200000 text\n10\n11\n",
    );
    rejects(
        "(fn f ((n u64)) void (dict d) (if (> n 0) (f (- n 1)))) (f 3)",
        "E_LENGTH",
    );
}

#[test]
fn records_are_elements() {
    prints(
        "(enum Kind leaf pair) (struct P (x u8) (y f64))
         (struct Node (kind Kind) (at P) (left u32) (ok bool))
         (fn depth ((ns (ro Node)) (i u32)) u64
           (let n (get ns (u64 i)))
           (if (== (field n kind) (variant Kind leaf)) 1 (+ 1 (depth ns (field n left)))))
         (list ns Node) (buf fixed Node 2)
         (push ns (new Node (variant Kind leaf) (new P 1 2.5) 0 true))
         (push ns (new Node (variant Kind pair) (new P 3 4.5) 0 false))
         (set (field (get ns 1) left) 0)
         (+= (field (field (get ns 1) at) y) 1.0)
         (put fixed 1 (get ns 1))
         (var v (get ns 0)) (set (field (field v at) x) 9) (-= (field v left) 1)
         (print (depth ns 1) \" \" (field (field (get fixed 1) at) y) \" \" (field (field v at) x)
           \" \" (field v left) \" \" (field (get fixed 0) ok))
         (print (sum n ns (field (field n at) x)) \" \" (count n ns (field n ok)))
         (print (filter n ns (field n ok)) \" \" (field (field (get ns 0) at) y))",
        "",
        "2 5.5 9 4294967295 false\n4 1\n1 2.5\n",
    );
    traps(
        "(struct P (x u8)) (buf b P 2) (let i 2) (set (field (get b i) x) 1)",
        "R_BOUNDS",
        "i) x",
    );
    let p = "(struct P (x u8) (y u8)) (list ps P) ";
    rejects(&format!("{p} (sort ps)"), "E_TYPE");
    rejects(&format!("{p} (print (sum ps))"), "E_TYPE");
    rejects(
        &format!("{p} (let v (new P 1 2)) (print (find_eq ps v))"),
        "E_TYPE",
    );
    rejects(
        &format!("{p} (let v (new P 1 2)) (set (field v x) 3)"),
        "E_MUT",
    );
    rejects(
        &format!("{p} (fn f ((v (ro P))) void (set (field (get v 0) x) 3))"),
        "E_READONLY",
    );
}

#[test]
fn growth_is_reported_and_limited() {
    let src = "(list xs u32 1000) (push xs 1)";
    let v = check(src, &[]);
    assert_eq!(v["growing_bytes"], 4000, "{v}");
    assert_eq!(v["storage_bytes"], 16);
    assert_eq!(check(src, &["--max-storage", "4016"])["ok"], true);
    for option in ["--max-storage", "--max-bytes"] {
        assert_eq!(check(src, &[option, "4015"])["ok"], false);
    }
    assert_eq!(check("(list xs u32)", &[])["growing_bytes"], 1 << 30);
    assert!(check("(buf xs u32 9)", &[]).get("growing_bytes").is_none());
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn workers_can_recurse() {
    let src = "(fn deep ((n u64)) u64
           (let a (* n 3)) (let b (^ a 5)) (let c (+ b n)) (let d (* c a)) (let e (^ d b))
           (if (== n 0) 0 (+ (deep (- n 1)) a b c d e)))
         (print (== (parallel_sum deep 99990 99999 4) (sum i 99990 99999 (deep i))))";
    let mut f = tempfile::Builder::new().suffix(".larp").tempfile().unwrap();
    f.write_all(src.as_bytes()).unwrap();
    let o = larp(
        &["run", f.path().to_str().unwrap(), "--backend", "fast"],
        b"",
    );
    assert_eq!(String::from_utf8_lossy(&o.stdout), "true\n", "{o:?}");
}
