//! Run the IR tests without linking the compiler's custom entry point.
#![allow(dead_code)]

// Clippy checks the same IR and tests through the binary's module paths.
#[cfg(not(clippy))]
#[rustfmt::skip]
#[path = "../src/ir.rs"]
mod ir;
#[path = "../src/json.rs"]
mod json;
#[path = "../src/memory.rs"]
mod memory;
#[path = "../src/records.rs"]
mod records;
#[path = "../src/syntax.rs"]
mod syntax;
#[path = "../src/types.rs"]
mod types;

// Only the checker constructs type diagnostics.
mod diagnose {
    use super::types::Ty;
    pub fn mismatch(_: Ty, _: Ty) -> String {
        unreachable!()
    }
}
