use ed25519_compact::{PublicKey, Signature};
use serde::Deserialize;
use std::fs;
use std::io::{self, Error, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const RELEASES: &str = "https://github.com/chewton2k/leo-code/releases/latest";
const PUBLIC_KEY_HEX: &str = "fb9d8d2a5a99f5c6ea8e72302b6a3a1d16d8fe26c5db5200ecb354e5358bf524";
const ASSET: &str = "leo-aarch64-apple-darwin.app.tar.gz";
const MAX_ARCHIVE: u64 = 64 * 1024 * 1024;
const PREVIOUS_APP: &str = "Leo Code (previous).app";
const STAGING_PREFIX: &str = ".leo-update-";
const STAGE_MIN_AGE: Duration = Duration::from_secs(3600);
const RUN_LIMIT: Duration = Duration::from_secs(150);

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
pub(crate) fn version(text: &str) -> Option<[u64; 3]> {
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
    run_within(command, RUN_LIMIT)
}

fn run_within(command: &mut Command, limit: Duration) -> io::Result<Vec<u8>> {
    let program = command.get_program().to_string_lossy().into_owned();
    let (status, stdout, stderr) = crate::env::run_capped(command, limit, 1 << 20).map_err(|e| Error::new(e.kind(), format!("{program}: {e}")))?;
    if !status.success() {
        return Err(Error::other(format!("{program}: {status} {}", String::from_utf8_lossy(&stderr).trim())));
    }
    Ok(stdout)
}

pub(crate) fn curl(url: &str, seconds: u32, limit: u64) -> Command {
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

fn bundle_field(bundle: &Path, query: &str) -> io::Result<Vec<u8>> {
    let plist = bundle.join("Contents/Info.plist");
    run(Command::new("/usr/libexec/PlistBuddy").args(["-c", query]).arg(plist))
}

fn bundle_version(bundle: &Path) -> io::Result<String> {
    let value = bundle_field(bundle, "Print :CFBundleShortVersionString")?;
    Ok(String::from_utf8_lossy(&value).trim().to_owned())
}

fn is_leo_bundle(bundle: &Path) -> bool {
    let contents = bundle.join("Contents");
    fs::symlink_metadata(bundle).is_ok_and(|metadata| metadata.is_dir())
        && fs::symlink_metadata(&contents).is_ok_and(|metadata| metadata.is_dir())
        && fs::symlink_metadata(contents.join("Info.plist")).is_ok_and(|metadata| metadata.is_file())
        && bundle_field(bundle, "Print :CFBundleIdentifier").is_ok_and(|id| id.as_slice() == b"dev.leo.code\n")
}

fn is_previous_bundle(bundle: &Path) -> bool {
    bundle.file_name().is_some_and(|name| name.eq_ignore_ascii_case(std::ffi::OsStr::new(PREVIOUS_APP)))
}

fn lock_dir(dir: &Path) -> io::Result<fs::File> {
    let dir = fs::File::open(dir)?;
    if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(Error::last_os_error());
    }
    Ok(dir)
}

fn remove_abandoned_stages(apps: &Path) -> io::Result<()> {
    let mut result = Ok(());
    for entry in fs::read_dir(apps)? {
        let entry = entry?;
        let staged = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix(STAGING_PREFIX))
            .is_some_and(|id| uuid::Uuid::try_parse(id).is_ok_and(|parsed| parsed.to_string() == id));
        if !staged || !entry.file_type()?.is_dir() {
            continue;
        }
        if entry.metadata()?.modified()?.elapsed().is_ok_and(|age| age >= STAGE_MIN_AGE) {
            let removed = lock_dir(&entry.path()).and_then(|_unused| fs::remove_dir_all(entry.path()));
            if !removed.as_ref().is_err_and(|error| matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::NotFound)) {
                result = result.and(removed);
            }
        }
    }
    result
}

fn remove_previous_for(bundle: &Path) -> io::Result<()> {
    if is_previous_bundle(bundle) || !is_leo_bundle(bundle) {
        return Ok(());
    }
    let apps = bundle.parent().expect("absolute bundle path");
    let _parent = lock_dir(apps)?;
    if bundle_version(bundle)? != env!("CARGO_PKG_VERSION") {
        return Ok(());
    }
    let swept = remove_abandoned_stages(apps);
    let previous = bundle.with_file_name(PREVIOUS_APP);
    if is_leo_bundle(&previous) {
        fs::remove_dir_all(previous)?;
    }
    swept
}

