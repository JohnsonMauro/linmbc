//! Development tasks for `LinMBC`, run as `cargo xtask <task>`.
//!
//! - `gen-keys [--check] [--header PATH]`: write `linmbc_core/src/keys_table.rs`
//!   from the kernel's `linux/input-event-codes.h` (or exit 1 when it is stale).
//! - `screenshots <dir>`: the website's app pictures, every language (uses the GPU).

#![allow(clippy::print_stdout)] // a command-line tool: it reports on stdout

mod keys;
mod screenshots;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const DEFAULT_HEADER: &str = "/usr/include/linux/input-event-codes.h";

fn table_path() -> PathBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../linmbc_core/src/keys_table.rs");
    path.canonicalize().unwrap_or(path)
}

fn gen_keys(args: &[String]) -> Result<String, String> {
    let mut check = false;
    let mut header = PathBuf::from(DEFAULT_HEADER);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--header" => {
                header = args.next().ok_or("--header needs a path")?.into();
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let text = std::fs::read_to_string(&header)
        .map_err(|e| format!("{}: {e} (the kernel's uapi headers)", header.display()))?;
    let table = keys::render(&keys::parse(&text)?);
    let out = table_path();
    if check {
        let current = std::fs::read_to_string(&out).unwrap_or_default();
        if current != table {
            return Err(format!(
                "{} is stale: run cargo xtask gen-keys",
                out.display()
            ));
        }
        return Ok(format!("{} is current", out.display()));
    }
    std::fs::write(&out, table).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(format!("wrote {}", out.display()))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("gen-keys") => gen_keys(&args[1..]),
        Some("screenshots") => screenshots::run(&args[1..]),
        _ => Err(
            "usage: cargo xtask gen-keys [--check] [--header PATH] | screenshots <dir>".to_owned(),
        ),
    };
    match result {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
