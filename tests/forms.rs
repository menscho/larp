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
                assert_eq!(first, &o, "{mode:?}");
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
fn shared_objects_alias_and_plain_values_copy() {
    prints(
        r#"(struct Counter (value u64))
        (fn add ((c (shared Counter)) (n u64)) void (+= (field c value) n))
        (fn keep ((c (shared Counter))) (shared Counter) c)
        (let a (shared (new Counter 41)))
        (let b a)
        (let old (unbox a))
        (add b 1)
        (print (field a value) " " (field b value) " " (field old value))
        (let c (keep (shared (new Counter 7))))
        (add c 2)
        (print (field c value))"#,
        "",
        "42 42 41\n9\n",
    );
}

#[test]
fn local_object_fields_keep_value_semantics_and_escaping_handles_keep_identity() {
    prints(
        r#"(struct C (n u64))
        (struct P (item (shared C)) (v u64))
        (fn read_p ((p P) (k u64)) u64 (+ (field (field p item) n) k))
        (let orig (new C 3))
        (let tmp (box orig))
        (print (field tmp n) " " (do (set (field tmp n) 5) (field tmp n)) " " (field orig n))
        (let c (shared (new C 9)))
        (var pair (new P c 1))
        (let p (shared pair))
        (set (field p item) (shared (new C 40)))
        (print (read_p pair (do (set (field pair item) (field p item)) 2)))
        (let saved pair)
        (let alias saved)
        (set (field pair item) c)
        (+= (field (field p item) n) 2)
        (print (read_p alias 0) " " (field c n))
        (let escaping (shared (new C 6)))
        (let other (if true escaping c))
        (set (field other n) 7)
        (print (field escaping n))"#,
        "",
        "3 5 3\n11\n42 9\n7\n",
    );
}

#[test]
fn shared_lists_own_slots_and_transfer_popped_items() {
    prints(
        r#"(struct C (n u64))
        (fn add ((xs (list (shared C))) (i u64)) void
          (let c (shared (new C i))) (push xs c))
        (fn make_scratch ((i u64)) u64
          (list xs (shared C) 1) (add xs i) (pop xs) i)
        (fn make () (shared C)
          (list xs (shared C) 4)
          (for i 1 5 (add xs i))
          (let first (get xs 0))
          (put xs 0 (get xs 1))
          (set (get xs 1) (get xs 1))
          (+= (field (get xs 0) n) 5)
          (for c xs (+= (field c n) 1))
          (print (field first n) " " (sum c xs (field c n)) " " (count c xs (== (field c n) 9)))
          (pop xs)
          (return (pop xs)))
        (let saved (make))
        (for i 0 1000 (let _ (make_scratch i)))
        (print (field saved n))"#,
        "",
        "1 27 2\n4\n",
    );
}

#[test]
fn shared_lists_append_with_their_own_references() {
    prints(
        r#"(struct C (n u64))
        (struct Row (tag u8) (child (shared C)))
        (fn fill ((xs (list (shared C))) (i u64)) void
          (let a (shared (new C i)))
          (push xs a) (push xs (shared (new C (+ i 1)))))
        (fn round ((i u64)) u64
          (list a (shared C) 2) (list b (shared C) 5)
          (fill a i)
          (push b (get a 1))
          (append b a a)
          (+= (field (get a 0) n) 10)
          (clear a)
          (let total (sum c b (field c n)))
          (if (== (% i 2) 0) (return total))
          (fill a 0)
          (+ total (len b)))
        (list ps Row 2) (list qs Row 3)
        (push ps (new Row 1 (shared (new C 5))))
        (append qs ps ps)
        (+= (field (field (get ps 0) child) n) 1)
        (release ps)
        (print (sum q qs (field (field q child) n)) " " (len qs) " " (len ps))
        (print (round 20) " " (round 21))
        (var all 0)
        (for i 0 3000 (+= all (round i)))
        (print all)"#,
        "",
        "12 2 0\n123 133\n22569000\n",
    );
    traps(
        "(struct C (n u64))(list a (shared C) 2)(list b (shared C) 3)
         (push a (shared (new C 1)))(push a (shared (new C 2)))(append b a a)",
        "",
        "R_LIST",
    );
}

#[test]
fn read_only_lists_lend_their_objects() {
    prints(
        r#"(struct C (n u64))
        (struct Row (tag u8) (child (shared C)))
        (fn value ((c (ro (box C)))) u64 (field c n))
        (fn at ((xs (ro (list (shared C)))) (i u64)) u64 (value (get xs i)))
        (fn both ((xs (ro (list (shared C)))) (ys (ro (list (shared C))))) u64
          (let first (get xs 0))
          (+ (sum x xs (value x)) (count y ys (> (field y n) 1)) (len xs) (field first n) (at ys 1)))
        (fn rows ((rs (ro (list Row)))) u64
          (var total 0)
          (for r rs
            (let c (field r child))
            (+= total (+ (value c) (u64 (field r tag)) (field (field (get rs 0) child) n))))
          total)
        (list xs (shared C) 3)
        (let c (shared (new C 1)))
        (push xs c) (push xs (shared (new C 7)))
        (print (both xs xs))
        (for x xs (+= (field x n) (at xs 0)))
        (print (at xs 0) " " (at xs 1))
        (list rs Row 2)
        (push rs (new Row 4 c)) (push rs (new Row 5 (get xs 1)))
        (print (rows rs) " " (at xs (do (pop xs) 0)))"#,
        "",
        "19\n2 9\n24 2\n",
    );
    for (body, code) in [
        ("(push xs (shared (new C 1)))", "E_READONLY"),
        ("(pop xs)", "E_READONLY"),
        ("(clear xs)", "E_READONLY"),
        ("(release xs)", "E_READONLY"),
        ("(append xs ys)", "E_READONLY"),
        ("(put xs 0 (shared (new C 1)))", "E_READONLY"),
        ("(set (get xs 0) (shared (new C 1)))", "E_READONLY"),
        ("(+= (field (get xs 0) n) 1)", "E_READONLY"),
        ("(for x xs (+= (field x n) 1))", "E_READONLY"),
        ("(for x xs (push ys x))", "E_READONLY"),
        ("(let x (get xs 0)) (+= (field x n) 1)", "E_READONLY"),
        ("(var x (get xs 0))", "E_READONLY"),
        ("(push ys (get xs 0))", "E_READONLY"),
        ("(append ys xs)", "E_READONLY"),
        ("(change xs)", "E_READONLY"),
        ("(bump (get xs 0))", "E_READONLY"),
        ("(let _ (sum x xs (do (bump x) 1)))", "E_READONLY"),
        ("(let _ (count x xs (do (bump x) true)))", "E_READONLY"),
        ("(let x (get xs true))", "E_TYPE"),
        ("(let n (field (get xs nope) n))", "E_NAME"),
        ("(let s (slice xs 0 1))", "E_TYPE"),
        ("(two ys ys)", "E_ALIAS"),
    ] {
        rejects(
            &format!(
                "(struct C (n u64))(fn change ((a (list (shared C)))) void (clear a))
                 (fn bump ((c (shared C))) void (+= (field c n) 1))
                 (fn two ((a (ro (list (shared C)))) (b (list (shared C)))) void (clear b))
                 (fn f ((xs (ro (list (shared C)))) (ys (list (shared C)))) void {body})"
            ),
            code,
        );
    }
    rejects("(fn f ((xs (ro (list u64)))) u64 (len xs))", "E_PARAM");
    traps(
        "(struct C (n u64))(fn f ((xs (ro (list (shared C))))) u64 (field (get xs 1) n))
         (list xs (shared C) 2)(push xs (shared (new C 1)))(print (f xs))",
        "",
        "R_BOUNDS",
    );
}

