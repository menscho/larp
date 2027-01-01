use std::collections::HashMap;
use std::io::{self, Read};

fn main() {
    let mut text = Vec::new();
    io::stdin().lock().read_to_end(&mut text).unwrap();
    let mut counts: HashMap<&[u8], u64> = HashMap::new();
    for word in text.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty()) {
        *counts.entry(word).or_default() += 1;
    }
    println!("{} {}", counts.len(), counts.values().max().unwrap_or(&0));
}
