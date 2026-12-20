//! `nagare import` file arguments, run through the real binary.

#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Output};

/// Runs `nagare import --dry-run <arg>` with `home` as the home directory.
fn import(home: &Path, arg: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nagare"))
        .args(["import", "--dry-run", arg])
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .output()
        .expect("nagare runs")
}

/// A list with no entries: reading it fails with a message of its own,
/// before any network access.
fn empty_list(home: &Path) {
    let dir = home.join("Música");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("00 Todo mezclado.m3u"), "#EXTM3U\n# nothing yet\n").unwrap();
}

#[test]
fn quoted_tilde_paths_expand_to_the_home_directory() {
    let home = tempfile::tempdir().unwrap();
    empty_list(home.path());
    let out = import(home.path(), "~/Música/00 Todo mezclado.m3u");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("no entries found in the import files"),
        "{stderr}"
    );
}

#[test]
fn plain_paths_still_work() {
    let home = tempfile::tempdir().unwrap();
    empty_list(home.path());
    let path = home.path().join("Música/00 Todo mezclado.m3u");
    let out = import(home.path(), path.to_str().unwrap());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("no entries found in the import files"),
        "{stderr}"
    );

    let missing = import(home.path(), "~/Música/missing.m3u");
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(!missing.status.success());
    assert!(stderr.contains("Música/missing.m3u"), "{stderr}");
}
