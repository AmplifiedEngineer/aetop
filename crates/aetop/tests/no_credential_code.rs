// SPDX-FileCopyrightText: 2026 Igor Santos
// SPDX-License-Identifier: Apache-2.0

//! Keeps login tokens out of the crate: no source names the Anthropic API host
//! or the Keychain item Claude Code keeps its token in.

use std::fs;
use std::path::{Path, PathBuf};

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the telemetry crate sits in the crates folder")
        .to_path_buf()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Names a manifest declares: `name = ...`, `name.workspace = ...` and
/// `[dependencies.name]` headers.
fn dependency_names(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if let Some(table) = l.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
                return table
                    .rsplit_once("dependencies.")
                    .map(|(_, name)| name.to_string());
            }
            let (key, _) = l.split_once('=')?;
            Some(key.split('.').next()?.trim().to_string())
        })
        .collect()
}

fn files_containing(needle: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for krate in fs::read_dir(crates_dir()).expect("crates folder").flatten() {
        rust_files(&krate.path().join("src"), &mut files);
    }
    assert!(!files.is_empty());
    files
        .into_iter()
        .filter(|f| fs::read_to_string(f).is_ok_and(|text| text.contains(needle)))
        .collect()
}

#[test]
fn no_source_names_the_anthropic_api_host_or_the_token_keychain_item() {
    // Built in parts so this file does not hold the names itself.
    let names = [
        ["api.", "anthropic", ".com"].concat(),
        ["Claude Code-", "credentials"].concat(),
    ];
    for name in names {
        assert_eq!(files_containing(&name), Vec::<PathBuf>::new(), "{name}");
    }
}

/// The one HTTP client the crate may depend on.
const ALLOWED_CLIENT: &str = "ureq";

#[test]
fn the_aetop_crate_has_only_ureq_as_http_client() {
    let clients = [
        "reqwest",
        "hyper",
        "attohttpc",
        "isahc",
        "surf",
        "curl",
        "minreq",
    ];
    let manifest = |krate: &str| {
        fs::read_to_string(crates_dir().join(krate).join("Cargo.toml")).expect("manifest")
    };
    let aetop = dependency_names(&manifest("aetop"));

    for client in clients {
        assert!(!aetop.iter().any(|n| n == client), "aetop: {client}");
    }
    assert!(
        aetop.iter().any(|n| n == ALLOWED_CLIENT),
        "aetop: {ALLOWED_CLIENT}"
    );
}

#[test]
fn the_name_reader_sees_dotted_keys_and_dependency_tables() {
    let text =
        "[dependencies]\nreqwest.workspace = true\n[dev-dependencies.curl]\nversion = \"1\"\n";

    let found = dependency_names(text);

    assert!(found.contains(&"reqwest".to_string()));
    assert!(found.contains(&"curl".to_string()));
}
