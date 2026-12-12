//! Updates without an installer.
//!
//! Every release on GitHub also carries the bare program, `Seek.exe` (Seek is one
//! file: the UI is built into it). Seek asks GitHub for the latest release now and
//! then; when it is newer, the launcher shows a notice. Clicking it downloads the
//! new exe next to the running one, checks it, swaps the files (Windows lets a running
//! exe be renamed, not overwritten) and starts the new version, which waits for the old
//! one to quit.
//!
//! The check that matters is the signature: every release carries `Seek.exe.minisig`,
//! made in the release workflow with a secret key only the maintainer holds
//! (`crates/seek-sign`). Its public key is built into Seek (`update-key.pub`), and its
//! signed comment names the version, so neither a tampered download, a fake release,
//! nor an older signed exe passed off as newer gets installed. Size, SHA-256 and the
//! `MZ` header are checked too. Anything missing means no update: it fails closed.

use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/mpeters21575/seek/releases/latest";
/// Release pages are opened with the shell; only these may come from the API reply,
/// which the signature check assumes could be forged.
pub const RELEASES: &str = "https://github.com/mpeters21575/seek/releases";
/// Release asset holding the bare program (published by `.github/workflows/release.yml`).
pub const ASSET: &str = "Seek.exe";
/// Command-line flag for the new version: wait for this process id to exit first.
pub const AFTER_UPDATE: &str = "--after-update";
/// Release asset with the minisign signature of [`ASSET`].
pub const SIGNATURE: &str = "Seek.exe.minisig";
/// No real Seek.exe is this large; stops a runaway download.
const MAX_EXE: u64 = 200 * 1024 * 1024;
/// A minisign signature file is a few hundred bytes.
const MAX_SIGNATURE: u64 = 4096;
/// Public half of the release signing key (`cargo run -p seek-sign -- keygen`).
/// Empty: this build can't verify updates, so it never installs one.
const PUBLIC_KEY: &str = include_str!("../update-key.pub");

pub fn current() -> semver::Version {
    semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo version is semver")
}

/// A newer release that can be installed.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Available {
    pub version: String,
    /// Release page (notes).
    pub url: String,
    /// Swapping the exe works here (Windows). Elsewhere the notice opens the release page.
    pub can_install: bool,
    #[serde(skip)]
    download: String,
    #[serde(skip)]
    size: u64,
    /// Lower-case hex, from GitHub's `sha256:…` asset digest.
    #[serde(skip)]
    sha256: String,
    /// Download URL of [`SIGNATURE`].
    #[serde(skip)]
    signature: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