#[test]
fn shared_lists_release_nested_fields_on_all_exits() {
    prints(
        r#"(struct C (n u64))
        (struct P (tag u8) (child (shared C)))
        (struct Pair (left P) (right P))
        (fn pick ((xs (list Pair))) P (field (get xs 0) left))
        (fn run ((i u64)) P
          (list rows Pair 2)
          (let p (new P 1 (shared (new C i))))
          (push rows (new Pair p p))
          (let saved (pick rows))
          (set (field (field (get rows 0) left) child) (shared (new C 7)))
          (+= (field (field (field (get rows 0) right) child) n) 1)
          (push rows (get rows 0))
          (if (== (% i 2) 0) (return saved))
          (release rows)
          (push rows (new Pair p saved))
          (clear rows)
          saved)
        (var total 0)
        (for i 0 1000
          (list xs P 2)
          (push xs (run i))
          (+= total (field (field (get xs 0) child) n))
          (if (== i 999) (break))
          (if (== (% i 2) 0) (continue))
          (set (get xs 0) (get xs 0)))
        (print total)"#,
        "",
        "500500\n",
    );
}

#[test]
fn shared_lists_preserve_limits_and_bounds() {
    let head = "(struct C (n u64))(list xs (shared C) 3)";
    let check = |limit| {
        larp(
            &["check", "-", "--json", "--max-bytes", limit],
            head.as_bytes(),
        )
    };
    // Two header words, three slots and three possible 16-byte children.
    let report: Value = serde_json::from_slice(&check("88").stdout).unwrap();
    assert_eq!(report["growing_bytes"], 72, "{report}");
    let report: Value = serde_json::from_slice(&check("87").stdout).unwrap();
    assert_eq!(report["diagnostics"][0]["code"], "E_BUDGET");
    for (body, code, at) in [
        ("(pop xs)", "R_BOUNDS", "(pop"),
        ("(let _ (get xs 0))", "R_BOUNDS", "0"),
        (
            "(for i 0 4 (push xs (shared (new C i))))",
            "R_LIST",
            "(push",
        ),
    ] {
        let src = format!("{head}(print 42){body}");
        let o = Program::new(&src).all(b"", &[]);
        assert_eq!(o.status.code(), Some(101));
        assert_eq!(o.stdout, b"42\n");
        assert_eq!(
            o.stderr,
            format!("{code}@{}\n", src.rfind(at).unwrap()).as_bytes()
        );
    }
}

#[test]
fn shared_lists_reject_uninitialized_slots_and_invalidating_borrows() {
    for (body, code) in [
        ("(list ys (shared C))", "E_TYPE"),
        ("(list ys (box C) 1)", "E_TYPE"),
        ("(resize xs 1)", "E_TYPE"),
        ("(append xs xs)", "E_ALIAS"),
        ("(let s (slice xs 0 0))", "E_TYPE"),
        ("(sort xs)", "E_TYPE"),
        ("(for x xs (clear xs))", "E_ALIAS"),
        ("(for x xs (empty xs))", "E_ALIAS"),
        ("(let _ (get xs (do (release xs) 0)))", "E_ALIAS"),
        ("(put xs 0 (pop xs))", "E_ALIAS"),
        ("(set (field (get xs 0) n) (do (empty xs) 1))", "E_ALIAS"),
        ("(let _ (sum c xs (do (pop xs) (field c n))))", "E_ALIAS"),
    ] {
        rejects(
            &format!(
                "(struct C (n u64))(fn empty ((a (list (shared C)))) void (clear a))(list xs (shared C) 2){body}"
            ),
            code,
        );
    }
}

#[test]
fn shared_fields_keep_children_through_value_copies_and_replacement() {
    prints(
        r#"(struct Cell (v u64))
        (struct Pair (left (shared Cell)) (tag u8) (right (shared Cell)))
        (struct Outer (id u8) (pair Pair))
        (fn swap ((p Pair)) Pair (new Pair (field p right) 4 (field p left)))
        (fn make ((n u64)) (shared Outer)
          (let c (shared (new Cell n)))
          (shared (new Outer 3 (new Pair c 2 c))))
        (let root (make 41))
        (let saved (unbox root))
        (let other (box (new Outer 7 (swap (field saved pair)))))
        (+= (field (field (field saved pair) left) v) 1)
        (set (field (field root pair) left) (shared (new Cell 5)))
        (set (field other pair) (swap (field root pair)))
        (print (field (field (field other pair) left) v) " "
               (field (field (field other pair) right) v) " "
               (field (field (field saved pair) left) v))
        (let child (field (field (make 17) pair) right))
        (print (field child v))"#,
        "",
        "42 5 42\n17\n",
    );
}

#[test]
fn shared_fields_pin_the_selected_object_across_reentrant_updates() {
    prints(
        r#"(struct C (n u64))
        (struct Parent (c (shared C)))
        (fn replace ((p (shared Parent))) u64
          (set (field p c) (shared (new C 90))) 2)
        (let p (shared (new Parent (shared (new C 7)))))
        (let old (field p c))
        (+= (field (field p c) n) (replace p))
        (print (field old n) " " (field (field p c) n))
        (var q (unbox p))
        (+= (field (field q c) n) (do (set q (new Parent old)) 1))
        (print (field (field p c) n) " " (field (field q c) n))
        (for i 0 1000
          (set (field p c) (do (let _ (replace p)) (field p c)))
          (set (field p c) (field p c))
          (+= (field (field p c) n) (replace p)))
        (print (field (field p c) n))"#,
        "",
        "9 90\n91 9\n90\n",
    );
}

#[test]
fn shared_fields_clean_up_partial_constructors_and_last_owners() {
    prints(
        r#"(struct Leaf (v u64))
        (struct Branch (item (shared Leaf)) (tag u8))
        (struct Root (a (shared Branch)) (b (shared Branch)))
        (fn make ((i u64)) (shared Branch)
          (let c (shared (new Leaf i)))
          (shared (new Branch c 0)))
        (fn choose ((i u64)) (shared Branch)
          (let a (make i))
          (let tree (box (new Root a (if (== (% i 2) 0) (return a) (make 1)))))
          (field tree a))
        (var last (choose 0))
        (for i 1 2001
          (let r (shared (new Root (choose i) last)))
          (set last (field r a))
          (let _ (new Root (make 4) (if (== (% i 2) 0) (continue) (make 3))))
          (let _ (box (unbox r))))
        (print (field (field last item) v))"#,
        "",
        "2000\n",
    );
}

#[test]
fn shared_fields_budget_includes_descendants_and_rejects_overflow() {
    let src = b"(struct C (n u64))
        (struct P (c (shared C)))
        (struct Root (a (shared P)) (b (shared P)))
        (fn copy ((r Root)) void (let saved r))";
    // Each of two links can keep a 16-byte P and its 16-byte C alive.
    let out = larp(&["check", "-", "--json", "--max-bytes", "64"], src);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["growing_bytes"], 64, "{report}");
    let out = larp(&["check", "-", "--json", "--max-bytes", "63"], src);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["diagnostics"][0]["code"], "E_BUDGET");

    let mut deep = String::from("(struct T0 (v u64))");
    for i in 0..64 {
        deep.push_str(&format!(
            "(struct T{} (a (shared T{i})) (b (shared T{i})))",
            i + 1
        ));
    }
    deep.push_str("(fn f ((x T64)) void (buf b u8 5) (let saved x))");
    rejects(&deep, "E_LENGTH");
}

