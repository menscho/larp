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
    if cfg!(any(
        larp_jit,
        all(
            target_os = "macos",
            any(target_arch = "aarch64", target_arch = "x86_64")
        )
    )) {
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
    assert_eq!(v["storage_bytes"], 8);
    let v = check(src, &["--max-storage", "4096"]);
    assert_eq!(v["diagnostics"][0]["code"], "E_STORAGE");
    rejects(
        "(fn a ((n u64)) void (buf b u8 100000000) (a n))",
        "E_LENGTH",
    );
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
    assert_eq!(v["storage_bytes"], 32);
    assert_eq!(check(src, &["--max-storage", "4032"])["ok"], true);
    for (option, most) in [("--max-storage", "4031"), ("--max-bytes", "4015")] {
        assert_eq!(check(src, &[option, most])["ok"], false);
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

const GENERIC: &str = "(struct P (x i32) (y f64))
(fn most ((a T) (b T)) T (if (> a b) a b))
(fn swap ((xs (rw T)) (i u64) (j u64)) void (let t (get xs i)) (put xs i (get xs j)) (put xs j t))
(fn total ((xs (ro T))) T (var s (T 0)) (for x xs (+= s x)) s)
(fn insert ((xs (list T)) (i u64) (x T)) void
  (var k (len xs)) (push xs x)
  (while (> k i) (swap xs (- k 1) k) (-= k 1)))
(fn show ((a A) (b B)) B (print a ',' b) b)
(fn down ((n u64) (x T)) T (if (== n 0) x (down (- n 1) x)))
";

#[test]
fn generic_functions_fit_every_type() {
    let main = "(buf b i32 3) (put b 0 -5) (put b 2 2) (swap b 0 2) (print (get b 0) ' ' (total b))
        (list ps P) (insert ps 0 (new P 1 1.5)) (insert ps 0 (new P 2 2.5)) (insert ps 1 (new P 3 3.5))
        (for p ps (print (field p x) ' ' (field p y)))
        (list q bool) (insert q 0 true) (insert q 0 false) (print (get q 0) (get q 1))
        (print (show (i8 -1) (show 2.5 true)))
        (print (field (down 9 (new P 1 2.5)) y) ' ' (down 99999 (u8 7)))
        (print (down 100000 (f32 1)))";
    let src = format!("{GENERIC}{main}").replace("' '", "\" \"");
    let o = all(&src, "");
    let text = "2 -3\n2 2.5\n3 3.5\n1 1.5\nfalsetrue\n2.544true\n-144true\ntrue\n2.5 7\n";
    assert_eq!(String::from_utf8_lossy(&o.stdout), text, "{o:?}");
    let at = src.find("(down (- n").unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        format!("R_STACK@{at}\n")
    );
}

#[test]
fn a_bare_number_follows_the_other_arguments() {
    prints(
        &format!("{GENERIC}(print (most 3 (i8 -4)) (most (u8 250) 251) (most 1.5 2))"),
        "",
        "32512\n",
    );
    let wrong = format!("{GENERIC}(print (most 300 (u8 1)))");
    rejects(&wrong, "E_NUMBER");
    rejects(&format!("{GENERIC}(print (most 1 (i8 2) 3))"), "E_ARITY");
    rejects(&format!("{GENERIC}(print (most (u8 1) (i8 2)))"), "E_TYPE");
}

#[test]
fn generic_functions_are_checked_for_each_type() {
    let v = check(
        &format!("{GENERIC}(let p (most (new P 1 2.0) (new P 1 2.0)))"),
        &[],
    );
    let text = v["diagnostics"][0]["message"].as_str().unwrap();
    assert!(text.ends_with("(T is P)"), "{v}");
    rejects("(fn f () T (T 0)) (print 1)", "E_TYPE");
    rejects("(fn f ((a u64)) T (T 0)) (print 1)", "E_TYPE");
    // A declared type is an ordinary type, whatever its name.
    rejects("(struct T (x u8)) (fn f ((a T)) T a) (f 3)", "E_TYPE");
    let v = check(&format!("{GENERIC}(print (most 1 2) (most 1.5 2))"), &[]);
    let names: Vec<_> = (v["functions"].as_array().unwrap().iter())
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names[6..], ["main", "most:u64", "most:f64"]);
    assert_eq!(v["functions"][0]["generic"], true);
}