fn agent() -> ureq::Agent {
    // The OS certificate store (also trusts a company proxy's root, like the browser does).
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_body(Some(Duration::from_secs(300)))
        .user_agent(concat!("Seek/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// The latest release if it is newer than this build and has `Seek.exe`; `Ok(None)`: up to date.
pub fn check() -> Result<Option<Available>, String> {
    let body = agent()
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("could not reach GitHub: {e}"))?
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("could not read the release: {e}"))?;
    let release: Release = serde_json::from_str(&body).map_err(|e| format!("unexpected reply from GitHub: {e}"))?;
    Ok(newer(release, &current()))
}

fn newer(r: Release, now: &semver::Version) -> Option<Available> {
    if r.draft || r.prerelease || !r.html_url.starts_with(&format!("{RELEASES}/")) {
        return None;
    }
    let v = semver::Version::parse(r.tag_name.trim_start_matches('v')).ok()?;
    if &v <= now || !v.pre.is_empty() {
        return None;
    }
    let signature = r.assets.iter().find(|a| a.name.eq_ignore_ascii_case(SIGNATURE)).map(|a| a.browser_download_url.clone());
    let asset = r.assets.into_iter().find(|a| a.name.eq_ignore_ascii_case(ASSET))?;
    let sha256 = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(|h| h.to_ascii_lowercase());
    // Unsigned or without a digest: not offered at all (an update that can only fail is noise).
    let (Some(signature), Some(sha256)) = (signature, sha256) else {
        log::warn!("release {} has no signature or checksum for {ASSET}; ignoring it", r.tag_name);
        return None;
    };
    Some(Available { version: v.to_string(), url: r.html_url, can_install: cfg!(windows), download: asset.browser_download_url, size: asset.size, sha256, signature })
}

/// Download the new exe and put it in place of the running one. Returns the path to start.
/// On any failure the running exe is left (or put back) where it was.
pub fn install(a: &Available, progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    if !a.can_install {
        return Err("updating in place works on Windows only".into());
    }
    if a.size == 0 || a.size > MAX_EXE {
        return Err(format!("the download is {} bytes, which can't be right", a.size));
    }
    let (key, sig) = signature_for(a, PUBLIC_KEY, &fetch_signature(&a.signature)?)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (new, old) = (sibling(&exe, "new"), sibling(&exe, "old"));
    let _ = std::fs::remove_file(&new);
    if let Err(e) = download(a, &key, &sig, &new, progress) {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    swap(&exe, &new, &old).inspect_err(|_| {
        let _ = std::fs::remove_file(&new);
    })?;
    #[cfg(windows)]
    set_installed_version(&exe, &a.version);
    Ok(exe)
}

/// `Seek.exe` → `Seek.exe.new` / `Seek.exe.old`.
fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(suffix);
    exe.with_file_name(name)
}

fn fetch_signature(url: &str) -> Result<String, String> {
    agent()
        .get(url)
        .call()
        .map_err(|e| format!("could not download the signature: {e}"))?
        .body_mut()
        .with_config()
        .limit(MAX_SIGNATURE)
        .read_to_string()
        .map_err(|e| format!("could not read the signature: {e}"))
}

/// The built-in key and the release's signature, once the signature is known to be for
/// exactly this version of `Seek.exe`. The file itself is checked while it downloads.
fn signature_for(a: &Available, key: &str, sig: &str) -> Result<(PublicKey, Signature), String> {
    let key = PublicKey::decode(key).map_err(|_| "this build of Seek has no update key; download the new version from the release page".to_string())?;
    let sig = Signature::decode(sig).map_err(|e| format!("the update's signature is unreadable: {e}"))?;
    if sig.trusted_comment() != format!("{ASSET} {}", a.version) {
        return Err(format!("the update's signature is not for Seek {}", a.version));
    }
    // Wrong key id is caught here already; the bytes are checked as they arrive.
    key.verify_stream(&sig).map_err(|e| format!("the update is not signed by Seek's maintainer: {e}"))?;
    Ok((key, sig))
}

fn download(a: &Available, key: &PublicKey, sig: &Signature, to: &Path, mut progress: impl FnMut(u64, u64)) -> Result<(), String> {
    let mut resp = agent().get(&a.download).call().map_err(|e| format!("download failed: {e}"))?;
    let mut body = resp.body_mut().as_reader();
    let mut file = std::fs::File::create(to).map_err(|e| format!("can't write next to Seek ({}): {e}", to.display()))?;
    let mut check = Check::new(a, key, sig)?;
    let (mut got, mut buf) = (0u64, vec![0u8; 64 * 1024]);
    loop {
        let n = body.read(&mut buf).map_err(|e| format!("download failed: {e}"))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > a.size {
            return Err("the download is larger than GitHub said".into());
        }
        check.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| format!("can't write the update: {e}"))?;
        progress(got, a.size);
    }
    file.sync_all().map_err(|e| format!("can't write the update: {e}"))?;
    if got != a.size {
        return Err(format!("the download stopped early ({got} of {} bytes)", a.size));
    }
    check.finish()
}

/// Everything checked on the downloaded bytes: signature, SHA-256, `MZ` header.
struct Check<'a> {
    sha256: &'a str,
    hash: sha2::Sha256,
    verifier: minisign_verify::StreamVerifier<'a>,
    head: Vec<u8>,
}

impl<'a> Check<'a> {
    fn new(a: &'a Available, key: &'a PublicKey, sig: &'a Signature) -> Result<Self, String> {
        use sha2::Digest;
        let verifier = key.verify_stream(sig).map_err(|e| format!("the update is not signed by Seek's maintainer: {e}"))?;
        Ok(Check { sha256: &a.sha256, hash: sha2::Sha256::new(), verifier, head: Vec::with_capacity(2) })
    }

    fn update(&mut self, chunk: &[u8]) {
        use sha2::Digest;
        if self.head.len() < 2 {
            self.head.extend(chunk.iter().take(2 - self.head.len()));
        }
        self.hash.update(chunk);
        self.verifier.update(chunk);
    }