#[test]
fn shared_fields_keep_output_and_trap_position() {
    let src = r#"(struct C (n u8))
        (struct P (c (shared C)))
        (let p (box (new P (shared (new C 255)))))
        (let saved (unbox p))
        (print (field (field saved c) n))
        (set (field (field p c) n) (+! (field (field saved c) n) 1))"#;
    let o = Program::new(src).all(b"", &[]);
    let at = src.rfind('1').unwrap();
    assert_eq!(o.status.code(), Some(101));
    assert_eq!(o.stdout, b"255\n");
    assert_eq!(o.stderr, format!("R_OVERFLOW@{at}\n").as_bytes());
}

#[test]
fn shared_fields_cannot_cycle_or_escape_through_raw_storage() {
    rejects("(struct Loop (next (shared Loop)))", "E_TYPE");
    rejects(
        "(struct A (b (shared B)))(struct B (a (shared A)))",
        "E_TYPE",
    );
    for (body, code) in [
        ("(struct Bad (field (box C)))", "E_TYPE"),
        ("(struct Bad (field (shared u64)))", "E_TYPE"),
        ("(result Bad Outer)", "E_TYPE"),
        ("(buf b Outer 2)", "E_TYPE"),
        ("(list b Outer)", "E_TYPE"),
        ("(dict d Outer)", "E_TYPE"),
        ("(fn bad ((x (ro Outer))) void (assert true))", "E_TYPE"),
        (
            "(fn bad ((x T)) T x)(let _ (bad (new P (shared (new C 1)))))",
            "E_TYPE",
        ),
        (
            "(let x (new P (shared (new C 1))))(set (field x c) (shared (new C 2)))",
            "E_MUT",
        ),
        (
            "(fn f ((b (rw u8)) (p P) (i u64)) void (assert true))(buf b u8 5)(parallel 2 f b (new P (shared (new C 0))))",
            "E_TYPE",
        ),
    ] {
        rejects(
            &format!("(struct C (v u64))(struct P (c (shared C)))(struct Outer (p P)){body}"),
            code,
        );
    }
}

#[test]
fn boxes_transfer_ownership_and_borrow_without_copying() {
    prints(
        r#"(struct Pos (x i8) (y f64))
        (struct Item (tag u8) (pos Pos))
        (fn make ((early bool)) (box Item)
          (var p (box (new Item 3 (new Pos -2 1.5))))
          (if early (return p))
          (+= (field (field p pos) x) 1)
          p)
        (fn move_y ((p (box Item))) void (+= (field (field p pos) y) 2.0))
        (let a (make false))
        (let b (make true))
        (move_y a)
        (print (field (field a pos) x) " " (field (field b pos) x))
        (print (field (field (unbox a) pos) y) " " (field (field b pos) y))
        (print (field (make true) tag))"#,
        "",
        "-1 -2\n3.5 1.5\n3\n",
    );
}

#[test]
fn shared_objects_survive_rebinding_and_control_flow() {
    prints(
        r#"(struct C (n u64))
        (fn choose ((n u64) (v (shared C))) (shared C)
          (let temp (shared (new C n)))
          (if (== n 0) (return v))
          (cond ((== n 1) temp) (else (choose (- n 1) temp))))
        (fn read_first ((x (shared C)) (y (shared C))) u64 (field x n))
        (var a (shared (new C 6)))
        (print (read_first a (do (set a (shared (new C 8))) (shared (new C 9)))))
        (let old a)
        (+= (field a n) (do (set a (choose 3 a)) 4))
        (set a a)
        (print (field old n) " " (field a n))
        (set a (if true (do (let t (shared (new C 42))) t) old))
        (print (field a n) " " (field (choose 0 a) n))"#,
        "",
        "6\n12 1\n42 42\n",
    );
}

#[test]
fn object_borrows_preserve_the_selected_value() {
    prints(
        r#"(struct C (n u64))
        (fn first ((x (shared C)) (y u64)) u64 (+ (field x n) y))
        (fn read_old ((stop bool)) u64
          (var p (shared (new C 41)))
          (let x (first (if stop (return 7) p) (do (set p (shared (new C 8))) 1)))
          (+ x (field p n)))
        (fn early () u64 (first (return 11) 0))
        (fn discard ((_ (box C))) u64
          (let _ (box (new C 99)))
          (field _ n))
        (print (read_old false) " " (read_old true) " " (early) " " (discard (box (new C 3))))"#,
        "",
        "50 7 11 3\n",
    );
}

#[test]
fn object_returns_transfer_one_owner() {
    prints(
        r#"(struct C (n u64))
        (fn make ((n u64)) (shared C)
          (let a (shared (new C n)))
          (let b (do a))
          (if (== (% n 2) 0) (return b))
          a)
        (var sum_n 0)
        (for i 0 1000
          (let c (make i))
          (let d (make 1))
          (+= sum_n (+ (field c n) (field d n))))
        (print sum_n)"#,
        "",
        "500500\n",
    );
}

#[test]
fn object_budget_counts_blocks_once_and_includes_allocator_storage() {
    let src = br#"(struct P (n u8))
        (fn inc ((p (shared P))) void (+= (field p n) 1))
        (let a (shared (new P 0)))
        (let alias a)
        (let b (box (unbox a)))
        (inc alias)
        (set (field b n) (field a n))"#;
    let check = |src: &[u8], option, limit| {
        let out = larp(&["check", "-", "--json", option, limit], src);
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let report = check(src, "--max-bytes", "24");
    assert_eq!(report["growing_bytes"], 24, "{report}");
    // Both sites have a fixed offset. Only the arena address needs storage.
    assert_eq!(report["storage_bytes"], 8);
    assert_eq!(check(src, "--max-storage", "32")["ok"], true);
    for (flag, n, code) in [
        ("--max-bytes", "23", "E_BUDGET"),
        ("--max-storage", "31", "E_STORAGE"),
    ] {
        assert_eq!(check(src, flag, n)["diagnostics"][0]["code"], code);
    }

    // A replacement may need both objects, plus a cursor and a free list.
    let dynamic = b"(struct P (n u8))(var a (shared (new P 0)))(set a (shared (new P 1)))";
    let report = check(dynamic, "--max-storage", "56");
    assert_eq!(report["growing_bytes"], 32, "{report}");
    assert_eq!(report["storage_bytes"], 24);
    assert_eq!(
        check(dynamic, "--max-storage", "55")["diagnostics"][0]["code"],
        "E_STORAGE"
    );
}

#[test]
fn object_replacement_only_needs_a_free_list_for_its_own_type() {
    let src = "(struct P (n u64))
        (struct Pair (a u64) (b u64))
        (fn step ((p (shared P))) u64
          (let before (box (unbox p)))
          (+ 1 (field before n)))
        (var p (shared (new P 0)))
        (for i 0 100
          (let pair (shared (new Pair (step p) i)))
          (set p (shared (new P (field pair a)))))
        (print (field p n))";
    let out = larp(
        &["check", "-", "--json", "--max-storage", "88"],
        src.as_bytes(),
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["growing_bytes"], 64, "{report}");
    assert_eq!(report["storage_bytes"], 24);
    prints(src, "", "100\n");
}

#[test]
fn object_sites_follow_cached_functions_after_an_edit() {
    let src = "(struct P (n u64))(fn a () u64 1)(fn b () void
               (let p (shared (new P 42)))(print (field p n)))(b)";
    let r = serve(&[
        json!({"op":"open","source":src,"reply":"brief"}),
        json!({"op":"apply","edits":[{"put":"(fn a () u64 12345)"}],"reply":"full"}),
        json!({"op":"apply","edits":[{"put":"(fn a () u64 12)"}],"cases":[{"stdout":"42\n"}]}),
    ]);
    assert_eq!(r[1]["result"]["reused_functions"], 2, "{r:?}");
    assert_eq!(r[1]["result"]["storage_bytes"], 8, "{r:?}");
    assert_eq!(r[2]["result"]["cases"]["passed"], 1, "{r:?}");
}