#[test]
fn an_edit_reaches_the_instances() {
    let old =
        "(fn most ((a T) (b T)) T (if (> a b) a b)) (fn f ((x u64)) u64 (most x 5)) (print (f 3))";
    let requests = [
        serde_json::json!({"op":"open","source":old}),
        serde_json::json!({"op":"apply","run":{"stdin":""},
            "edits":[{"put":"(fn most ((a T) (b T)) T (if (> a b) b a))"}]}),
        serde_json::json!({"op":"apply","run":{"stdin":""},
            "edits":[{"put":"(fn f ((x u64)) u64 (u64 (most (f64 x) 2)))"}]}),
    ];
    let o = larp(
        &["serve"],
        requests.map(|r| format!("{r}\n")).concat().as_bytes(),
    );
    let replies: Vec<Value> = (String::from_utf8(o.stdout).unwrap().lines())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies[1]["result"]["run"]["stdout"], "3\n", "{replies:?}");
    assert_eq!(replies[2]["result"]["run"]["stdout"], "2\n", "{replies:?}");
}

const KINDS: &str = "(enum Kind num add sub)
(struct Inner (x i32) (y f64))
(struct Node (kind Kind) (n u64) (in Inner))
(list ns Node)
(for i 0 6 (push ns (new Node (match (% i 3) (0 num) (1 add) (else sub)) (% (* i 7) 4) (new Inner -1 2.5))))
";

