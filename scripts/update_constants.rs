//! Port of `scripts/update-constants.ts`: update `crates/css-parser/src/data/constants.json` from the current syntax
//! file (`crates/css-parser/src/data/validation.json`) and from the local patch, without updating the syntax file:
//! `npm run constants-update`. `npm run syntax-update` updates both files, see `scripts/constants.rs`
//!
//! Environment: `CSS_DATA_OUTPUT_DIR` (default `crates/css-parser/src/data`).

#[path = "constants.rs"]
mod constants;

use constants::{build_constants, fetch_text, parse_color_names, stringify_constants, summarize_constants_changes, COLOR_NAMES_URL};
use serde_json::Value;
use std::path::PathBuf;

const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:180.0) Gecko/20100101 Firefox/151.0";

fn main() {
    if let Err(error) = run() {
        eprintln!("{}", error);
        std::process::exit(1);
    }
}

fn read_json(path: &PathBuf) -> Result<Value, String> {
    let content = std::fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    serde_json::from_str(&content).map_err(|e| format!("{}: {}", path.display(), e))
}

fn run() -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().expect("repository root").to_path_buf();
    let output_directory = std::env::var("CSS_DATA_OUTPUT_DIR").map(PathBuf::from).unwrap_or_else(|_| root.join("crates/css-parser/src/data"));
    let syntax_file = root.join("crates/css-parser/src/data/validation.json");
    let constants_file = output_directory.join("constants.json");

    let color_names = fetch_text(COLOR_NAMES_URL, USER_AGENT)?;
    let json = read_json(&syntax_file)?;
    let local_patch = read_json(&root.join("scripts/local-patch.json"))?;
    let previous: Option<Value> = std::fs::read_to_string(&constants_file).ok().and_then(|c| serde_json::from_str(&c).ok());
    let constants = build_constants(&json, &local_patch, &parse_color_names(&color_names), &mut |message| eprintln!("{}", message));

    std::fs::write(&constants_file, stringify_constants(&constants)).map_err(|e| format!("{}: {}", constants_file.display(), e))?;

    let changes = summarize_constants_changes(previous.as_ref(), &constants);

    println!(
        "{}",
        if previous.is_none() {
            format!("{} created", constants_file.display())
        } else if changes.is_empty() {
            "no changes".to_string()
        } else {
            changes.join("\n")
        }
    );

    Ok(())
}