#[test]
fn objects_reuse_blocks_on_every_scope_exit() {
    prints(
        r#"(struct Tiny (v u8))
        (fn read_it ((x (shared Tiny)) (n u64)) u64 (+ (u64 (field x v)) n))
        (fn step ((n u64)) u64
          (let x (box (new Tiny 4)))
          (if (== n 0) (return (u64 (field x v))))
          (read_it (shared (unbox x)) (do (if (== n 1) (return 5)) n)))
        (var total 0)
        (for i 0 2000
          (let d (shared (new Tiny (u8 i))))
          (let _ (box (unbox d)))
          (for j 0 3
            (let x (shared (unbox d)))
            (if (== j 0) (continue))
            (if (== j 2) (break))
            (+= total (step (% i 2)))))
        (print total)"#,
        "",
        "9000\n",
    );
}

#[test]
fn object_aliases_keep_output_and_trap_position() {
    let src = r#"(struct C (n u8))
        (let p (shared (new C 255)))
        (let q p)
        (print (field p n))
        (set (field q n) (+! (field q n) 1))"#;
    let o = Program::new(src).all(b"", &[]);
    let at = src.rfind('1').unwrap();
    assert_eq!(o.status.code(), Some(101));
    assert_eq!(o.stdout, b"255\n");
    assert_eq!(o.stderr, format!("R_OVERFLOW@{at}\n").as_bytes());
}

#[test]
fn object_aliases_outlive_the_iteration_that_allocated_them() {
    prints(
        r#"(struct C (v u64))
        (var a (shared (new C 0)))
        (var b a)
        (for i 1 101
          (let next (shared (new C i)))
          (if (== (% i 2) 0) (do (set a next) (continue)))
          (set b next))
        (print (field a v) " " (field b v))
        (let _ (box (unbox b)))"#,
        "",
        "100 99\n",
    );
}

#[test]
fn object_ownership_and_type_errors() {
    for (body, code) in [
        ("(let a (box 3))", "E_TYPE"),
        ("(let a (shared true))", "E_TYPE"),
        ("(let a (box (new C 1)))(let b a)", "E_ALIAS"),
        ("(var a (box (new C 1)))(set a (box (new C 2)))", "E_MUT"),
        ("(fn f ((x T)) T x)(let a (f (shared (new C 1))))", "E_TYPE"),
        (
            "(fn f ((x (box C))) void (assert true))(f (shared (new C 1)))",
            "E_TYPE",
        ),
        ("(fn bad ((a (box C))) (box C) a)", "E_ALIAS"),
        (
            "(fn f ((a (box C)) (b (box C))) void (assert true))(let a (box (new C 1)))(f a a)",
            "E_ALIAS",
        ),
        ("(let a (shared (new C 1)))(print (u64 a))", "E_TYPE"),
        ("(let a (shared (new C 1)))(print a)", "E_TYPE"),
        ("(let a (shared (new C 1)))(let b (+ a a))", "E_TYPE"),
        ("(let a (new C 1))(set (field a v) 2)", "E_MUT"),
        (
            "(fn f ((b (rw u8)) (a (shared C)) (i u64)) void (set (field a v) 0))(buf b u8 5)(parallel 2 f b (shared (new C 0)))",
            "E_TYPE",
        ),
    ] {
        rejects(&format!("(struct C (v u64)){body}"), code);
    }
}

#[test]
fn read_only_objects_pass_through_calls() {
    prints(
        r#"(struct C (v u64))
        (struct In (c (shared C)) (n i64))
        (struct P (in In) (c (shared C)))
        (fn get_v ((c (ro (box C)))) u64 (field c v))
        (fn same ((a (ro (box P))) (b (ro (shared P)))) u64
          (+ (get_v (field a c)) (field (field (field b in) c) v) (field (unbox (field a c)) v)))
        (fn outer ((p (ro (box P))) (n u64)) u64 (+ (same p p) n))
        (fn seen ((a (ro (box C))) (b (shared C))) u64 (+= (field b v) 1) (field a v))
        (fn kept ((c (ro (box C))) (p (shared P))) u64
          (set (field p c) (shared (new C 90))) (field c v))
        (fn held ((p (ro (box P))) (q (shared P))) u64 (kept (field p c) q))
        (let c (shared (new C 5)))
        (let b (box (new P (new In c -3) c)))
        (print (outer b 1) " " (get_v c) " " (same b (shared (unbox b))))
        (print (seen c c) " " (seen (shared (new C 2)) c) " " (field c v))
        (var x (shared (new C 1)))
        (print (seen x (do (set x (shared (new C 8))) (shared (new C 3)))) " " (get_v x))
        (let p (shared (new P (new In c 0) (shared (new C 30)))))
        (print (held p p) " " (get_v (field p c)))
        (list xs (shared C) 2)
        (push xs c)
        (let own (box (new C 4)))
        (print (get_v (get xs 0)) " " (get_v own) " " (get_v (box (new C 6))) " " (sum i xs (get_v i)))"#,
        "",
        "16 5 15\n6 2 7\n1 8\n30 90\n7 4 6 7\n",
    );
}

#[test]
fn names_for_parts_of_read_only_objects_keep_them_alive() {
    prints(
        r#"(struct C (v u64))
        (struct P (c (shared C)) (n u8))
        (struct O (p P) (k (shared P)))
        (fn get_v ((c (ro (box C)))) u64 (field c v))
        (fn drop_all ((q (shared O))) void
          (let fresh (shared (new C 1)))
          (set (field (field q p) c) fresh)
          (set (field q k) (shared (new P fresh 1)))
          (for i 0 9 (let _ (shared (new C (+ i 100))))))
        (fn look ((o (ro (box O))) (q (shared O)) (show bool)) u64
          (let same o)
          (let c (field (field same p) c))
          (let all (unbox o))
          (let k (field all k))
          (let n (field k n))
          (let deep (field (unbox k) c))
          (drop_all q)
          (if show (print (field c v) " " (get_v c) " " n " " (field deep v) " " (field (field (field all p) c) v)))
          (if (== n 1) (return 0))
          (+ (get_v (field (field o k) c)) (get_v deep)))
        (fn run ((i u64) (show bool)) u64
          (let o (shared (new O (new P (shared (new C i)) 2) (shared (new P (shared (new C (* i 2))) 3)))))
          (+ (look o o show) (look o o show)))
        (print (run 20 true))
        (for i 0 3000 (let _ (run i false)))
        (print (run 7 false))"#,
        "",
        "20 20 3 40 20\n1 1 1 1 1\n41\n15\n",
    );
}

