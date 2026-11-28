use ed25519_compact::{PublicKey, Signature};
use serde::Deserialize;
use std::fs;
use std::io::{self, Error, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const RELEASES: &str = "https://github.com/chewton2k/leo-code/releases/latest";
const PUBLIC_KEY_HEX: &str = "fb9d8d2a5a99f5c6ea8e72302b6a3a1d16d8fe26c5db5200ecb354e5358bf524";
const ASSET: &str = "leo-aarch64-apple-darwin.app.tar.gz";
const MAX_ARCHIVE: u64 = 64 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct Manifest {
    version: String,
    url: String,
    signature: String,
    sha256: String,
}

pub enum Outcome {
    Current,
    Available(String),
    Ready(String, PathBuf),
}

pub fn enabled() -> bool {
    cfg!(target_os = "macos") && !cfg!(test) && std::env::var("LEO_NO_UPDATE").as_deref() != Ok("1")
}

// shortcut: releases use X.Y.Z only; use a semver crate when publishing prereleases.
fn version(text: &str) -> Option<[u64; 3]> {
    let mut parts = text.split('.');
    let mut version = [0; 3];
    for number in &mut version {
        let part = parts.next()?;
        if !part.bytes().all(|b| b.is_ascii_digit()) || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(version)
}

fn verified(key: &[u8], signature: &[u8], bytes: &[u8]) -> bool {
    match (PublicKey::from_slice(key), Signature::from_slice(signature)) {
        (Ok(key), Ok(signature)) => key.verify(bytes, &signature).is_ok(),
        _ => false,
    }
}

fn run(command: &mut Command) -> io::Result<Vec<u8>> {
    let output = command.output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::other(format!("{}: {} {}", command.get_program().to_string_lossy(), output.status, stderr.trim())));
    }
    Ok(output.stdout)
}

fn curl(url: &str, seconds: u32, limit: u64) -> Command {
    let mut command = Command::new("/usr/bin/curl");
    command.args(["-q", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-time"]);
    command.arg(seconds.to_string()).arg("--max-filesize").arg(limit.to_string()).arg(url);
    command
}

fn app_bundle(exe: &Path) -> Option<&Path> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (exe.file_name()? == "leo-code" && macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension()? == "app")
        .then_some(bundle)
}

struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("leo: update cleanup: {error}");
        }
    }
}

fn bundle_version(bundle: &Path) -> io::Result<String> {
    let plist = bundle.join("Contents/Info.plist");
    let value = run(Command::new("/usr/libexec/PlistBuddy").args(["-c", "Print :CFBundleShortVersionString"]).arg(plist))?;
    Ok(String::from_utf8_lossy(&value).trim().to_owned())
}

