//! Interactive Windows sign-ins. Only try a different shell before login starts.
use std::future::Future;
use std::io;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
const CMD: &str = "cmd.exe";

/// An execution alias can start successfully without ever running PowerShell.
/// Check for a distinctive result without launching a login or showing a window.
async fn powershell_available(shell: &str) -> bool {
    let mut probe = tokio::process::Command::new(shell);
    probe
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "exit 42"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    matches!(
        tokio::time::timeout(Duration::from_secs(3), probe.status()).await,
        Ok(Ok(status)) if status.code() == Some(42)
    )
}

async fn try_shells<F: Future<Output = bool>>(
    available: impl Fn(&'static str) -> F,
    mut start: impl FnMut(&'static str) -> io::Result<()>,
) -> io::Result<()> {
    for shell in ["pwsh.exe", "powershell.exe"] {
        if available(shell).await && start(shell).is_ok() {
            return Ok(());
        }
    }
    start(CMD)
}

pub async fn launch(build: impl Fn(&str) -> Command) -> Result<(), String> {
    try_shells(powershell_available, |shell| {
        build(shell).creation_flags(CREATE_NEW_CONSOLE).spawn().map(drop)
    })
    .await
    .map_err(|e| format!("Could not open a sign-in window with PowerShell or Command Prompt: {e}"))
}

/// Only fixed CLI names and arguments from the app belong here. Pass profile
/// paths separately via the working directory and environment.
pub fn command(shell: &str, program: &'static str, args: &'static str) -> Command {
    let mut command = Command::new(shell);
    if shell == CMD {
        command
            .args(["/d", "/c", program])
            .args(args.split_whitespace())
            .args(["||", "pause"]);
    } else {
        // Choose the native command or npm .cmd shim even when a .ps1 is blocked.
        command.args(["-NoLogo", "-NoProfile", "-Command"]).arg(format!(
            "try {{ & (Get-Command {program} -CommandType Application -TotalCount 1 -ErrorAction Stop).Source {args}; \
             if ($?) {{ exit 0 }} }} catch {{ Write-Host $_ }}; \
             Read-Host 'Sign-in failed. Press Enter to close'; exit 1"
        ));
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;

    #[test]
    fn first_working_powershell_wins() {
        for (available, expected) in [
            ("pwsh.exe", "pwsh.exe"),
            ("powershell.exe", "powershell.exe"),
            ("neither", CMD),
        ] {
            let mut started = Vec::new();
            futures::executor::block_on(try_shells(
                |shell| ready(shell == available),
                |shell| {
                    started.push(shell);
                    Ok(())
                },
            ))
            .unwrap();
            assert_eq!(started, [expected]);
        }
    }

    #[test]
    fn denied_launch_tries_next_shell_and_reports_cmd_failure() {
        let mut attempts = Vec::new();
        let error = futures::executor::block_on(try_shells(
            |_| ready(true),
            |shell| {
                attempts.push(shell);
                Err(io::Error::from(if shell == CMD {
                    io::ErrorKind::NotFound
                } else {
                    io::ErrorKind::PermissionDenied
                }))
            },
        ))
        .unwrap_err();
        assert_eq!(attempts, ["pwsh.exe", "powershell.exe", CMD]);
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn unavailable_executables_fail_the_check() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            assert!(!powershell_available("quota-nonexistent-powershell.exe").await);
            assert!(!powershell_available("where.exe").await);
        });
    }
}