#[test]
fn read_only_objects_reject_every_way_to_change_them() {
    for (body, code) in [
        (
            "(fn f ((c (ro (shared C)))) void (set (field c v) 1))",
            "E_READONLY",
        ),
        (
            "(fn f ((c (ro (box C)))) void (+= (field c v) 1))",
            "E_READONLY",
        ),
        (
            "(fn f ((c (ro (box C)))) void (set c (box (new C 1))))",
            "E_READONLY",
        ),
        // What the object refers to is read-only as well.
        (
            "(fn f ((p (ro (box P)))) void (+= (field (field p c) v) 1))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box O)))) void (+= (field (field (field p p) c) v) 1))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P)))) void (set (field p c) (shared (new C 1))))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P)))) void (+= (field (field (unbox p) c) v) 1))",
            "E_READONLY",
        ),
        // So is every name for a part of it.
        (
            "(fn f ((c (ro (box C)))) void (let d c) (+= (field d v) 1))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P)))) void (let c (field p c)) (+= (field c v) 1))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P)))) void (let c (field p c)) (let d c) (set (field d v) 1))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P)))) void (let q (unbox p)) (+= (field (field q c) v) 1))",
            "E_READONLY",
        ),
        (
            "(fn f ((o (ro (box O)))) void (let p (field o p)) (+= (field (field p c) v) 1))",
            "E_READONLY",
        ),
        // No handle that permits a change can leave it.
        ("(fn f ((c (ro (box C)))) void (var d c))", "E_READONLY"),
        (
            "(fn f ((p (ro (box P)))) void (var c (field p c)))",
            "E_READONLY",
        ),
        ("(fn f ((c (ro (box C)))) (box C) c)", "E_READONLY"),
        ("(fn f ((c (ro (box C)))) (box C) (return c))", "E_READONLY"),
        (
            "(fn f ((p (ro (box P)))) (shared C) (field p c))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P)))) (shared C) (let c (field p c)) c)",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P)))) (shared C) (let c (field p c)) (return c))",
            "E_READONLY",
        ),
        ("(fn f ((p (ro (box P)))) P (unbox p))", "E_READONLY"),
        (
            "(fn f ((p (ro (box P)))) void (let q (new P (field p c))))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P)))) void (let d (if true (field p c) (shared (new C 1)))))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P))) (q (shared P))) void (let c (field p c)) (set (field q c) c))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P))) (xs (list (shared C)))) void (push xs (field p c)))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P))) (xs (list P))) void (let q (unbox p)) (push xs q))",
            "E_READONLY",
        ),
        (
            "(fn f ((p (ro (box P)))) void (let b (box (unbox p))))",
            "E_READONLY",
        ),
        (
            "(fn g ((c (box C))) void (assert true))(fn f ((c (ro (box C)))) void (g c))",
            "E_READONLY",
        ),
        (
            "(fn g ((c (shared C))) void (assert true))(fn f ((p (ro (box P)))) void (g (field p c)))",
            "E_READONLY",
        ),
        (
            "(fn g ((c (shared C))) void (assert true))(fn f ((p (ro (box P)))) void (let c (field p c)) (g c))",
            "E_READONLY",
        ),
        (
            "(fn g ((p P)) void (assert true))(fn f ((o (ro (box O)))) void (g (field o p)))",
            "E_READONLY",
        ),
        // One borrow that writes still has to be the only one.
        (
            "(fn f ((a (ro (box C))) (b (box C))) void (assert true))(let a (box (new C 1)))(f a a)",
            "E_ALIAS",
        ),
        (
            "(fn f ((a (box C)) (b (ro (box C)))) void (assert true))(let a (box (new C 1)))(f a a)",
            "E_ALIAS",
        ),
        (
            "(fn f ((c (ro (box C)))) void (assert true))(f (shared (new P (shared (new C 1)))))",
            "E_TYPE",
        ),
        (
            "(fn f ((c (ro (box C)))) void (assert true))(f 1)",
            "E_TYPE",
        ),
        (
            "(fn f ((c (ro (box C)))) void (assert true))(f (new C 1))",
            "E_TYPE",
        ),
        (
            "(fn f ((c (ro (shared u64)))) void (assert true))",
            "E_TYPE",
        ),
        ("(fn f ((c (rw (shared C)))) void (assert true))", "E_PARAM"),
        (
            "(fn f ((b (rw u8)) (c (ro (box C))) (i u64)) void (assert true))(buf b u8 5)(parallel 2 f b (shared (new C 0)))",
            "E_TYPE",
        ),
    ] {
        rejects(
            &format!("(struct C (v u64))(struct P (c (shared C)))(struct O (p P)){body}"),
            code,
        );
    }
    let src = "(struct C (v u64))(fn f ((c (ro (box C)))) void (let d c) (+= (field d v) 1))";
    let out = larp(&["check", "-"], src.as_bytes());
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("'d' is read-only"), "{text}");
}