#[cfg(target_os = "macos")]
fn swap(old: &Path, new: &Path) -> io::Result<()> {
    use std::ffi::CString;
    let old = CString::new(old.as_os_str().as_encoded_bytes())?;
    let new = CString::new(new.as_os_str().as_encoded_bytes())?;
    // The old bundle moves into Staging for cleanup only after the atomic exchange succeeds.
    if unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

pub fn check(auto_install: impl Fn() -> bool) -> io::Result<Outcome> {
    let manifest: Manifest = serde_json::from_slice(&run(&mut curl(&format!("{RELEASES}/download/latest.json"), 20, 64 * 1024))?)?;
    let current = env!("CARGO_PKG_VERSION");
    let latest = version(&manifest.version).ok_or_else(|| Error::other("Invalid release version"))?;
    if latest <= version(current).ok_or_else(|| Error::other("Invalid package version"))? {
        return Ok(Outcome::Current);
    }
    let expected_url = format!("https://github.com/chewton2k/leo-code/releases/download/v{}/{ASSET}", manifest.version);
    if manifest.url != expected_url {
        return Err(Error::other("Unexpected release download URL"));
    }
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) || !auto_install() {
        return Ok(Outcome::Available(manifest.version));
    }
    let exe = std::env::current_exe()?.canonicalize()?;
    let Some(bundle) = app_bundle(&exe) else { return Ok(Outcome::Available(manifest.version)) };
    let stage = bundle.with_file_name(format!(".leo-update-{}", uuid::Uuid::new_v4()));
    match fs::DirBuilder::new().mode(0o700).create(&stage) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::PermissionDenied || error.raw_os_error() == Some(libc::EROFS) => {
            return Ok(Outcome::Available(manifest.version));
        }
        Err(error) => return Err(error),
    }
    let stage = Staging(stage);
    let archive = stage.0.join(ASSET);
    run(curl(&manifest.url, 120, MAX_ARCHIVE).arg("-o").arg(&archive))?;
    if fs::metadata(&archive)?.len() > MAX_ARCHIVE {
        return Err(Error::other("Update archive is too large"));
    }
    let hash = run(Command::new("/usr/bin/shasum").args(["-a", "256"]).stdin(Stdio::from(fs::File::open(&archive)?)))?;
    if String::from_utf8_lossy(&hash).split_whitespace().next() != Some(manifest.sha256.as_str()) {
        return Err(Error::other("Update archive SHA-256 mismatch"));
    }
    let encoded = stage.0.join("signature.txt");
    fs::write(&encoded, &manifest.signature)?;
    let signature = run(Command::new("/usr/bin/base64").args(["-D", "-i"]).arg(encoded))?;
    let key: [u8; 32] = std::array::from_fn(|i| u8::from_str_radix(&PUBLIC_KEY_HEX[2 * i..2 * i + 2], 16).expect("hex public key"));
    if !verified(&key, &signature, &fs::read(&archive)?) {
        return Err(Error::other("Invalid update signature"));
    }

    run(Command::new("/usr/bin/tar").arg("-xzf").arg(&archive).arg("-C").arg(&stage.0))?;
    let new = stage.0.join("Leo Code.app");
    run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&new))?;
    if bundle_version(&new)? != manifest.version {
        return Err(Error::other("Update bundle version mismatch"));
    }
    let parent = fs::File::open(bundle.parent().expect("absolute bundle path"))?;
    if unsafe { libc::flock(parent.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(Error::last_os_error());
    }
    if bundle_version(bundle)? != current {
        return Err(Error::other("The installed app changed during the update"));
    }
    if !auto_install() {
        return Ok(Outcome::Available(manifest.version));
    }
    #[cfg(target_os = "macos")]
    swap(bundle, &new)?;
    Ok(Outcome::Ready(manifest.version, bundle.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_compact::{KeyPair, Seed};

    #[test]
    fn compares_release_versions_numerically() {
        assert!(version("0.10.0") > version("0.9.12"));
        assert_eq!(version("1.2.3"), Some([1, 2, 3]));
        for invalid in ["1.2", "1.2.3.4", "1.2.3-rc.1", "1.02.3", "1.+2.3"] {
            assert_eq!(version(invalid), None);
        }
    }

    #[test]
    fn verifies_an_archive_signature_and_rejects_tampering() {
        let pair = KeyPair::from_seed(Seed::new([42; 32]));
        let bytes = b"leo release";
        let signature = pair.sk.sign(bytes, None);
        assert!(verified(&pair.pk[..], &signature[..], bytes));
        let mut changed = *bytes;
        changed[0] ^= 1;
        assert!(!verified(&pair.pk[..], &signature[..], &changed));
    }

    #[test]
    fn parses_a_release_manifest() {
        let raw = r#"{"version":"0.1.1","notes":"A release","url":"https://example.com/app","signature":"AA==","sha256":"abc"}"#;
        let manifest: Manifest = serde_json::from_str(raw).unwrap();
        assert_eq!(manifest.version, "0.1.1");
        assert_eq!(manifest.url, "https://example.com/app");
        assert_eq!(manifest.signature, "AA==");
        assert_eq!(manifest.sha256, "abc");
        assert!(serde_json::from_str::<Manifest>(r#"{"version":"0.1.1"}"#).is_err());
    }
}
