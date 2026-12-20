//! `nagare update-engine`: keeps yt-dlp current, which is what keeps downloads
//! working when YouTube changes.

use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::extractor::ytdlp::{self, locate, managed_path};

const RELEASES: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download";
const MAX_BINARY_BYTES: u64 = 256 * 1024 * 1024;

pub fn update_engine(config: &Config, install: bool) -> Result<()> {
    let managed = managed_path().context("no data directory on this system")?;
    let current = locate(config.ytdlp_path.as_deref());
    match current {
        Some(path) if !install && path != managed => self_update(&path),
        _ => install_managed(&managed),
    }
}

/// Runs `yt-dlp -U` for a binary installed outside Nagare.
fn self_update(program: &Path) -> Result<()> {
    println!("Updating {} ...", program.display());
    let status = Command::new(program)
        .arg("-U")
        .status()
        .with_context(|| format!("running {}", program.display()))?;
    if status.success() {
        if let Some(v) = ytdlp::version(program) {
            println!("yt-dlp {v} ready.");
        }
        return Ok(());
    }
    eprintln!(
        "\nyt-dlp could not update itself (it was probably installed by a package manager).\n\
         Update it there, for example:\n  \
         Arch:     sudo pacman -Syu yt-dlp\n  \
         pip:      python -m pip install -U \"yt-dlp[default]\"\n  \
         Windows:  winget upgrade yt-dlp.yt-dlp\n\
         or let Nagare manage its own copy:  nagare update-engine --install"
    );
    bail!("yt-dlp update failed")
}

/// Name of the official release asset for this platform.
pub fn asset_name() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else if cfg!(target_os = "macos") {
        "yt-dlp_macos"
    } else if cfg!(target_arch = "aarch64") {
        "yt-dlp_linux_aarch64"
    } else {
        "yt-dlp_linux"
    }
}

/// Finds the expected hash of `asset` in a `SHA2-256SUMS` file.
pub fn expected_hash(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == asset).then(|| hash.to_ascii_lowercase())
    })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Downloads the latest official yt-dlp, verifies its SHA-256 and installs it.
fn install_managed(target: &Path) -> Result<()> {
    let asset = asset_name();
    println!("Downloading {asset} from the official yt-dlp releases ...");
    let sums = ureq::get(&format!("{RELEASES}/SHA2-256SUMS"))
        .call()
        .context("downloading SHA2-256SUMS")?
        .into_body()
        .read_to_string()
        .context("reading SHA2-256SUMS")?;
    let expected = expected_hash(&sums, asset)
        .with_context(|| format!("{asset} is not listed in SHA2-256SUMS"))?;
    let binary = ureq::get(&format!("{RELEASES}/{asset}"))
        .call()
        .with_context(|| format!("downloading {asset}"))?
        .into_body()
        .with_config()
        .limit(MAX_BINARY_BYTES)
        .read_to_vec()
        .with_context(|| format!("reading {asset}"))?;
    let actual = sha256_hex(&binary);
    if actual != expected {
        bail!("checksum mismatch for {asset}: expected {expected}, got {actual}");
    }
    let parent = target.parent().context("invalid install path")?;
    fs::create_dir_all(parent)?;
    let staging = target.with_extension("download");
    fs::write(&staging, &binary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o755))?;
    }
    fs::rename(&staging, target).with_context(|| format!("installing {}", target.display()))?;
    let version = ytdlp::version(target).unwrap_or_else(|| "unknown version".into());
    println!(
        "Installed yt-dlp {version} at {} (SHA-256 verified).",
        target.display()
    );
    println!("Nagare uses this copy automatically; run this command again to update it.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_hashes_in_sums_file() {
        let sums = "ABC123  yt-dlp\n\
                    def456  yt-dlp.exe\n\
                    0789ff *yt-dlp_linux\n";
        assert_eq!(expected_hash(sums, "yt-dlp.exe").as_deref(), Some("def456"));
        assert_eq!(expected_hash(sums, "yt-dlp").as_deref(), Some("abc123"));
        assert_eq!(
            expected_hash(sums, "yt-dlp_linux").as_deref(),
            Some("0789ff")
        );
        assert_eq!(expected_hash(sums, "yt-dlp_macos"), None);
    }

    #[test]
    fn hashes_bytes() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