#[test]
fn a_path_reaches_a_field_of_an_element() {
    prints(
        &format!(
            "{KINDS}(put ns 1 in y 9.5) (+= (get ns 1 in x) 5) (set (get ns 2 n) 40) (put ns 0 kind sub)
             (print (get ns 1 in y) \" \" (get ns 1 in x) \" \" (get ns 2 n) \" \" (get ns 0 kind))"
        ),
        "",
        "9.5 4 40 sub\n",
    );
    let src = format!("{KINDS}(put ns 66 n 1)");
    let at = src.find("66").unwrap();
    let error = all(&src, "").stderr;
    assert_eq!(error, format!("R_BOUNDS@{at}\n").as_bytes());
}

#[test]
fn match_covers_every_variant() {
    let value = "(fn value ((k Kind)) u64 (match k (num 1) ((add sub) 2)))";
    prints(
        &format!(
            "{KINDS}{value}(for n ns (print (value (field n kind)) (match (field n n) ((0 1) \"low\") (else \"high\"))))
             (match (get ns 0 kind) (num (match (len ns) (6 (print \"six\")) (else 0))) ((add sub) (print 2)))
             (print (match true (true 'a') (false 'b')))"
        ),
        "",
        "1low\n2high\n2high\n1low\n2low\n2high\nsix\n97\n",
    );
    let message = |src: String| {
        let v = check(&src, &[]);
        v["diagnostics"][0]["message"].as_str().unwrap().to_owned()
    };
    let missing = format!("{KINDS}(print (match (get ns 0 kind) (num 1) (add 2)))");
    assert_eq!(message(missing), "no clause for sub");
    let unknown = format!("{KINDS}(print (match (get ns 0 kind) (nun 1) (else 2)))");
    assert!(message(unknown).ends_with("'nun', expected num, add, sub"));
    rejects("(match 3 (1 (print 1)))", "E_BRANCH");
    rejects("(match 3 (else 1) (3 2))", "E_ARITY");
    // A function of the program wins over the form.
    prints(
        "(fn match ((a u64) (b u64)) u64 (+ a b)) (print (match 1 2))",
        "",
        "3\n",
    );
}

#[test]
fn a_condition_sorts_anything_and_keeps_ties() {
    prints(
        &format!(
            "{KINDS}(sort ns a b (> (field a n) (field b n)))
             (for n ns (print (field n n) \" \" (field n kind)))
             (buf t i32 5) (for i 0 5 (put t i (- 3 (i32 (* i i))))) (sort (slice t 1 5) a b (< (abs a) (abs b)))
             (for x t (print x))"
        ),
        "",
        "3 add\n3 sub\n2 sub\n1 num\n0 num\n0 add\n3\n-1\n2\n-6\n-13\n",
    );
    prints(
        "(dict d) (list order u64)
         (for w (words) (if (== (find d w) (len d)) (push order (slot d w))))
         (sort order a b (text_lt (key d a) (key d b)))
         (for w order (print (key d w)))",
        "pear fig pea apple pear",
        "apple\nfig\npea\npear\n",
    );
    // The struct ends with padding that nobody writes.
    prints(
        "(struct P (a u32) (b u8)) (list ps P) (for i 0 2 (push ps (new P (- 9 (u32 i)) (u8 i))))
         (sort ps x y (< (field x a) (field y a))) (for p ps (print (field p a) (field p b)))",
        "",
        "81\n90\n",
    );
    rejects("(buf b u8 3) (sort b x y (do (break) true))", "E_LOOP");
    rejects(&format!("{KINDS}(sort ns)"), "E_TYPE");
}

#[test]
fn conditions_select_text_and_enums_print_their_names() {
    prints(
        "(enum Color red green) (list out u8) (var c red_or) (let name \"x\")
         (for i 0 2 (append out (if (== i 0) \"first \" name) (cond ((== i 1) \"!\") (else \",\")) c) (set c green))
         (print out) (let _ (len out)) (let _ (push out 'z')) (for _ 0 2 (print (len (if true \"abc\" out))))"
            .replace("red_or", "(variant Color red)")
            .as_str(),
        "",
        "first ,redx!green\n3\n3\n",
    );
    rejects("(buf a u8 3) (buf b u8 3) (print (if true a b))", "E_ALIAS");
    rejects("(buf a u8 3) (wipe (if true a \"b\"))", "E_READONLY");
    rejects("(let _ 3) (print _)", "E_NAME");
}

/// Names that differ only in their last digits must not share a few chains.
/// The same names with the digits in front show what a lookup should cost.
#[cfg(larp_jit)]
#[test]
fn similar_names_spread_over_a_dict() {
    let time = |name: &str, last: u32| {
        let src = format!(
            r#"(dict d 8192) (var sum 0) (buf name u8 12)
            (copy "{name}" (slice name 0 12))
            (for i 0 2000000
              (var n (% (* i 5167) 8192))
              (for k 0 4 (put name (- {last} k) (u8 (+ 48 (% n 10)))) (set n (/ n 10)))
              (+= sum (slot d name)))
            (print (len d) " " (> sum 0))"#
        );
        let dir = tempfile::tempdir().unwrap();
        let (file, exe) = (dir.path().join("a.larp"), dir.path().join("a.exe"));
        std::fs::write(&file, src).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_larp"))
            .args([
                "build".as_ref(),
                file.as_os_str(),
                "-o".as_ref(),
                exe.as_os_str(),
            ])
            .output()
            .unwrap();
        assert!(built.status.success());
        let once = || {
            let start = std::time::Instant::now();
            let out = Command::new(&exe).output().unwrap();
            assert_eq!(out.stdout, b"8192 true\n");
            start.elapsed()
        };
        (0..7).map(|_| once()).min().unwrap()
    };
    let (front, back) = (time("0000merchant", 3), time("merchant0000", 11));
    assert!(back < 2 * front, "{back:?} instead of {front:?}");
}