#[test]
fn read_only_objects_have_one_type_for_both_owners() {
    let report = larp(
        &["check", "-", "--json"],
        b"(struct C (v u64))(fn f ((c (ro (shared C)))) u64 (field c v))(print (f (box (new C 1))))",
    );
    let v: Value = serde_json::from_slice(&report.stdout).unwrap();
    let f = v["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "f")
        .unwrap();
    assert_eq!(f["params"][0]["type"], "(ro (box C))", "{v}");
}

#[test]
fn text_and_collection_helpers() {
    prints(
        r#"(import "std/text")(import "std/collections")
        (list out u8)(trim " \tHello \r\n" out)(lower " WoRLD" out)(upper "!" out)
        (replace_all "xxxyxx" "xx" "a" out)(replace_all "b" "" "oops" out)
        (pad_left "9" 3 '0' out)(hex_u64 255 out)(hex_u64 0 out)(print out)
        (print (contains "" "") (ends_with "hello" "lo") (text_find "aab" "ab") (text_find "a" "aa"))
        (struct P (x i32))(list xs P)(push xs (new P 2))(push xs (new P 5))
        (reverse xs)(print (field (swap_remove xs 0) x) (field (last_or xs (new P 0)) x))
        (fill_all xs (new P 8))(print (field (pop_or xs (new P 0)) x) (field (first_or xs (new P 1)) x))"#,
        "",
        "Hello world!axyab009ff0\ntruetrue11\n52\n81\n",
    );
}

#[test]
fn generic_queue_keeps_fifo_order_across_transfers() {
    prints(
        r#"(import "std/collections")
        (struct P (x i32))(list front P)(list back P)(let empty (new P -1))
        (print (field (dequeue_or front back empty) x))
        (push back (new P 1))(push back (new P 2))
        (print (field (queue_front front back empty) x) (len front) (len back))
        (print (field (dequeue_or front back empty) x))
        (push back (new P 3))
        (print (field (queue_front front back empty) x))
        (for i 0 3 (print (field (dequeue_or front back empty) x)))
        (list a i64 1)(list b i64 1)(push b 42)(print (dequeue_or a b -1))"#,
        "",
        "-1\n102\n1\n2\n2\n3\n-1\n42\n",
    );
    rejects(
        r#"(import "std/collections")(list a i64)(print (dequeue_or a a -1))"#,
        "E_ALIAS",
    );
}

#[test]
fn typed_tables_and_lazy_defaults() {
    prints(
        r#"(dict d i64)
        (fn add ((d (dict i64)) (k (ro u8))) void (insert d k (+ (lookup d k 0) 1)))
        (add d "a")(add d "a")(insert d 123 -4)
        (assert (== (+ 1 (lookup d "a" 0)) 3))
        (print (lookup d "a" (/ 1 0)) " " (lookup d 123 0) " " (lookup d "no" -2) " " (len d))
        (print (key d 0) (find d 123))
        (struct P (x i32) (y u8))(dict points P)
        (insert points 1 (new P -3 4))
        (print (field (lookup points 1 (new P 0 0)) x))"#,
        "",
        "2 -4 -2 2\na1\n-3\n",
    );
    prints(
        r#"(fn fetch ((t (dict T)) (fallback T)) T (lookup t "b" fallback))
        (dict d i64)(list k u8)(append k "a")
        (insert d k (do (put k 0 'b') (insert d "a" 19) -2))
        (print (fetch d 0) " " (lookup d "a" 0) " " (key d 0) (key d 1))"#,
        "",
        "-2 19 ab\n",
    );
    rejects("(dict d i32)(insert d 1 true)", "E_TYPE");
    rejects("(dict d u8)(slot d 0)", "E_TYPE");
    rejects(
        "(fn f ((d dict)) void (slot d 1))(dict d u8)(f d)",
        "E_TYPE",
    );
}

#[test]
fn typed_tables_with_limits() {
    prints(
        r#"(struct Pair (a i64) (b u8))
        (fn add ((d (dict Pair)) (s (ro u8)) (v i64)) void
          (insert d s (new Pair (+ v (field (lookup d s (new Pair 0 0)) a)) 5)))
        (dict d Pair 2 3)(add d "a" -4)(add d "bc" 9)(add d "a" 3)
        (let k (key d 1))(buf after u8 256)(put after 0 1)
        (print (field (lookup d "a" (new Pair 0 0)) a) " " (len d) " " k (get after 0))
        (fn rec ((n u64)) u64 (dict t u64 1)(insert t 1 n)
          (+ (if (== n 0) 0 (rec (- n 1))) (lookup t 1 0)))
        (print (rec 10))"#,
        "",
        "-1 2 bc1\n55\n",
    );
    traps(r#"(dict d u8 1)(insert d 1 2)(insert d 2 3)"#, "", "R_DICT");
    traps(r#"(dict d i32 2 1)(insert d "xy" 3)"#, "", "R_DICT");
    rejects("(dict d i32 0)", "E_LENGTH");
    rejects("(dict d i64 2000000000)", "E_LENGTH");
    let src = b"(dict d i64 2 3)(insert d \"x\" 1)";
    let o = larp(&["check", "-", "--json"], src);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["buffer_bytes"], 80, "{v}");
    assert_eq!(v["storage_bytes"], 80, "{v}");
    assert!(
        !larp(&["check", "-", "--max-storage", "79"], src)
            .status
            .success()
    );
}

#[test]
fn release_list_preserves_views_and_neighbors() {
    prints(
        "(list a u8)(list b u8)(push b 7)(resize a 10003)(map x a 3)
        (let v (slice a 0 (len a)))(release a)(print (sum v) (len a) (get b 0))
        (push a 9)(print (get v 0))(release a)(release a)",
        "",
        "007\n9\n",
    );
    rejects("(buf a u8 5)(release a)", "E_BUFFER");
}

#[test]
fn enable_takes_a_control_and_a_bool() {
    rejects("(enable b true)", "E_UI");
    rejects(
        r#"(window "T" (button b "B") (on b (enable b 1)))"#,
        "E_TYPE",
    );
    rejects(
        r#"(window "T" (button b "B") (on b (enable missing true)))"#,
        "E_UI",
    );
    let o = larp(&["check", "-"], include_bytes!("../examples/counter.larp"));
    assert!(o.status.success(), "{o:?}");
}

#[test]
fn literal_on_either_side() {
    prints(
        "(var x -2)(print (+ 1 x))(print (- 1 x))(if (< 0 x) (print 7))(print (+! 3 x))(print (* 2 (f32 1.25)))",
        "",
        "-1\n3\n1\n2.5\n",
    );
    prints(
        "(fn lookup ((x i8) (y i8) (z i8)) u64 1)(let x (i8 3))(print (+ 200 (lookup x 2 3)))",
        "",
        "201\n",
    );
    rejects("(let x (i8 3))(print (+ 128 x))", "E_NUMBER");
    traps("(let x (i8 127))(print (+! 1 x))", "", "R_OVERFLOW");
    for src in [
        "(fn f ((x i64)) u64 x)",
        "(fn f ((x u64)) u8 x)",
        "(fn f ((x f64)) i64 x)",
    ] {
        let o = larp(&["check", "-", "--json"], src.as_bytes());
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let d = &v["diagnostics"][0];
        assert_eq!(d["code"], "E_TYPE");
        assert!(
            d["fix"].is_null() && d["message"].as_str().unwrap().contains("range"),
            "{v}"
        );
    }
}

#[test]
fn module_docs_by_function() {
    for name in [
        "http_fetch",
        "json_parse",
        "time_ms",
        "sql_get_f64",
        "json_f64",
        "+!",
        "==",
        "sqrt",
    ] {
        let o = larp(&["doc", name], b"");
        assert!(o.status.success(), "{o:?}");
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert!(
            v["usage"]
                .as_str()
                .unwrap()
                .starts_with(&format!("({name}")),
            "{v}"
        );
    }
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
fn the_session_in_the_guide_gives_the_documented_replies() {
    let guide = include_str!("../docs/guide.md");
    let (_, session) = guide.split_once("### A complete session").unwrap();
    let session = session.split("\n### ").next().unwrap();
    let lines: Vec<Value> = (session.lines().filter(|l| l.starts_with('{')))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let (asked, told): (Vec<_>, Vec<_>) = lines.chunks(2).map(|p| (p[0].clone(), &p[1])).unzip();
    assert_eq!(asked.len(), 9);
    let replies = serve(&asked);
    assert_eq!(replies.len(), told.len());
    for (reply, told) in replies.iter().zip(told) {
        assert_eq!(reply, told);
    }
}

#[test]
fn for_u64_leaves_the_chunks_it_read_in_the_scratch() {
    let run = |cap, body: &str, input, expected| {
        let src = format!("(buf b u8 {cap})(for_u64 x b {body})(print \"[\" b \"]\")");
        prints(&src, input, expected);
    };
    run(6, "(print x)", "12 30 ", "12\n30\n[12 30 ]\n");
    // The second read is shorter and keeps the tail of the first.
    run(4, "(print x)", "12 345", "12\n345\n[45 3]\n");
    run(4, "(print x)(break)", "12 345", "12\n[12 3]\n");
    run(4, "(print x)(break)", "123 45", "123\n[123 ]\n");
    run(3, "(print x)", "7      ", "7\n[   ]\n");
    prints(
        "(buf b u8 6)(put b 0 'x')(put b 5 'y')(for_u64 x (slice b 1 4) (print x))(print b)",
        "1 2 34",
        "1\n2\n34\nx 34\0y\n",
    );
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

fn clock_import() -> (&'static str, &'static str) {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        ("linux", "host_linux")
    } else {
        ("kernel32.dll", "GetSystemTimePreciseAsFileTime")
    }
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
    let (library, symbol) = clock_import();
    for v in [&report, &r[0]["result"]] {
        assert_eq!(v["functions"][0]["effects"], json!(["out", "time"]), "{v}");
        assert_eq!(v["libraries"], json!({(library):[symbol]}));
    }
    let d = &r[1]["diagnostics"][0];
    assert_eq!(d["code"], "E_DUP");
    assert_eq!(d["start"], dup.find("time_ms").unwrap());
    assert_eq!(r[2]["result"]["call"], symbol);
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
    let (library, symbol) = clock_import();
    assert_eq!(v["libraries"], json!({(library):[symbol]}), "{v}");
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
fn csv_offsets_and_errors_are_local_to_each_record() {
    let src = r#"(import "std/csv")
(list text u8)(list fields CsvField)
(let s "one,\"two,\nthree\",\"q\"\"r\",\r\nbad,\"open")
(let r (csv_read s 0 text fields))
(print (len fields) " " (get fields 2 start) " " (get fields 2 end))
(print text)
(let next (csv_read s (unwrap r) text fields))
(print (== (error next) (len s)) " " (len fields) " " (len text))
(print (unwrap (csv_read s (len s) text fields)) " " (len fields))
(print (error (csv_read s 1000 text fields)))"#;
    let n = "one,\"two,\nthree\",\"q\"\"r\",\r\nbad,\"open".len();
    prints(
        src,
        "",
        &format!("4 13 16\nonetwo,\nthreeq\"r\ntrue 0 0\n{n} 0\n1000\n"),
    );
}

#[test]
fn csv_quotes_empty_and_multiline_fields_and_rejects_bad_rows() {
    let program = Program::new(include_str!("../examples/csv.larp"));
    for (input, want) in [
        ("", ""),
        ("\n,\n", "\"\"\n\"\",\"\"\n"),
        (
            "a,\"b,c\",d,\r\n\"x\"\"x\",\"λ\r\nb\",3",
            "a,\"b,c\",d,\"\"\n\"x\"\"x\",\"λ\r\nb\",3\n",
        ),
        ("\"a\",b,\"\"\n", "a,b,\"\"\n"),
    ] {
        let out = program.all(input.as_bytes(), &[]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, want.as_bytes());
    }
    for (input, at) in [
        ("a\"b", 1),
        ("\"x\"y", 3),
        ("a\rb", 1),
        ("\"x", 2),
        ("a,\"\"\"", 5),
    ] {
        let out = program.all(format!("ok\n{input}").as_bytes(), &[]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert_eq!(out.stdout, b"ok\n");
        assert_eq!(
            out.stderr,
            format!("invalid CSV at byte {}\n", at + 3).as_bytes()
        );
    }
}

#[test]
fn automatic_imports_follow_the_byte_order_mark() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.larp");
    std::fs::write(dir.path().join("lib.larp"), "(fn f () u64 1)\n").unwrap();
    for prefix in ["", "(import \"lib.larp\")\r\n"] {
        let body = format!("{prefix}(print (time_ms))\r\n");
        std::fs::write(&path, format!("\u{feff}{body}")).unwrap();
        let out = larp(&["fix", path.to_str().unwrap(), "--write", "--json"], b"");
        let r: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(out.status.success(), "{r}");
        assert_eq!(r["fixes"][0]["start"], 3);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!("\u{feff}(import \"std/time\")\r\n{body}")
        );
    }
}

#[test]
fn fixes_map_back_to_the_entry_file_and_never_rewrite_imports() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.larp");
    let lib = dir.path().join("lib.larp");
    let source = "\u{feff}; λ\r\n(import \"lib.larp\")\r\n(println (twice 21))\r\n";
    let good = "(fn twice ((x u64)) u64 (* 2 x))";
    std::fs::write(&lib, good).unwrap();
    std::fs::write(&entry, source).unwrap();
    let fix = || larp(&["fix", entry.to_str().unwrap(), "--write", "--json"], b"");
    let out = fix();
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(out.status.success(), "{r}");
    assert_eq!(r["fixes"][0]["start"], source.find("println").unwrap());
    let expected = source.replace("println", "print");
    assert_eq!(std::fs::read_to_string(&entry).unwrap(), expected);
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), good);
    let broken = "(fn twice ((x u64)) u64 (println x) (* 2 x))";
    std::fs::write(&lib, broken).unwrap();
    let out = fix();
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!out.status.success(), "{r}");
    assert!(
        r["diagnostics"][0]["file"]
            .as_str()
            .unwrap()
            .ends_with("lib.larp")
    );
    assert_eq!(r["fixes"], json!([]));
    assert_eq!(std::fs::read_to_string(&entry).unwrap(), expected);
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), broken);
}

