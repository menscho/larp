//! The plain form, Python syntax with inferred types. The expected output of
//! the programs in tests/plain comes from CPython.
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn larp(args: &[&str], input: &str) -> Output {
    let mut p = Command::new(env!("CARGO_BIN_EXE_larp"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A program may end before it reads everything.
    let _ = p.stdin.take().unwrap().write_all(input.as_bytes());
    p.wait_with_output().unwrap()
}
fn saved(src: &str) -> tempfile::NamedTempFile {
    let mut f = tempfile::Builder::new().suffix(".larp").tempfile().unwrap();
    f.write_all(src.as_bytes()).unwrap();
    f
}
/// The evaluator and the own generator must agree.
fn run(src: &str, input: &str) -> (Option<i32>, String, String) {
    let file = saved(src);
    let path = file.path().to_str().unwrap();
    let first = larp(&["eval", path], input);
    if cfg!(all(windows, target_arch = "x86_64")) {
        assert_eq!(first, larp(&["run", path], input), "{src}");
    }
    let text = |v: Vec<u8>| String::from_utf8(v).unwrap();
    (first.status.code(), text(first.stdout), text(first.stderr))
}
fn prints(src: &str, input: &str, expected: &str) {
    let want = (Some(0), expected.to_string(), String::new());
    assert_eq!(run(src, input), want, "{src}");
}
/// Output before the error stays.
fn stops(src: &str, before: &str, code: &str) {
    let (status, out, err) = run(src, "");
    assert_eq!((status, out.as_str()), (Some(101), before), "{src} {err}");
    assert!(err.starts_with(code), "{src} {err}");
}
fn rejects(src: &str, code: &str) {
    let o = larp(&["check", saved(src).path().to_str().unwrap()], "");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains(code), "{err}");
    assert_eq!(o.status.code(), Some(1), "{err}");
}

#[test]
fn programs_print_what_cpython_prints() {
    for (src, out) in [
        (
            include_str!("plain/data.larp"),
            include_str!("plain/data.txt"),
        ),
        (
            include_str!("plain/control.larp"),
            include_str!("plain/control.txt"),
        ),
        (
            include_str!("plain/wide.larp"),
            include_str!("plain/wide.txt"),
        ),
        (
            include_str!("plain/mixed.larp"),
            include_str!("plain/mixed.txt"),
        ),
        (
            include_str!("plain/keys.larp"),
            include_str!("plain/keys.txt"),
        ),
        (
            include_str!("plain/numbers.larp"),
            include_str!("plain/numbers.txt"),
        ),
        (
            include_str!("plain/bulk.larp"),
            include_str!("plain/bulk.txt"),
        ),
        (
            include_str!("plain/unset.larp"),
            include_str!("plain/unset.txt"),
        ),
        (
            include_str!("plain/bytes.larp"),
            include_str!("plain/bytes.txt"),
        ),
        (
            include_str!("plain/sums.larp"),
            include_str!("plain/sums.txt"),
        ),
        (
            include_str!("plain/tools.larp"),
            include_str!("plain/tools.txt"),
        ),
        (
            include_str!("plain/maths.larp"),
            include_str!("plain/maths.txt"),
        ),
        (
            include_str!("plain/unlike.larp"),
            include_str!("plain/unlike.txt"),
        ),
        (
            include_str!("plain/patterns.larp"),
            include_str!("plain/patterns.txt"),
        ),
    ] {
        prints(src, "", &out.replace('\r', ""));
    }
}

/// Nothing else in the program gives the list of positions a type.
#[test]
fn an_iterator_works_alone() {
    let all =
        "from itertools import combinations_with_replacement as c\nprint(list(c([1, 2], 2)))\n";
    prints(all, "", "[(1, 1), (1, 2), (2, 2)]\n");
    let product = "from itertools import product\nprint(len(list(product([1, 2], repeat=10))))\n";
    prints(product, "", "1024\n");
}

#[test]
fn programs_read_input() {
    let sum = "import sys\nn = int(input())\nprint(n, sum(map(int, sys.stdin.read().split())))\n";
    prints(sum, "2\n30 4\n-5", "2 29\n");
    let lines = "import sys\nfor line in sys.stdin:\n    print(line.rstrip()[::-1])\n";
    prints(lines, "ab\r\ncd", "ba\ndc\n");
}

#[test]
fn errors_keep_earlier_output() {
    stops("print(1)\nx = [1]\nprint(x[len(x)])\n", "1\n", "R_");
    stops(
        "x = 9223372036854775807\nprint(2)\nprint(x + len([1]))\n",
        "2\n",
        "R_OVERFLOW@",
    );
    stops(
        "def f(n): return f(n + 1) + 1\nprint(f(0))\n",
        "",
        "R_STACK",
    );
    let exit = "import sys\nprint('bad', file=sys.stderr)\nsys.exit(3)\n";
    assert_eq!(run(exit, ""), (Some(3), String::new(), "bad\n".into()));
}

#[test]
fn handlers_see_an_exit() {
    let out = include_str!("plain/exits.txt").replace('\r', "");
    let want = (Some(7), out, String::new());
    assert_eq!(run(include_str!("plain/exits.larp"), ""), want);
}

#[test]
fn a_limit_is_not_an_exception() {
    let src = "x = 9223372036854775807\ntry:\n    print(x + len([1]))\nexcept Exception:\n    print('no')\n";
    stops(src, "", "R_OVERFLOW@");
}

#[test]
fn a_wrong_kind_stops_the_program() {
    stops(
        "x = [1, 'a']\nprint(x[0] + 1)\nprint(x[1] + 1)\n",
        "2\n",
        "R_TYPE@",
    );
    stops("print(1)\nf()\ndef f():\n    print(2)\n", "1\n", "R_UNSET@");
}

#[test]
fn types_are_checked_before_the_start() {
    rejects("print(1)\nprint('a' + 1)\n", ":2:");
    rejects("print(y)\n", "E_NAME");
    rejects("x = [1]\nx.append([2])\n", "E_TYPE");
    rejects("print([1] in {2})\n", "E_TYPE");
    rejects("s = set()\ns.add((1, [2]))\n", "E_TYPE");
    // The type of the tuple is known late here.
    let late = "q = []\nout = []\nw = 'a 1'.split()\nfor i in range(2): q.append((w[i], i))\n\
                while q:\n    name, k = q.pop()\n    if k: q.append((out, 0))\n    else: out.append(name)\n";
    rejects(late, "E_TYPE");
    rejects("print('a'.encode(''))\n", "E_PLAIN");
    rejects(
        "import re\nprint(re.findall(r'(?<=a)b', 'ab'))\n",
        "E_PATTERN",
    );
    rejects("import re\nprint(re.sub(r'(a', '', 'ab'))\n", "E_PATTERN");
}

/// Each of these once took unbounded memory or stack.
#[test]
fn hostile_sources_hit_a_limit() {
    let deep = |n: usize| format!("x = {}1{}\n", "(".repeat(n), ")".repeat(n));
    let blocks = |n: usize| {
        let mut s: String = (0..n)
            .map(|i| format!("{}if 1:\n", " ".repeat(i)))
            .collect();
        s += &format!("{}pass\n", " ".repeat(n));
        s
    };
    let branches = |n: usize| {
        let more: String = (0..n)
            .map(|i| format!("elif x == {i}:\n    x = 1\n"))
            .collect();
        format!("x = 0\nif x:\n    x = 2\n{more}print(x)\n")
    };
    for src in [
        deep(80),
        format!("x = 1{}\n", " + 1".repeat(300)),
        format!("x = f{}\n", "(1)".repeat(300)),
        "x = 1\n".repeat(200_000),
        format!("x = 1\n#{}\n", "a".repeat(5 << 20)),
        branches(300),
        blocks(70),
    ] {
        rejects(&src, "E_LIMIT");
    }
    prints(&format!("print(1{})\n", " + 1".repeat(150)), "", "151\n");
    prints(&branches(100), "", "1\n");
}

#[test]
fn doc_prints_both_pages() {
    let page = |args: &[&str]| larp(args, "").stdout;
    assert_eq!(page(&["doc"]), include_bytes!("../docs/card.md"));
    assert_eq!(
        page(&["doc", "prefix"]),
        include_bytes!("../docs/prefix.md")
    );
}
