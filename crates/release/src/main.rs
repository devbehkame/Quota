//! Steps of `.github/workflows/build.yml`:
//!
//! - `release version` gives this build its own version: major.minor from
//!   Cargo.toml, and the workflow's run number.
//! - `release manifest <folder>` signs the installer in that folder and writes
//!   `latest.json` beside it, which is what installed copies check for updates.

use std::env;
use std::error::Error;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use base64::prelude::{Engine, BASE64_STANDARD};
use minisign::SecretKeyBox;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const KEY: &str = "TAURI_SIGNING_PRIVATE_KEY";
const KEY_PASSWORD: &str = "TAURI_SIGNING_PRIVATE_KEY_PASSWORD";

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["version"] => version(),
        ["manifest", folder] => manifest(Path::new(folder)),
        _ => Err("usage: release version | release manifest <folder>".into()),
    }
}

fn set(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// Replaces the patch number of the first `version = "x.y.z"` line.
fn with_patch(manifest: &str, patch: &str) -> Option<(String, String)> {
    let start = manifest.find("\nversion = \"")? + "\nversion = \"".len();
    let end = start + manifest[start..].find('"')?;
    let mut parts = manifest[start..end].split('.');
    let version = format!("{}.{}.{patch}", parts.next()?, parts.next()?);
    Some((format!("{}{version}{}", &manifest[..start], &manifest[end..]), version))
}

fn version() -> Result<()> {
    let run = set("GITHUB_RUN_NUMBER").unwrap_or_else(|| "0".into());
    let manifest = fs::read_to_string("Cargo.toml")?;
    let (manifest, version) = with_patch(&manifest, &run).ok_or("no version in Cargo.toml")?;
    fs::write("Cargo.toml", manifest)?;
    // Without the key, installers are still built, but no release is published.
    let signing = set(KEY).is_some();
    if let Some(output) = set("GITHUB_OUTPUT") {
        let mut output = fs::OpenOptions::new().append(true).create(true).open(output)?;
        writeln!(output, "version={version}\nsigning={signing}")?;
    }
    println!("version {version}, signing {}", if signing { "on" } else { "off" });
    Ok(())
}

/// Signs `data` with a key made by `tauri signer generate`, the one installed
/// copies trust. The result is what their updater expects: minisign's text, in base64.
fn sign(data: &[u8], key: &str, password: &str, file: &str) -> Result<String> {
    let key = String::from_utf8(BASE64_STANDARD.decode(key.trim())?)?;
    let key = SecretKeyBox::from_string(&key)?.into_secret_key(Some(password.to_string()))?;
    let trusted = format!("timestamp:{}\tfile:{file}", chrono::Utc::now().timestamp());
    let signature = minisign::sign(None, &key, Cursor::new(data), Some(&trusted), Some("Quota release"))?;
    Ok(BASE64_STANDARD.encode(signature.into_string()))
}

fn find_installer(folder: &Path) -> Result<PathBuf> {
    let files = fs::read_dir(folder)?.filter_map(|f| Some(f.ok()?.path()));
    let mut found = files.filter(|p| p.to_string_lossy().ends_with("-setup.exe"));
    match (found.next(), found.next()) {
        (Some(installer), None) => Ok(installer),
        (None, _) => Err(format!("no installer in {}", folder.display()).into()),
        _ => Err(format!("more than one installer in {}", folder.display()).into()),
    }
}

fn manifest(folder: &Path) -> Result<()> {
    let need = |name: &str| set(name).ok_or(format!("{name} isn't set"));
    let version = need("VERSION")?;
    let repo = need("RELEASE_REPO")?;
    let installer = find_installer(folder)?;
    let file = installer.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let password = env::var(KEY_PASSWORD).unwrap_or_default();
    let signature = sign(&fs::read(&installer)?, &need(KEY)?, &password, &file)?;
    let url = format!("https://github.com/{repo}/releases/download/v{version}/{file}");
    let entry = serde_json::json!({ "signature": signature, "url": url });
    let manifest = serde_json::json!({
        "version": version,
        "notes": set("NOTES").unwrap_or_default().lines().next(),
        "pub_date": chrono::Utc::now().to_rfc3339(),
        // Copies older than this tool look for either name.
        "platforms": { "windows-x86_64": entry, "windows-x86_64-nsis": entry },
    });
    fs::write(folder.join("latest.json"), serde_json::to_string_pretty(&manifest)?)?;
    println!("latest.json -> {url}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_patch_number_changes() {
        let toml = "[workspace]\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        let (changed, version) = with_patch(toml, "57").unwrap();
        assert_eq!(version, "0.1.57");
        assert_eq!(changed, toml.replace("0.1.0", "0.1.57"));
        assert!(with_patch("[workspace]\n", "57").is_none());
    }

    #[test]
    fn signatures_are_what_the_updater_verifies() {
        let pair = minisign::KeyPair::generate_encrypted_keypair(Some("password".into())).unwrap();
        let key = BASE64_STANDARD.encode(pair.sk.to_box(None).unwrap().into_string());
        let signature = sign(b"an installer", &key, "password", "setup.exe").unwrap();
        let text = String::from_utf8(BASE64_STANDARD.decode(signature).unwrap()).unwrap();

        let public = minisign_verify::PublicKey::decode(&pair.pk.to_box().unwrap().into_string()).unwrap();
        let signature = minisign_verify::Signature::decode(&text).unwrap();
        assert!(public.verify(b"an installer", &signature, false).is_ok());
        assert!(public.verify(b"tampered", &signature, false).is_err());
        assert!(sign(b"an installer", &key, "wrong", "setup.exe").is_err());
    }
}
