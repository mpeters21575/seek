//! Signs release builds so that running copies of Seek accept them as updates
//! (`crates/seek-app/src/update.rs` checks the signature before it swaps the exe).
//!
//! ```text
//! cargo run -p seek-sign -- keygen <secret-key-file>
//!     New Ed25519 key pair. The secret key goes to <secret-key-file> (keep it out of
//!     the repository); the public key is written to crates/seek-app/update-key.pub.
//! cargo run -p seek-sign -- sign <Seek.exe> <version>
//!     Writes <Seek.exe>.minisig. The secret key comes from the environment variable
//!     SEEK_SIGNING_KEY (the whole contents of the secret key file).
//! ```
//!
//! Signatures are plain minisign (Ed25519, prehashed); the trusted comment
//! `Seek.exe <version>` is signed too, so an old signed exe can't pass as a newer one.

use minisign::{KeyAlgorithm, KeyPair, PublicKeyBox, SecretKeyBox};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const PUBLIC_KEY_FILE: &str = "crates/seek-app/update-key.pub";
const KEY_ENV: &str = "SEEK_SIGNING_KEY";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", secret] => keygen(Path::new(secret), false),
        ["keygen", secret, "--force"] => keygen(Path::new(secret), true),
        ["sign", file, version] => sign(Path::new(file), version),
        _ => Err("usage: seek-sign keygen <secret-key-file> [--force] | seek-sign sign <Seek.exe> <version>".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("seek-sign: {e}");
            ExitCode::FAILURE
        }
    }
}

fn keygen(secret: &Path, force: bool) -> Result<(), String> {
    let pub_file = workspace_root().join(PUBLIC_KEY_FILE);
    // Installed copies trust only the key they were built with: a new one strands them.
    if !force && std::fs::read_to_string(&pub_file).is_ok_and(|k| !k.trim().is_empty()) {
        return Err(format!("{} already holds the key installed copies trust; replacing it stops their updates (add --force if that is really meant)", pub_file.display()));
    }
    let pair = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).map_err(|e| e.to_string())?;
    let sk = pair.sk.to_box(Some("Seek update signing key")).map_err(|e| e.to_string())?.to_string();
    let pk = pair.pk.to_box().map_err(|e| e.to_string())?.to_string();
    let mut file = std::fs::OpenOptions::new();
    file.write(true).create_new(true); // never over an existing key
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
    let write = file.open(secret).and_then(|mut f| std::io::Write::write_all(&mut f, sk.as_bytes()));
    write.map_err(|e| format!("can't write {}: {e}", secret.display()))?;
    std::fs::write(&pub_file, &pk).map_err(|e| format!("can't write {}: {e}", pub_file.display()))?;
    println!("Secret key: {}\n  Add its whole contents as the GitHub secret {KEY_ENV}, keep a backup, and never commit it.", secret.display());
    println!("Public key: {} (commit this)\n{pk}", pub_file.display());
    Ok(())
}

fn sign(file: &Path, version: &str) -> Result<(), String> {
    let text = std::env::var(KEY_ENV).map_err(|_| format!("{KEY_ENV} is not set"))?;
    let sk = SecretKeyBox::from_string(text.trim()).and_then(|b| b.into_unencrypted_secret_key()).map_err(|e| format!("{KEY_ENV} is not a usable key: {e}"))?;
    let pk_text = std::fs::read_to_string(workspace_root().join(PUBLIC_KEY_FILE)).map_err(|e| format!("can't read {PUBLIC_KEY_FILE}: {e}"))?;
    let pk = PublicKeyBox::from_string(&pk_text).and_then(|b| b.into_public_key()).map_err(|e| format!("{PUBLIC_KEY_FILE} is not a public key: {e}"))?;
    let data = std::fs::read(file).map_err(|e| format!("can't read {}: {e}", file.display()))?;
    let name = file.file_name().and_then(|n| n.to_str()).ok_or("bad file name")?;
    let trusted = format!("{name} {version}");
    // Passing the public key makes `sign` check that the secret key belongs to it: a
    // release signed with any other key would be refused by every installed copy.
    let sig = minisign::sign(Some(&pk), &sk, &data[..], Some(&trusted), Some("Seek release signature"))
        .map_err(|e| format!("signing failed (is {KEY_ENV} the key for {PUBLIC_KEY_FILE}?): {e}"))?;
    let mut out = file.as_os_str().to_os_string();
    out.push(".minisig");
    let sig = sig.to_string();
    // Check it the way installed copies will (update.rs), before anything is published.
    let check_pk = minisign_verify::PublicKey::decode(&pk_text).map_err(|e| format!("installed copies can't read {PUBLIC_KEY_FILE}: {e}"))?;
    let check_sig = minisign_verify::Signature::decode(&sig).map_err(|e| format!("installed copies can't read the signature: {e}"))?;
    check_pk.verify(&data, &check_sig, false).map_err(|e| format!("the signature does not verify: {e}"))?;
    if check_sig.trusted_comment() != trusted {
        return Err("the signed version does not match".into());
    }
    std::fs::write(&out, sig).map_err(|e| format!("can't write the signature: {e}"))?;
    println!("signed {} ({trusted})", file.display());
    Ok(())
}

fn workspace_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.canonicalize().unwrap_or(root)
}
