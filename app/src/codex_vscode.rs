//! Each Codex extension host reads CODEX_HOME at launch. Keep VS Code's
//! instance identity separate per folder so a running host can't take over.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};
use usage_core::{Account, ProviderKind};

use crate::profiles;

#[cfg(target_arch = "aarch64")]
const PLATFORM: (&str, &str) = ("win32-arm64", "windows-aarch64");
#[cfg(not(target_arch = "aarch64"))]
const PLATFORM: (&str, &str) = ("win32-x64", "windows-x86_64");

/// Use only the installed OpenAI extension listed by VS Code, not arbitrary
/// executable paths from the manifest or old copies left after an update.
pub fn bundled_cli(extensions: &Path) -> Option<PathBuf> {
    let index: serde_json::Value = serde_json::from_slice(&fs::read(extensions.join("extensions.json")).ok()?).ok()?;
    index.as_array()?.iter().find_map(|entry| {
        if entry["identifier"]["id"] != "openai.chatgpt" {
            return None;
        }
        let version = entry["version"].as_str()?;
        if !version.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
            return None;
        }
        let name = format!("openai.chatgpt-{version}-{}", PLATFORM.0);
        if entry["relativeLocation"].as_str()? != name {
            return None;
        }
        let exe = extensions.join(name).join("bin").join(PLATFORM.1).join("codex.exe");
        exe.is_file().then_some(exe)
    })
}

fn code_executable() -> Result<PathBuf, String> {
    [
        ("LOCALAPPDATA", "Programs/Microsoft VS Code/Code.exe"),
        ("ProgramFiles", "Microsoft VS Code/Code.exe"),
        ("ProgramFiles(x86)", "Microsoft VS Code/Code.exe"),
    ]
    .into_iter()
    .filter_map(|(key, suffix)| Some(PathBuf::from(std::env::var_os(key)?).join(suffix)))
    .find(|p| p.is_file())
    .ok_or_else(|| "Install VS Code for Windows in its standard location first.".into())
}

fn user_data(local: &Path, folder: &Path) -> PathBuf {
    // Editing a card to point at another profile must never reuse the running
    // editor for the old folder. Labels are not unique and can be renamed.
    let hash = Sha256::digest(folder.as_os_str().as_encoded_bytes());
    local.join("codex-vscode").join(format!("{hash:x}"))
}

fn initialize(data: &Path, label: &str) -> Result<(), String> {
    let user = data.join("User");
    fs::create_dir_all(&user).map_err(|e| format!("Cannot create VS Code profile: {e}"))?;
    let mut file = match fs::File::create_new(user.join("settings.json")) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(e) => return Err(format!("Cannot create VS Code settings: {e}")),
    };
    let initial = serde_json::json!({
        "chatgpt.openOnStartup": true,
        "window.title": format!("Codex · {} — {}", label.replace('$', ""), "${activeEditorShort}${separator}${rootName}"),
    });
    file.write_all(initial.to_string().as_bytes())
        .map_err(|e| format!("Cannot initialize VS Code settings: {e}"))
}

fn editor(code: &Path, extensions: &Path, data: &Path, folder: &Path) -> Command {
    let mut cmd = Command::new(code);
    cmd.arg("--user-data-dir")
        .arg(data)
        .arg("--extensions-dir")
        .arg(extensions)
        .env("CODEX_HOME", folder)
        .env_remove("VSCODE_IPC_HOOK_CLI")
        .env_remove("VSCODE_PORTABLE")
        .env_remove("ELECTRON_RUN_AS_NODE");
    cmd
}

pub fn open(mut account: Account, local: &Path) -> Result<(), String> {
    if account.kind != ProviderKind::CodexPlan {
        return Err("Choose a Codex account.".into());
    }
    let code = code_executable()?;
    let extensions = std::env::home_dir()
        .ok_or("Missing home directory.")?
        .join(".vscode/extensions");
    if bundled_cli(&extensions).is_none() {
        return Err("Install the OpenAI Codex extension in the default VS Code profile first.".into());
    }
    if account.data_path.is_none() {
        account.data_path = Some(
            profiles::cli(account.kind)
                .ok_or("Choose a Codex account.")?
                .inherited()?,
        );
    }
    let (_, folder) = profiles::target(&account)?;
    let data = user_data(local, &folder);
    initialize(&data, &account.label)?;
    editor(&code, &extensions, &data, &folder)
        .spawn()
        .map_err(|e| format!("Could not launch VS Code: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn different_folders_do_not_reuse_the_same_running_instance() {
        let local = Path::new(r"C:\Local");
        let home = Path::new(r"C:\Users\Test & Co\.codex");
        let work = Path::new(r"C:\Users\Test & Co\work");
        let data = user_data(local, home);
        assert_eq!(data, user_data(local, home));
        assert_ne!(data, user_data(local, work));
        let exe = Path::new(r"C:\Program Files\VS Code\Code.exe");
        let extensions = Path::new(r"C:\Users\Test & Co\.vscode\extensions");
        let cmd = editor(exe, extensions, &data, home);
        assert_eq!(cmd.get_program(), exe);
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("--user-data-dir"),
                data.as_os_str(),
                std::ffi::OsStr::new("--extensions-dir"),
                extensions.as_os_str()
            ]
        );
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == "CODEX_HOME" && v == Some(home.as_os_str())));
        assert!(cmd.get_envs().any(|(k, v)| k == "VSCODE_IPC_HOOK_CLI" && v.is_none()));
    }

    #[test]
    fn preserves_editor_settings_on_reopen() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        initialize(&dir, "Personal").unwrap();
        let file = dir.join("User/settings.json");
        let settings: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(settings["chatgpt.openOnStartup"], true);
        fs::write(&file, "{}").unwrap();
        initialize(&dir, "New name").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "{}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_selects_the_registered_extension_binary() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let name = format!("openai.chatgpt-1.2.3-{}", PLATFORM.0);
        let bin = dir.join(&name).join("bin").join(PLATFORM.1);
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("codex.exe"), []).unwrap();
        let manifest = dir.join("extensions.json");
        let mut index =
            serde_json::json!([{"identifier":{"id":"openai.chatgpt"},"version":"1.2.3","relativeLocation":name}]);
        fs::write(&manifest, index.to_string()).unwrap();
        assert_eq!(bundled_cli(&dir).unwrap(), bin.join("codex.exe"));
        index[0]["relativeLocation"] = "../other".into();
        fs::write(&manifest, index.to_string()).unwrap();
        assert!(bundled_cli(&dir).is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
