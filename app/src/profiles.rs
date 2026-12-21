//! Switch the CLI's config directory. Credentials stay in each CLI's own store.
use std::path::{Path, PathBuf};

use usage_core::{Account, ProviderKind};

pub struct Cli {
    var: &'static str,
    default: &'static str,
    program: &'static str,
    login_args: &'static str,
}

pub fn cli(kind: ProviderKind) -> Option<Cli> {
    match kind {
        ProviderKind::ClaudePlan => Some(Cli {
            var: "CLAUDE_CONFIG_DIR",
            default: ".claude",
            program: "claude",
            login_args: "auth login",
        }),
        ProviderKind::CodexPlan => Some(Cli {
            var: "CODEX_HOME",
            default: ".codex",
            program: "codex",
            login_args: "login",
        }),
        _ => None,
    }
}

fn home() -> Result<PathBuf, String> {
    std::env::home_dir().ok_or_else(|| "Could not locate your home folder.".into())
}

pub fn same_folder(a: &str, b: &str) -> bool {
    Path::new(a) == Path::new(b)
        || (cfg!(windows) && Path::new(&a.to_ascii_lowercase()) == Path::new(&b.to_ascii_lowercase()))
}

fn path_string(dir: &Path) -> Result<String, String> {
    let path = dir.to_str().ok_or("The profile path must be valid Unicode.")?;
    if !dir.is_absolute() || path.len() > 1024 || path.chars().any(char::is_control) {
        return Err("Choose a full profile folder path without control characters.".into());
    }
    #[cfg(windows)]
    if !matches!(dir.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return Err("Choose a profile on a local drive.".into());
    }
    Ok(path.to_owned())
}

impl Cli {
    /// Resolve old cards exactly as usage-core does, before changing any defaults.
    pub fn inherited(&self) -> Result<String, String> {
        let dir = std::env::var_os(self.var)
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .unwrap_or(home()?.join(self.default));
        path_string(&dir)
    }

    pub fn default_path(&self) -> Result<String, String> {
        path_string(&home()?.join(self.default))
    }

    pub fn active(&self, path: &str) -> bool {
        #[cfg(windows)]
        let current = crate::registry::get_string("Environment", self.var);
        #[cfg(not(windows))]
        let current = self.selection_file().ok().and_then(|p| std::fs::read_to_string(p).ok());
        let fallback = if cfg!(windows) {
            self.default_path()
        } else {
            self.inherited()
        };
        current
            .or_else(|| fallback.ok())
            .is_some_and(|p| same_folder(&p, path))
    }

    #[cfg(windows)]
    pub fn activate(&self, dir: &Path) -> Result<(), String> {
        use crate::registry;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
        };
        let path = path_string(dir)?;
        // Unset the override for the native default. In particular, Claude's
        // default global metadata may live in ~/.claude.json outside the folder.
        let ok = if same_folder(&path, &self.default_path()?) {
            registry::delete_value("Environment", self.var)
        } else {
            registry::set_string("Environment", self.var, &path)
        };
        if !ok {
            return Err(format!("Windows couldn't update {} for your user.", self.var));
        }
        // Explorer uses this notification to refresh the environment of new processes.
        let section: Vec<u16> = "Environment".encode_utf16().chain(Some(0)).collect();
        // SAFETY: section is a NUL-terminated UTF-16 string live through the call.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                section.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                250,
                std::ptr::null_mut(),
            );
        }
        Ok(())
    }

    #[cfg(not(windows))]
    fn selection_file(&self) -> Result<PathBuf, String> {
        Ok(home()?.join(".quota-profiles").join(self.var))
    }

    // Shell functions read the selected path as data on each launch (see README).
    #[cfg(not(windows))]
    pub fn activate(&self, dir: &Path) -> Result<(), String> {
        let path = path_string(dir)?;
        let file = self.selection_file()?;
        let tmp = file.with_extension(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(file.parent().unwrap())
            .and_then(|_| std::fs::write(&tmp, path))
            .and_then(|_| std::fs::rename(&tmp, file))
            .map_err(|e| format!("Could not switch profiles: {e}"))
    }
}

/// Pin legacy implicit paths so a switch cannot redirect another card after restart.
pub fn pin(accounts: &mut [Account], kind: ProviderKind, inherited: &str) {
    for a in accounts.iter_mut().filter(|a| a.kind == kind && a.data_path.is_none()) {
        a.data_path = Some(inherited.to_owned());
    }
}

pub fn target(account: &Account) -> Result<(Cli, PathBuf), String> {
    let cli = cli(account.kind).ok_or("This account doesn't support CLI profiles.")?;
    let dir = PathBuf::from(account.data_path.as_deref().ok_or("Choose a profile folder first.")?);
    path_string(&dir)?;
    if !dir.is_dir() {
        return Err("Profile folder not found. Edit this account to choose its folder.".into());
    }
    let signed_in = match account.kind {
        ProviderKind::ClaudePlan => dir.join(".credentials.json").is_file(),
        ProviderKind::CodexPlan => dir.join("auth.json").is_file() || dir.join("sessions").is_dir(),
        _ => false,
    };
    if !signed_in {
        return Err(format!("No sign-in found. Run {} {} for this profile first.", cli.program, cli.login_args));
    }
    Ok((cli, dir))
}