    fn finish(mut self) -> Result<(), String> {
        use sha2::Digest;
        let hex: String = self.hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if hex != self.sha256 {
            return Err("the download is damaged (checksum does not match)".into());
        }
        self.verifier.finalize().map_err(|_| "the update is not signed by Seek's maintainer; it was not installed".to_string())?;
        if self.head != b"MZ".as_slice() {
            return Err("the download is not a Windows program".into());
        }
        Ok(())
    }
}

/// running exe → `.old`, `.new` → running exe; put the old one back if the second step fails.
fn swap(exe: &Path, new: &Path, old: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(old);
    std::fs::rename(exe, old).map_err(|e| format!("can't replace {} ({e}). Download the new version from the release page instead.", exe.display()))?;
    if let Err(e) = std::fs::rename(new, exe) {
        let _ = std::fs::rename(old, exe);
        return Err(format!("can't put the new version in place: {e}"));
    }
    Ok(())
}

/// Delete what an earlier update left behind (`Seek.exe.old`, a half-done `.new`).
pub fn clean_up() {
    let Ok(exe) = std::env::current_exe() else { return };
    for p in [sibling(&exe, "old"), sibling(&exe, "new")] {
        for _ in 0..10 {
            if !p.exists() || std::fs::remove_file(&p).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500)); // the old process may still be closing
        }
    }
}

/// Start the new version; it waits for this process to exit before it takes over
/// (otherwise the single-instance check would hand it back to us).
pub fn relaunch(exe: &Path) -> Result<(), String> {
    std::process::Command::new(exe)
        .arg(AFTER_UPDATE)
        .arg(std::process::id().to_string())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("the update is installed, but the new version did not start: {e}"))
}