#[test]
fn rejected_runs_leave_the_document_and_limits_intact() {
    let r = serve(&[
        json!({"op":"open","source":PAIR,"max_bytes":1}),
        json!({"op":"open","source":"(fn g () u64 0)","run":{}}),
        json!({"op":"get"}),
        json!({"op":"apply","edits":[{"script":""}],"max_bytes":100,"run":{}}),
        json!({"op":"get"}),
        json!({"op":"apply","edits":[{"script":"(buf b u8 5)(print (len b))"}]}),
        json!({"op":"run"}),
    ]);
    for i in [1, 3] {
        assert_eq!(r[i]["diagnostics"][0]["code"], "E_MAIN", "{r:?}");
        assert_eq!(r[i + 1]["result"]["rev"], r[0]["result"]["rev"]);
        assert_eq!(r[i + 1]["result"]["source"], PAIR);
    }
    assert_eq!(r[5]["diagnostics"][0]["code"], "E_BUDGET");
    assert_eq!(r[6]["result"]["stdout"], "9\n");
}

#[test]
fn stored_runs_report_the_same_source_positions_as_inline_runs() {
    let src = "; λ\r\n(buf b u8 8)\r\n(random_bytes b)";
    let r = serve(&[
        json!({"op":"open","source":src,"reply":"brief"}),
        json!({"op":"run","cases":[{"stdout":""}]}),
        json!({"op":"run","source":src,"cases":[{"stdout":""}]}),
    ]);
    assert_eq!(r[0]["ok"], true);
    assert_eq!(r[2]["diagnostics"][0]["code"], "E_CASE");
    assert_eq!(r[2]["diagnostics"][0]["line"], 3);
    assert_eq!(r[1], r[2]);
}

#[test]
fn find_and_edit_one_occurrence_in_the_original_revision() {
    let src = "; λλλ\r\n(print 12)\r\n(print 12)";
    let open = json!({"op":"open","source":src,"reply":"brief"});
    let rev = serve(std::slice::from_ref(&open))[0]["result"]["rev"].clone();
    let at = src.rfind("12").unwrap();
    let change = json!({"op":"apply","base":rev,"edits":[{"at":at,"replace":["12","345"]}],
                        "cases":[{"stdout":"12\n345\n"}]});
    let r = serve(&[
        open,
        json!({"op":"find","text":"12"}),
        json!({"op":"find","text":"λλ","limit":1}),
        json!({"op":"find","text":"λλ","from":4,"base":rev}),
        json!({"op":"find","text":"λ","from":3}),
        json!({"op":"find","text":""}),
        json!({"op":"find","text":"12","limit":65}),
        json!({"op":"apply","edits":[{"at":at,"replace":["12","1"]}]}),
        json!({"op":"apply","base":rev,"edits":[{"at":at,"replace":["1x","1"]}]}),
        json!({"op":"apply","base":rev,"edits":[{"at":3,"replace":["λ","1"]}]}),
        json!({"op":"apply","base":rev,"edits":[{"at":u64::MAX,"replace":["λ","1"]}]}),
        json!({"op":"apply","base":rev,"edits":[{"at":at,"replace":["12","1"]},{"at":at+1,"replace":["2","4"]}]}),
        json!({"op":"apply","base":rev,"edits":[{"at":at,"replace":["12","1"]}],"cases":[{"stdout":""}]}),
        json!({"op":"get"}),
        change.clone(),
        json!({"op":"find","text":"12","base":rev}),
        change,
        json!({"op":"get"}),
    ]);
    assert_eq!(r[1]["result"]["rev"], rev);
    assert_eq!(
        r[1]["result"]["matches"][1],
        json!({"start":at,"end":at+2,"line":3,"text":"(print 12)"})
    );
    assert_eq!(r[2]["result"]["next"], 4);
    assert_eq!(r[3]["result"]["matches"][0]["start"], 4);
    assert!(r[3]["result"].get("next").is_none());
    for reply in &r[4..12] {
        assert_eq!(reply["diagnostics"][0]["code"], "E_REQUEST", "{reply}");
    }
    assert_eq!(r[12]["diagnostics"][0]["code"], "E_CASE");
    assert_eq!(r[13]["result"]["source"], src);
    assert_eq!(r[14]["result"]["cases"]["passed"], 1);
    assert_eq!(r[15]["diagnostics"][0]["code"], "E_STALE");
    assert_eq!(r[16], r[14]);
    assert_eq!(
        r[17]["result"]["source"],
        "; λλλ\r\n(print 12)\r\n(print 345)"
    );
}