#[cfg(windows)]
fn login_command(shell: &str, cli: &Cli, dir: &Path, home: &Path) -> std::process::Command {
    let mut command = crate::windows_login::command(shell, cli.program, cli.login_args);
    command.current_dir(dir).env(cli.var, dir);

    // Quota can be running in the tray when Claude's installer updates PATH.
    let bin = home.join(".local").join("bin");
    if cli.program == "claude" && bin.join("claude.exe").is_file() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(path) = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))) {
            command.env("PATH", path);
        }
    }

    // The tray app may not inherit VS Code's additions to PATH. Prefer a
    // standalone CLI when available, with the installed extension as fallback.
    if cli.program == "codex" {
        if let Some(exe) = crate::codex_vscode::bundled_cli(&home.join(".vscode/extensions")) {
            let path = std::env::var_os("PATH").unwrap_or_default();
            if let Ok(path) = std::env::join_paths(std::env::split_paths(&path).chain(exe.parent().map(Path::to_owned))) {
                command.env("PATH", path);
            }
        }
    }

    command
}

/// Only start a fixed login command, scoped to a fresh, app-generated folder.
pub async fn new_profile(kind: ProviderKind) -> Result<String, String> {
    let cli = cli(kind).ok_or("This account doesn't support CLI profiles.")?;
    let home = home()?;
    let root = home.join(".quota-profiles");
    let dir = root.join(format!("{}-{}", &cli.default[1..], uuid::Uuid::new_v4().simple()));
    let path = path_string(&dir)?;
    let builder = &mut std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    std::fs::create_dir_all(root)
        .and_then(|_| builder.create(&dir))
        .map_err(|e| format!("Could not create the profile folder: {e}"))?;
    #[cfg(windows)]
    crate::windows_login::launch(|shell| login_command(shell, &cli, &dir, &home)).await?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ProviderKind::{ClaudePlan, CodexPlan, Copilot};

    #[cfg(windows)]
    #[test]
    fn profile_login_finds_native_claude_even_with_a_stale_path() {
        let home = std::env::temp_dir().join(format!("quota home {}", uuid::Uuid::new_v4()));
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude.exe"), []).unwrap();
        let command = login_command("pwsh.exe", &cli(ClaudePlan).unwrap(), &home, &home);
        let path = command.get_envs().find(|(key, _)| *key == "PATH").unwrap().1.unwrap();
        assert_eq!(std::env::split_paths(path).next(), Some(bin));
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn login_uses_npm_shims_and_keeps_profile_paths_out_of_the_script() {
        let dir = std::env::temp_dir().join(format!("quota's test & {}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        // PowerShell expands 8.3 names (CI's temp is C:\Users\RUNNER~1\...) in
        // the child's working directory, so compare against the long form.
        let long = std::fs::canonicalize(&dir).unwrap();
        let dir = PathBuf::from(long.to_str().unwrap().strip_prefix(r"\\?\").unwrap());
        let cli = cli(CodexPlan).unwrap();
        std::fs::write(dir.join("codex.ps1"), "throw 'wrong shim'").unwrap();
        std::fs::write(dir.join("codex.cmd"), "@if \"%CODEX_HOME%\"==\"%CD%\" echo %*\r\n").unwrap();
        let other = dir.join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("codex.cmd"), "@echo wrong CLI\r\n").unwrap();
        let path = std::env::join_paths([&dir, &other]).unwrap();
        for shell in ["powershell.exe", "cmd.exe"] {
            let output = login_command(shell, &cli, &dir, &dir)
                .env("PATH", &path)
                .output()
                .unwrap();
            assert!(output.status.success(), "{shell}: {output:?}");
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "login");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn card(kind: ProviderKind, folder: Option<&str>) -> Account {
        Account {
            id: uuid::Uuid::new_v4().to_string(),
            kind,
            label: "Test".into(),
            data_path: folder.map(str::to_owned),
            monthly_budget: None,
        }
    }

    #[test]
    fn folder_comparison_respects_the_platform() {
        assert!(same_folder("home/work/", "home/work"));
        assert!(!same_folder("home/work", "home/personal"));
        assert_eq!(same_folder("home/Work", "home/work"), cfg!(windows));
    }

    #[test]
    fn pins_only_implicit_paths_of_the_switched_provider() {
        let mut accounts = vec![
            card(ClaudePlan, None),
            card(ClaudePlan, Some("work")),
            card(CodexPlan, None),
        ];
        pin(&mut accounts, ClaudePlan, "original");
        pin(&mut accounts, ClaudePlan, "changed");
        assert_eq!(accounts[0].data_path.as_deref(), Some("original"));
        assert_eq!(accounts[1].data_path.as_deref(), Some("work"));
        assert!(accounts[2].data_path.is_none());
    }

    #[test]
    fn validates_profile_before_switching_and_never_writes_sign_ins() {
        let dir = std::env::temp_dir().join(format!("quota profiles {}", uuid::Uuid::new_v4()));
        let claude = card(ClaudePlan, dir.to_str());
        let codex = card(CodexPlan, dir.to_str());
        assert!(target(&claude).is_err());
        std::fs::create_dir(&dir).unwrap();
        assert!(target(&claude).is_err());
        std::fs::write(dir.join(".credentials.json"), "{}").unwrap();
        assert_eq!(target(&claude).unwrap().0.var, "CLAUDE_CONFIG_DIR");
        assert!(target(&codex).is_err());
        std::fs::write(dir.join("auth.json"), "{}").unwrap();
        assert_eq!(target(&codex).unwrap().0.var, "CODEX_HOME");
        assert!(target(&card(Copilot, dir.to_str())).is_err());
        assert!(target(&card(ClaudePlan, Some("../work"))).is_err());
        assert_eq!(std::fs::read_to_string(dir.join(".credentials.json")).unwrap(), "{}");
        assert_eq!(std::fs::read_to_string(dir.join("auth.json")).unwrap(), "{}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
