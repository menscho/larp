use std::collections::HashMap;
use std::io::{self, BufRead};

fn main() {
    let mut input = io::stdin().lock();
    let mut line = String::new();
    let mut sales = HashMap::<String, (i64, usize)>::with_capacity(8192);
    while input.read_line(&mut line).unwrap() != 0 {
        let mut fields = line.split_ascii_whitespace();
        let merchant = fields.next().unwrap();
        let cents: i64 = fields.next().unwrap().parse().unwrap();
        if let Some((sum, _)) = sales.get_mut(merchant) {
            *sum += cents;
        } else {
            sales.insert(merchant.to_owned(), (cents, sales.len()));
        }
        line.clear();
    }
    let (merchant, (total, _)) = sales
        .into_iter()
        .max_by_key(|(_, (total, index))| (*total, std::cmp::Reverse(*index)))
        .unwrap();
    println!("{merchant} {total}");
}
