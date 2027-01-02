//! The longer examples, through the evaluator and the built-in generator.
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn larp(options: &[&str], name: &str, args: &[&str], input: &str) -> Output {
    let file = format!("{}/examples/{name}.larp", env!("CARGO_MANIFEST_DIR"));
    let mut p = Command::new(env!("CARGO_BIN_EXE_larp"))
        .args([options, &[file.as_str(), "--"], args].concat())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A program may end before it reads everything.
    let _ = p.stdin.take().unwrap().write_all(input.as_bytes());
    p.wait_with_output().unwrap()
}
/// Standard output, or the error text if the program does not end with 0.
fn shows(name: &str, args: &[&str], input: &str, expected: &str) {
    let o = larp(&["eval"], name, args, input);
    if cfg!(any(
        larp_jit,
        all(
            target_os = "macos",
            any(target_arch = "aarch64", target_arch = "x86_64")
        )
    )) {
        let fast = larp(&["run", "--backend", "fast"], name, args, input);
        assert_eq!(o, fast, "{name}");
    }
    let text = if o.status.success() {
        o.stdout
    } else {
        o.stderr
    };
    assert_eq!(String::from_utf8_lossy(&text), expected, "{name}");
}

#[test]
fn bignum() {
    shows(
        "bignum",
        &[],
        "fact 0\nfact 30\nfib 300\nfib 7\npow 2 200\npow 999999999 5\n",
        "fact 0 = 1
fact 30 = 265252859812191058636308480000000
fib 300 = 222232244629420445529739893461909967206666939096499764990979600
fib 7 = 13
pow 2 200 = 1606938044258990275541962092341162602522202993782792835301376
pow 999999999 5 = 999999995000000009999999990000000004999999999
",
    );
    shows("bignum", &[], "fact x\n", "expected a number: fact x\n");
}

#[test]
fn calc() {
    shows(
        "calc",
        &[],
        "2 + 3 * (4 - 1)\nx * 1 + 0\n10 / 2 -\n1 2\n-(a + b) * 0 + 7\n",
        "(2 + (3 * (4 - 1))) = 11
x = 24
syntax error near column 10
syntax error near column 3
7 = 7
",
    );
}

#[test]
fn grep() {
    let words = "abcbd\nxabdx\nad\nzzacd\nx.y\n";
    shows("grep", &["a(b|c)+d$"], words, "abcbd\nzzacd\n");
    shows("grep", &["^[^a-d]*$|xa?b?"], words, "xabdx\nx.y\n");
    shows("grep", &["\\.|^.d"], words, "ad\nx.y\n");
    shows("grep", &["a)"], words, "unexpected )\n");
    // Backtracking would need about 2^3000 steps.
    shows("grep", &["(a*)*b"], &"a".repeat(3000), "");
}

#[test]
fn huffman() {
    shows(
        "huffman",
        &[],
        "abracadabra",
        "97 5 0\n98 2 110\n114 2 111\n99 1 100\n100 1 101\n11 bytes, 3 packed\n",
    );
    shows("huffman", &[], "", "no input\n");
}

#[test]
fn index() {
    shows(
        "index",
        &[],
        "The cat and the dog.\nA dog, and THE end\n\nCat!",
        "a 2
and 1, 2
cat 1, 4
dog 1, 2
end 2
the 1, 2
the is used 3 times
cat is used 2 times
and is used 2 times
6 words, 11 uses, 4 lines
",
    );
    shows(
        "index",
        &["b"],
        "abc bcd Bcd",
        "bcd 1\nbcd is used 2 times\nabc is used 1 times\n2 words, 3 uses, 1 lines\n",
    );
}

#[test]
fn lisp() {
    shows(
        "lisp",
        &[],
        "(def fib (fn (n) (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2))))))
(fib 15)
(def twice (fn (f x) (f (f x))))
(twice (fn (x) (* x 3)) 7)
(def minus (fn (a b) (- a b)))
(def turn (fn (a b) (minus b a)))
(turn 1 10)

fib
",
        "610\n63\n9\ncode\n",
    );
    shows("lisp", &[], "(+ 1 x)\n", "unknown name x\n");
    shows("lisp", &[], "((fn (a) a))\n", "too few arguments\n");
}

#[test]
fn maze() {
    shows(
        "maze",
        &[],
        "##########\n#S   #   #\n# ## # # #\n#  #   #E#\n##########\n",
        "##########\n#S...#...#\n# ##.#.#.#\n#  #...#E#\n##########\n13 steps, 17 cells reached\n",
    );
    shows("maze", &[], "S#E\n", "");
    shows("maze", &[], "S  \n", "no end\n");
}

#[test]
fn report() {
    shows(
        "report",
        &["city", "amount, net"],
        "city,name,\"amount, net\"
Berlin,a,10.5
\"Rome, IT\",b,3
Berlin,\"say \"\"hi\"\"\",-2.25
\"Rome, IT\",d,40
",
        "group     rows  sum  mean  low  high
Rome, IT  2  43.00  21.50  3.00  40.00
Berlin    2  8.25  4.12  -2.25  10.50
",
    );
    shows("report", &["a", "c"], "a,b\n1,2\n", "no column c\n");
    shows(
        "report",
        &["key", "n"],
        "key,memo,n\r\nA,\"first\r\nsecond\",4\r\nB,q,3",
        "group  rows  sum  mean  low  high\nA      1  4.00  4.00  4.00  4.00\nB      1  3.00  3.00  3.00  3.00\n",
    );
    shows(
        "report",
        &["key", "n"],
        "key,memo,n\nA,\"unterminated,90\n",
        "invalid CSV at byte 30\n",
    );
}

#[test]
fn route() {
    shows(
        "route",
        &["A", "C"],
        "A B 10\nB C 18446744073709551610\nA C 20\n",
        "A - C: 20\n",
    );
    shows(
        "route",
        &["A", "B"],
        "A B 18446744073709551615\n",
        "A - B: 18446744073709551615\n",
    );
    shows(
        "route",
        &["A", "C"],
        "A B 18446744073709551615\nB C 1\n",
        "route cost exceeds u64\n",
    );
    let roads = "home shop 4\nhome park 1\npark shop 2\nshop work 5\npark work 9\nfar away 1\n";
    shows(
        "route",
        &["home", "work"],
        roads,
        "home - park - shop - work: 8\n",
    );
    // The program prints this on the usual output and ends with 1.
    shows("route", &["home", "far"], roads, "");
}

#[test]
fn sudoku() {
    let empty = ".".repeat(81);
    let input =
        "53..7....6..195....98....6.8...6...34..8.3..17...2...6.6....28....419..5....8..79\n";
    shows(
        "sudoku",
        &[],
        &format!("{input}55{}\n{}1\n12\n", &empty[2..], &empty[..80]),
        "534678912672195348198342567859761423426853791713924856961537284287419635345286179
not a sudoku
346789152589124673127356894863947215792518346451263987975631428614872539238495761 and others
a line needs 81 characters
",
    );
}
