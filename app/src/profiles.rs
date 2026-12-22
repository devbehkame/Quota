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

pub fn path_string(dir: &Path) -> Result<String, String> {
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
        self.selected().is_some_and(|p| same_folder(&p, path))
    }

    /// The folder new sessions use.
    #[cfg(windows)]
    fn selected(&self) -> Option<String> {
        use crate::registry;
        registry::get_string("Environment", self.var)
            .or_else(|| registry::machine_variable(self.var))
            .or_else(|| self.default_path().ok())
    }

    #[cfg(not(windows))]
    fn selected(&self) -> Option<String> {
        match self.selection_file().ok().and_then(|p| std::fs::read_to_string(p).ok()) {
            Some(p) if p.is_empty() => self.default_path().ok(),
            Some(p) => Some(p),
            None => self.inherited().ok(),
        }
    }

    /// What to set the CLI's variable to for this folder. Naming Claude's default
    /// folder isn't the same as leaving the variable unset: Claude would then look
    /// for ~/.claude.json (its setup and MCP servers) inside the folder. It treats
    /// an empty value as unset. (Its VS Code extension doesn't: see `vscode::Change`.)
    #[cfg(any(test, not(windows)))]
    pub fn value(&self, dir: &Path) -> Result<String, String> {
        let path = path_string(dir)?;
        let unset = self.program == "claude" && same_folder(&path, &self.default_path()?);
        Ok(if unset { String::new() } else { path })
    }

    /// Selects the folder for new sessions. `false` means Explorer, which starts new
    /// terminals, hasn't noticed yet, so they'd still get the previous folder.
    #[cfg(windows)]
    pub fn activate(&self, dir: &Path) -> Result<bool, String> {
        use crate::registry;
        let path = path_string(dir)?;
        // Unset the override for the native default, so Claude keeps using
        // ~/.claude.json outside the folder, unless that
        // would uncover one set for the whole PC.
        let default = same_folder(&path, &self.default_path()?);
        let ok = if default && registry::machine_variable(self.var).is_none() {
            registry::delete_value("Environment", self.var)
        } else {
            registry::set_string("Environment", self.var, &path)
        };
        if !ok {
            return Err(format!("Windows couldn't update {} for your user.", self.var));
        }
        Ok(notify::environment_changed())
    }

    /// A key or token in Windows' environment variables that Claude prefers to the profile's sign-in.
    #[cfg(windows)]
    pub fn overridden_by(&self) -> Option<&'static str> {
        ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"]
            .into_iter()
            .find(|name| self.program == "claude" && crate::registry::variable_exists(name))
    }

    #[cfg(not(windows))]
    fn selection_file(&self) -> Result<PathBuf, String> {
        Ok(home()?.join(".quota-profiles").join(self.var))
    }

    // Shell functions read the selected path as data on each launch (see README).
    #[cfg(not(windows))]
    pub fn activate(&self, dir: &Path) -> Result<bool, String> {
        let value = self.value(dir)?;
        let file = self.selection_file()?;
        let tmp = file.with_extension(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(file.parent().unwrap())
            .and_then(|_| std::fs::write(&tmp, value))
            .and_then(|_| std::fs::rename(&tmp, file))
            .map(|_| true)
            .map_err(|e| format!("Could not switch profiles: {e}"))
    }
}

/// Tells running programs that the user's environment variables changed.
#[cfg(windows)]
mod notify {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetShellWindow, SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, SMTO_NORMAL, WM_SETTINGCHANGE,
    };

    /// Windows drops the message if the window doesn't take it in time.
    pub fn send(window: HWND, flags: u32, timeout_ms: u32) -> bool {
        let section: Vec<u16> = "Environment".encode_utf16().chain(Some(0)).collect();
        // SAFETY: section is a NUL-terminated UTF-16 string live through the call.
        unsafe {
            SendMessageTimeoutW(
                window,
                WM_SETTINGCHANGE,
                0,
                section.as_ptr() as isize,
                flags,
                timeout_ms,
                std::ptr::null_mut(),
            ) != 0
        }
    }

    /// Terminals opened from the Start menu or taskbar get Explorer's copy of the
    /// variables, which it renews when its desktop window gets this message. So wait
    /// for that one, and tell everyone else in the background.
    pub fn environment_changed() -> bool {
        // SAFETY: a plain query; null when no shell is running.
        let shell = || unsafe { GetShellWindow() };
        let told = shell().is_null() || send(shell(), SMTO_NORMAL, 5_000);
        std::thread::spawn(move || {
            if !told {
                send(shell(), SMTO_NORMAL, 60_000);
            }
            send(HWND_BROADCAST, SMTO_ABORTIFHUNG, 250);
        });
        told
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::{Duration, Instant};
        use std::ptr::null_mut;
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, PeekMessageW, PM_REMOVE};

        /// A window whose thread does nothing for `busy`, then answers messages for a while.
        fn busy_window(busy: Duration) -> (HWND, std::thread::JoinHandle<()>) {
            let (tx, rx) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
                let null = std::ptr::null_mut();
                // SAFETY: a hidden window of a system class, used and destroyed with this thread.
                let window = unsafe {
                    CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 1, 1, null, null, null, null_mut())
                };
                tx.send(window as isize).unwrap();
                std::thread::sleep(busy);
                let start = Instant::now();
                while start.elapsed() < Duration::from_millis(500) {
                    // SAFETY: MSG is plain data that the call fills in.
                    unsafe { PeekMessageW(&mut std::mem::zeroed(), null, 0, 0, PM_REMOVE) };
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            (rx.recv().unwrap() as HWND, thread)
        }

        #[test]
        fn a_busy_window_needs_a_long_wait_to_hear_about_the_switch() {
            let (window, thread) = busy_window(Duration::from_millis(800));
            assert!(!window.is_null());
            assert!(!send(window, SMTO_ABORTIFHUNG, 250), "the old wait gives up");
            assert!(send(window, SMTO_NORMAL, 5_000), "the new one gets through");
            thread.join().unwrap();
        }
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
    fn only_claudes_default_folder_leaves_the_variable_empty() {
        let claude = cli(ClaudePlan).unwrap();
        let codex = cli(CodexPlan).unwrap();
        let home = home().unwrap();
        assert_eq!(claude.value(&home.join(".claude")).unwrap(), "");
        let work = home.join("work");
        assert_eq!(claude.value(&work).unwrap(), work.to_str().unwrap());
        let default = home.join(".codex");
        assert_eq!(codex.value(&default).unwrap(), default.to_str().unwrap());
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