pub fn remove_previous() -> io::Result<()> {
    if !enabled() {
        return Ok(());
    }
    let exe = std::env::current_exe().and_then(fs::canonicalize)?;
    app_bundle(&exe).map_or(Ok(()), remove_previous_for)
}

#[cfg(target_os = "macos")]
fn rename_bundle(old: &Path, new: &Path, flags: libc::c_uint) -> io::Result<()> {
    use std::ffi::CString;
    let old = CString::new(old.as_os_str().as_encoded_bytes())?;
    let new = CString::new(new.as_os_str().as_encoded_bytes())?;
    if unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), flags) } != 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn park_previous(old: &Path, bundle: &Path) -> io::Result<()> {
    let previous = bundle.with_file_name(PREVIOUS_APP);
    let flags = match fs::symlink_metadata(&previous) {
        Err(error) if error.kind() == ErrorKind::NotFound => libc::RENAME_EXCL,
        Err(error) => return Err(error),
        Ok(_) if is_leo_bundle(&previous) => libc::RENAME_SWAP,
        Ok(_) => return Err(Error::other("Previous app path is occupied by something other than a Leo Code bundle")),
    };
    rename_bundle(old, &previous, flags)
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
    if is_previous_bundle(bundle) {
        return Ok(Outcome::Available(manifest.version));
    }
    let stage = bundle.with_file_name(format!("{STAGING_PREFIX}{}", uuid::Uuid::new_v4()));
    match fs::DirBuilder::new().mode(0o700).create(&stage) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::PermissionDenied || error.raw_os_error() == Some(libc::EROFS) => {
            return Ok(Outcome::Available(manifest.version));
        }
        Err(error) => return Err(error),
    }
    let stage = Staging(stage);
    let _in_use = lock_dir(&stage.0)?;
    let archive = stage.0.join(ASSET);
    run(curl(&manifest.url, 120, MAX_ARCHIVE).arg("-o").arg(&archive))?;
    if fs::metadata(&archive)?.len() > MAX_ARCHIVE {
        return Err(Error::other("Update archive is too large"));
    }
    let hash = run(Command::new("/usr/bin/shasum").args(["-a", "256", ASSET]).current_dir(&stage.0))?;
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
    let _parent = lock_dir(bundle.parent().expect("absolute bundle path"))?;
    if !is_leo_bundle(bundle) || bundle_version(bundle)? != current {
        return Err(Error::other("The installed app changed during the update"));
    }
    if !auto_install() {
        return Ok(Outcome::Available(manifest.version));
    }
    #[cfg(target_os = "macos")]
    {
        rename_bundle(bundle, &new, libc::RENAME_SWAP)?;
        if let Err(error) = park_previous(&new, bundle) {
            eprintln!("leo: park previous app: {error}");
        }
    }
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
    fn a_hung_update_step_fails_and_its_files_are_removed() {
        let stage = std::env::temp_dir().join(format!("leo-update-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&stage).unwrap();
        let started = std::time::Instant::now();
        let step = |stage: Staging| run_within(Command::new("/bin/sleep").arg("6").current_dir(&stage.0), Duration::from_millis(200));
        assert_eq!(step(Staging(stage.clone())).unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!stage.exists());
        assert_eq!(run(Command::new("/bin/echo").arg("ok")).unwrap(), b"ok\n");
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

#[cfg(all(test, target_os = "macos"))]
mod previous_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn scratch() -> Staging {
        let path = std::env::temp_dir().join(format!("leo-update-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Staging(path)
    }

    fn write_bundle(bundle: &Path, id: &str, version: &str) {
        let contents = bundle.join("Contents");
        fs::create_dir_all(&contents).unwrap();
        fs::write(
            contents.join("Info.plist"),
            format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>"#),
        ).unwrap();
    }

    #[test]
    fn parks_the_old_bundle_and_replaces_an_earlier_backup() {
        let root = scratch();
        let app = root.0.join("Leo Code.app");
        let previous = root.0.join("Leo Code (previous).app");
        let stage = root.0.join(".stage/Leo Code.app");
        write_bundle(&app, "dev.leo.code", "1.0.3");
        write_bundle(&stage, "dev.leo.code", "1.0.1");
        park_previous(&stage, &app).unwrap();
        assert!(!stage.exists());
        assert_eq!(bundle_version(&previous).unwrap(), "1.0.1");

        write_bundle(&stage, "dev.leo.code", "1.0.2");
        park_previous(&stage, &app).unwrap();
        assert_eq!(bundle_version(&previous).unwrap(), "1.0.2");
        assert_eq!(bundle_version(&stage).unwrap(), "1.0.1");
        assert_eq!(bundle_version(&app).unwrap(), "1.0.3");
    }

    #[test]
    fn leaves_foreign_bundles_and_symlinks_at_the_backup_path_alone() {
        let root = scratch();
        let app = root.0.join("Leo Code.app");
        let previous = root.0.join("Leo Code (previous).app");
        let stage = root.0.join(".stage/Leo Code.app");
        write_bundle(&app, "dev.leo.code", env!("CARGO_PKG_VERSION"));
        write_bundle(&stage, "dev.leo.code", "1.0.1");
        write_bundle(&previous, "dev.other.app", "1.0.0");
        assert!(park_previous(&stage, &app).is_err());
        remove_previous_for(&app).unwrap();
        assert_eq!(bundle_field(&previous, "Print :CFBundleIdentifier").unwrap().as_slice(), b"dev.other.app\n");

        fs::remove_dir_all(&previous).unwrap();
        symlink(&stage, &previous).unwrap();
        assert!(park_previous(&stage, &app).is_err());
        remove_previous_for(&app).unwrap();
        assert_eq!(fs::read_link(&previous).unwrap(), stage);
        assert_eq!(bundle_version(&stage).unwrap(), "1.0.1");
    }

    fn folder(root: &Path, name: String, age: Duration) -> PathBuf {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("leftover"), "x").unwrap();
        fs::File::open(&path).unwrap().set_modified(std::time::SystemTime::now() - age).unwrap();
        path
    }

    fn stage_name() -> String {
        format!("{STAGING_PREFIX}{}", uuid::Uuid::new_v4())
    }

    #[test]
    fn removes_only_old_update_folders_nothing_is_using() {
        let root = scratch();
        let app = root.0.join("Leo Code.app");
        write_bundle(&app, "dev.leo.code", env!("CARGO_PKG_VERSION"));
        let old = STAGE_MIN_AGE * 2;
        let abandoned = folder(&root.0, stage_name(), old);
        let recent = folder(&root.0, stage_name(), Duration::ZERO);
        let busy = folder(&root.0, stage_name(), old);
        let unrelated = folder(&root.0, format!("{STAGING_PREFIX}notes"), old);
        let unhyphenated = folder(&root.0, format!("{STAGING_PREFIX}{}", uuid::Uuid::new_v4().simple()), old);
        let linked = root.0.join(stage_name());
        symlink(&unrelated, &linked).unwrap();
        let _in_use = lock_dir(&busy).unwrap();

        remove_previous_for(&app).unwrap();

        assert!(!abandoned.exists());
        for kept in [&recent, &busy, &unrelated, &unhyphenated] {
            assert!(kept.join("leftover").exists(), "{}", kept.display());
        }
        assert!(linked.is_symlink());
    }

    #[test]
    fn reports_an_update_folder_it_cannot_open_and_still_removes_the_rest() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch();
        let app = root.0.join("Leo Code.app");
        write_bundle(&app, "dev.leo.code", env!("CARGO_PKG_VERSION"));
        let closed = folder(&root.0, stage_name(), STAGE_MIN_AGE * 2);
        let abandoned = folder(&root.0, stage_name(), STAGE_MIN_AGE * 2);
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();

        let result = remove_previous_for(&app);
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();

        assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert!(!abandoned.exists());
    }

    #[test]
    fn only_the_current_install_can_remove_its_backup() {
        let root = scratch();
        let app = root.0.join("Leo Code.app");
        let previous = root.0.join("Leo Code (previous).app");
        write_bundle(&previous, "dev.leo.code", env!("CARGO_PKG_VERSION"));
        remove_previous_for(&previous).unwrap();
        assert!(previous.is_dir());

        write_bundle(&app, "dev.leo.code", "0.0.0");
        let interrupted = folder(&root.0, stage_name(), STAGE_MIN_AGE * 2);
        remove_previous_for(&app).unwrap();
        assert!(previous.is_dir());
        assert!(interrupted.is_dir());

        write_bundle(&app, "dev.leo.code", env!("CARGO_PKG_VERSION"));
        remove_previous_for(&app).unwrap();
        assert!(!previous.exists());
        assert!(app.is_dir());
    }
}
