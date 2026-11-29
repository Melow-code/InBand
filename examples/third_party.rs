//! Writes the licences of the libraries in the Windows setup: the window, and the `inband` program
//! that it contains. It reads the sources that cargo already has, and downloads nothing.
//!
//! usage: `cargo run --example third_party > packaging/windows/third-party-licences.txt`

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const TARGET: &str = "x86_64-pc-windows-msvc";
const STARTS: [&str; 6] = [
    "LICENSE",
    "LICENCE",
    "COPYING",
    "NOTICE",
    "UNLICENSE",
    "COPYRIGHT",
];

fn cargo(arguments: &[&str]) -> Result<String, String> {
    let output = Command::new(env!("CARGO"))
        .args(arguments)
        .args(["--offline", "--locked"])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}

/// The libraries, as `name version`, that the program of a manifest contains.
fn libraries(manifest: &str) -> Result<BTreeSet<String>, String> {
    let tree = cargo(&[
        "tree",
        "--manifest-path",
        manifest,
        "--target",
        TARGET,
        "--edges",
        "normal",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ])?;
    Ok(tree
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (name, version) = (words.next()?, words.next()?);
            // A path is a crate of this repository.
            let own = words.next().is_some_and(|word| word.starts_with("(/"));
            (!own && !name.starts_with("inband"))
                .then(|| format!("{name} {}", version.trim_start_matches('v')))
        })
        .collect())
}

/// The licence files in the directory of a library.
fn licence_files(directory: &Path, named: Option<&str>) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_uppercase();
            entry.path().is_file() && STARTS.iter().any(|start| name.starts_with(start))
        })
        .map(|entry| entry.path())
        .collect();
    // Slint has a directory of licences: the one that this program uses.
    files.push(directory.join("LICENSES/LicenseRef-Slint-Royalty-free-2.0.md"));
    files.extend(named.map(|name| directory.join(name)));
    files.sort();
    files.dedup();
    files
}

fn main() -> Result<(), String> {
    let mut wanted = libraries("setup/Cargo.toml")?;
    wanted.extend(libraries("Cargo.toml")?);
    let mut packages = BTreeMap::new();
    for manifest in ["setup/Cargo.toml", "Cargo.toml"] {
        let text = cargo(&[
            "metadata",
            "--format-version",
            "1",
            "--manifest-path",
            manifest,
        ])?;
        let data: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        for package in data["packages"].as_array().into_iter().flatten() {
            let text = |name: &str| package[name].as_str().unwrap_or_default().to_owned();
            packages.insert(
                format!("{} {}", text("name"), text("version")),
                package.clone(),
            );
        }
    }
    // Each text once, with the libraries that have it.
    let mut texts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    println!("The Windows setup of InBand contains these libraries.\n");
    println!(
        "Slint is used under the Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0."
    );
    println!("Where a library has a choice of licences, any of them applies.\n");
    for library in &wanted {
        let package = packages
            .get(library)
            .ok_or(format!("no package {library}"))?;
        let field = |name: &str| package[name].as_str();
        println!(
            "{library}: {} {}",
            field("license").unwrap_or("see its text"),
            field("repository").unwrap_or_default()
        );
        let manifest = field("manifest_path").unwrap_or_default();
        let directory = Path::new(manifest).parent().unwrap_or(Path::new("."));
        let mut found = false;
        for file in licence_files(directory, field("license_file")) {
            if let Ok(text) = std::fs::read_to_string(&file) {
                let text = text.replace("\r\n", "\n").trim().to_owned();
                texts.entry(text).or_default().insert(library.clone());
                found = true;
            }
        }
        if !found {
            let authors: Vec<&str> = package["authors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            // No address of a person.
            let names: Vec<&str> = authors
                .iter()
                .map(|author| author.split('<').next().unwrap_or_default().trim())
                .collect();
            println!(
                "  (no licence text in its package; authors: {})",
                names.join(", ")
            );
        }
    }
    for (text, libraries) in &texts {
        let list: Vec<&str> = libraries.iter().map(String::as_str).collect();
        println!("\n{}\n{}\n\n{text}", "=".repeat(78), list.join(", "));
    }
    Ok(())
}