/// In the new version, before anything else: wait (at most 30 s) for the old one to exit.
pub fn wait_for_exit(pid: u32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
        // SAFETY: plain Win32 calls; the handle is closed after the wait.
        unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !h.is_null() {
                WaitForSingleObject(h, 30_000);
                CloseHandle(h);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = pid;
}

/// Installed with the NSIS installer (its `uninstall.exe` sits next to Seek): update the
/// version shown in Settings → Apps, which the installer also uses to detect upgrades.
#[cfg(windows)]
fn set_installed_version(exe: &Path, version: &str) {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ};
    if !exe.with_file_name("uninstall.exe").exists() {
        return; // a portable copy
    }
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key_name, value) = (wide(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Seek"), wide(version));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: opens an existing HKCU key (per-user install) and closes it again.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, key_name.as_ptr(), 0, KEY_SET_VALUE, &mut key) == 0 {
            let name = wide("DisplayVersion");
            RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, value.as_ptr().cast(), (value.len() * 2) as u32);
            RegCloseKey(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, assets: &[&str]) -> Release {
        Release {
            tag_name: tag.into(),
            html_url: format!("{RELEASES}/tag/{tag}"),
            draft: false,
            prerelease: false,
            assets: assets
                .iter()
                .map(|n| Asset { name: n.to_string(), size: 10, browser_download_url: format!("https://example.invalid/{n}"), digest: Some("sha256:ABCD".into()) })
                .collect(),
        }
    }

    #[test]
    fn only_newer_releases_with_the_exe_count() {
        let now = semver::Version::parse("0.5.1").unwrap();
        let a = newer(release("v0.6.0", &["Seek_0.6.0_x64-setup.exe", "Seek.exe", "Seek.exe.minisig"]), &now).expect("newer");
        assert_eq!(a.version, "0.6.0");
        assert_eq!(a.sha256, "abcd");
        assert_eq!(a.signature, "https://example.invalid/Seek.exe.minisig");
        assert!(newer(release("v0.6.0", &["Seek.exe"]), &now).is_none(), "unsigned");
        let mut no_digest = release("v0.6.0", &["Seek.exe", "Seek.exe.minisig"]);
        no_digest.assets.iter_mut().for_each(|a| a.digest = None);
        assert!(newer(no_digest, &now).is_none(), "no checksum");
        assert!(newer(release("v0.5.1", &["Seek.exe"]), &now).is_none(), "same version");
        assert!(newer(release("v0.5.0", &["Seek.exe"]), &now).is_none(), "older");
        assert!(newer(release("v0.6.0", &["Seek_0.6.0_x64-setup.exe"]), &now).is_none(), "installer only");
        assert!(newer(release("v0.6.0-beta.1", &["Seek.exe"]), &now).is_none(), "pre-release");
        assert!(newer(release("nightly", &["Seek.exe"]), &now).is_none(), "not a version");
        let mut draft = release("v0.6.0", &["Seek.exe"]);
        draft.draft = true;
        assert!(newer(draft, &now).is_none(), "draft");
        // The release page link is opened by the shell: only GitHub's page for this project.
        for url in [r"\\attacker\share\x.exe", "file:///C:/x.exe", "https://github.com/mpeters21575/seek/releasesX", "https://evil.example/mpeters21575/seek/releases/"] {
            let mut r = release("v0.6.0", &["Seek.exe", "Seek.exe.minisig"]);
            r.html_url = url.into();
            assert!(newer(r, &now).is_none(), "{url}");
        }
    }

    #[test]
    fn swap_replaces_and_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("Seek.exe");
        let (new, old) = (sibling(&exe, "new"), sibling(&exe, "old"));
        assert_eq!(new.file_name().unwrap(), "Seek.exe.new");
        std::fs::write(&exe, "v1").unwrap();
        std::fs::write(&new, "v2").unwrap();
        swap(&exe, &new, &old).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "v2");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "v1");
        // No new file: the running exe is put back.
        assert!(swap(&exe, &new, &old).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "v2");
    }

    /// A key pair, a fake exe and its signature for `version`, like the release workflow makes.
    struct Signed {
        key: String,
        exe: Vec<u8>,
        sig: String,
    }

    fn signed(version: &str) -> Signed {
        use minisign::{KeyAlgorithm, KeyPair};
        let pair = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap();
        let exe = b"MZ fake program".to_vec();
        let sig = minisign::sign(Some(&pair.pk), &pair.sk, &exe[..], Some(&format!("Seek.exe {version}")), None).unwrap().to_string();
        Signed { key: pair.pk.to_box().unwrap().to_string(), exe, sig }
    }

    fn available(version: &str, exe: &[u8]) -> Available {
        use sha2::Digest;
        let sha256 = sha2::Sha256::digest(exe).iter().map(|b| format!("{b:02x}")).collect();
        Available { version: version.into(), url: String::new(), can_install: true, download: String::new(), size: exe.len() as u64, sha256, signature: String::new() }
    }

    fn check(a: &Available, key: &str, sig: &str, bytes: &[u8]) -> Result<(), String> {
        let (key, sig) = signature_for(a, key, sig)?;
        let mut c = Check::new(a, &key, &sig)?;
        for chunk in bytes.chunks(4) {
            c.update(chunk);
        }
        c.finish()
    }

    #[test]
    fn signed_release_passes() {
        let s = signed("0.7.0");
        check(&available("0.7.0", &s.exe), &s.key, &s.sig, &s.exe).unwrap();
    }

    #[test]
    fn tampered_exe_is_refused() {
        let s = signed("0.7.0");
        let mut bad = s.exe.clone();
        bad[5] ^= 1;
        // Even with a matching SHA-256 (the attacker controls the API reply too).
        let err = check(&available("0.7.0", &bad), &s.key, &s.sig, &bad).unwrap_err();
        assert!(err.contains("not signed"), "{err}");
    }

    #[test]
    fn other_key_is_refused() {
        let (s, other) = (signed("0.7.0"), signed("0.7.0"));
        assert!(check(&available("0.7.0", &s.exe), &other.key, &s.sig, &s.exe).is_err());
    }

    #[test]
    fn old_signed_exe_cannot_pose_as_newer() {
        let s = signed("0.6.0");
        let err = check(&available("0.7.0", &s.exe), &s.key, &s.sig, &s.exe).unwrap_err();
        assert!(err.contains("not for Seek 0.7.0"), "{err}");
    }

    #[test]
    fn missing_key_or_signature_fails_closed() {
        let s = signed("0.7.0");
        let a = available("0.7.0", &s.exe);
        assert!(check(&a, "", &s.sig, &s.exe).unwrap_err().contains("no update key"));
        assert!(check(&a, &s.key, "", &s.exe).is_err());
        let mut wrong_sum = a.clone();
        wrong_sum.sha256 = "00".into();
        assert!(check(&wrong_sum, &s.key, &s.sig, &s.exe).unwrap_err().contains("checksum"));
    }
}