#[test]
fn replacements_are_simultaneous_and_guarded_by_examples() {
    let open = json!({"op":"open","source":PAIR,"reply":"brief"});
    let rev = serve(std::slice::from_ref(&open))[0]["result"]["rev"].clone();
    let edits = json!([{"replace":["(* x 3)","(* x 4)"]},{"replace":["größer","kleiner"]}]);
    let good =
        json!({"op":"apply","base":rev,"edits":edits,"diff":true,"cases":[{"stdout":"12\n"}]});
    let r = serve(&[
        open,
        json!({"op":"apply","base":rev,"edits":edits,"cases":[{"stdout":"12\n"},{"stdout":"13\n"}]}),
        json!({"op":"get"}),
        good.clone(),
        good,
        json!({"op":"get"}),
        json!({"op":"apply","base":rev,"edits":edits}),
        json!({"op":"apply","edits":[{"replace":["x 4","x 5"]},{"replace":["x 5","x 6"]}]}),
        json!({"op":"apply","edits":[{"replace":["x 4","x 5"]},{"replace":["(* x 4)","1"]}]}),
        json!({"op":"apply","edits":[{"replace":["scale","f"]}]}),
        json!({"op":"apply","edits":[{"replace":["","x"]}]}),
        json!({"op":"apply","edits":[{"replace":["x 4","x 5"]},{"drop":"total"}]}),
        json!({"op":"get"}),
        json!({"op":"open","source":"(print \"aaa\")"}),
        json!({"op":"apply","edits":[{"replace":["aa","a"]}]}),
    ]);
    assert_eq!(r[1]["diagnostics"][0]["code"], "E_CASE");
    assert!(
        r[1]["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("case 2: stdout byte 1")
    );
    assert_eq!(r[2]["result"]["source"], PAIR);
    assert_eq!(r[3]["result"]["cases"]["passed"], 1, "{r:?}");
    assert!(r[3]["result"]["diff"]["scale"]["differ"].as_u64().unwrap() > 0);
    assert_eq!(r[3], r[4]);
    assert_eq!(
        r[5]["result"]["source"],
        PAIR.replace("größer", "kleiner").replace("x 3", "x 4")
    );
    assert_eq!(r[6]["diagnostics"][0]["code"], "E_STALE");
    for i in [7, 8, 9, 10, 11, 14] {
        assert_eq!(r[i]["diagnostics"][0]["code"], "E_REQUEST", "{}", r[i]);
    }
    assert_eq!(r[5], r[12]);
}

#[test]
fn cases_check_raw_bytes_exit_and_stderr_in_fresh_states() {
    let r = serve(&[
        json!({"op":"open","source":"(var n 0)(for v (ints) (+= n v))(print n)",
            "cases":[{"stdin":"2 8","stdout":"10\n"},{"stdout":"0\n"}]}),
        json!({"op":"open","source":"(print 1)","cases":[{"stdout":"1"}]}),
        json!({"op":"run","cases":[{"stdin":"1","stdout":"1\n"}]}),
        json!({"op":"run","source":"(eprint (arg 0))(exit 7)","cases":[{"args":["ok"],"stdout":"","stderr":"ok\n","exit":7}]}),
        json!({"op":"run","source":"(eprint 0)","cases":[{"stdout":""}]}),
        json!({"op":"run","source":"(for c (chunks) (write c))","cases":[{"encoding":"latin-1","stdin":"ÿ\0","stdout":"ÿ\0"}]}),
        json!({"op":"run","source":"(while true (do))","cases":[{"stdout":"","fuel":10}]}),
        json!({"op":"run","cases":[]}),
        json!({"op":"run","cases":[{"stdout":"","max_ouput":3}]}),
        json!({"op":"run","cases":[{"stdout":"0\n"}],"run":{}}),
        json!({"op":"run","cases":[{"exit":0}]}),
        json!({"op":"run","cases":vec![json!({"stdout":"0\n"});65]}),
        json!({"op":"run","cases":[{"stdout":"0\n","max_output":1}]}),
    ]);
    assert_eq!(r[0]["result"]["cases"]["passed"], 2, "{r:?}");
    for i in [2, 3, 5] {
        assert_eq!(r[i]["result"]["passed"], 1, "{}", r[i]);
    }
    for i in [1, 4, 6, 12] {
        assert_eq!(r[i]["diagnostics"][0]["code"], "E_CASE", "{}", r[i]);
    }
    for row in &r[7..=11] {
        assert_eq!(row["diagnostics"][0]["code"], "E_REQUEST", "{row}");
    }
}

#[test]
fn brief_checks_enforce_recursive_storage_rules() {
    let bad = "(fn f ((n u64)) u64 (dict d) (if (== n 0) 0 (f (- n 1))))(print (f 1))";
    let r = serve(&[
        json!({"op":"open","source":"(print 1)","reply":"brief"}),
        json!({"op":"validate","source":bad}),
        json!({"op":"open","source":bad,"reply":"brief"}),
        json!({"op":"apply","edits":[{"script":bad}]}),
        json!({"op":"check","source":bad}),
        json!({"op":"get"}),
    ]);
    for row in &r[1..=4] {
        assert_eq!(row["diagnostics"][0]["code"], "E_LENGTH", "{row}");
    }
    assert_eq!(r[5]["result"]["rev"], r[0]["result"]["rev"]);
}

#[test]
fn apply_reuses_only_an_unchanged_function_context() {
    let src = "(fn a () u64 1)(fn b () u64 (a))(fn c () u64 3)(print (+ (b)(c)))";
    let r = serve(&[
        json!({"op":"open","source":src,"reply":"brief"}),
        json!({"op":"apply","edits":[{"replace":["64 1","64 123"]}],"reply":"full"}),
        json!({"op":"apply","edits":[{"put":"(fn a () u64 6)"}],"cases":[{"stdout":"9\n"}]}),
        json!({"op":"apply","edits":[{"replace":["64 6","64 7"]}],"cases":[{"stdout":"9\n"}]}),
        json!({"op":"apply","edits":[{"put":"(fn a () u64 8)"}],"reply":"full"}),
        json!({"op":"apply","edits":[{"replace":["64 8","8 8"]}]}),
        json!({"op":"apply","edits":[{"replace":["64 8","64 9)(fn newfn () u64 missing"]}]}),
        json!({"op":"apply","edits":[{"replace":["64 8","64 9"]},{"replace":["64 3","64 missing"]}]}),
        json!({"op":"run"}),
    ]);
    for i in [1, 4] {
        assert_eq!(r[i]["result"]["reused_functions"], 2, "{r:?}");
        assert_eq!(r[i]["result"]["checked_functions"], 2);
    }
    assert_eq!(r[2]["result"]["cases"]["passed"], 1);
    for (i, code) in [(3, "E_CASE"), (5, "E_TYPE"), (6, "E_NAME"), (7, "E_NAME")] {
        assert_eq!(r[i]["diagnostics"][0]["code"], code, "{r:?}");
    }
    assert_eq!(r[8]["result"]["stdout"], "11\n");
}

#[test]
fn brief_edits_after_a_full_report_keep_effect_and_memory_deltas() {
    let r = serve(&[
        json!({"op":"open","source":"(buf xs u8 5)(print (len xs))"}),
        json!({"op":"apply","edits":[],"reply":"full"}),
        json!({"op":"apply","edits":[],"cases":[{"stdout":"5\n"}]}),
        json!({"op":"apply","edits":[{"replace":["u8 5","u8 6"]}],"cases":[{"stdout":"6\n"}]}),
        json!({"op":"apply","edits":[],"max_storage":1,"cases":[{"stdout":"6\n"}]}),
    ]);
    assert_eq!(r[2]["result"]["cases"]["passed"], 1);
    assert!(r[2]["result"].get("effects").is_none());
    assert!(r[2]["result"].get("buffer_bytes").is_none());
    assert_eq!(r[3]["result"]["buffer_bytes"], 6);
    assert_eq!(r[4]["diagnostics"][0]["code"], "E_STORAGE");
}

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
