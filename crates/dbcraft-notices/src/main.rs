//! Writes the licences and notices of what others made and is inside the programs of a package: the
//! crates of `Cargo.lock`, the fonts, SQLite, the standard library of Rust and, on Windows, the C
//! runtime. It is a tool for building packages, and it is not part of them.
//!
//! ```text
//! cargo run --locked -p dbcraft-notices -- windows-x86_64 licenses/THIRD-PARTY.txt
//! ```
//!
//! It fails if a crate has no licence text and `gaps.rs` does not say what to do with it: better than
//! publishing a package without it, or with a guess.

mod gaps;
mod others;
mod packages;
mod report;
mod standard_library;
mod texts;

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let (Some(system), Some(file), None) = (arguments.next(), arguments.next(), arguments.next())
    else {
        eprintln!("Usage: dbcraft-notices <system> <file>");
        return ExitCode::FAILURE;
    };
    // Not to the standard output: PowerShell would change it.
    match report::of(&system).and_then(|text| Ok(std::fs::write(file, text)?)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err}");
            ExitCode::FAILURE
        }
    }
}
