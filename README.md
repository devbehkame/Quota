# Quota

A small, fast Windows app that shows how much usage is left on your AI accounts, all in one window and in the system tray.

![Quota](docs/screenshot.png)

The taskbar widget, next to the clock:

![Taskbar widget](docs/widget.png)

| Account | What you see | How it connects |
| --- | --- | --- |
| **Claude plan** (Pro / Max) | 5-hour session and weekly limits, with reset times, plus any banked limit resets and when they expire, and the tokens you used this session and this week (input, output, cache, and this PC's share of each limit) from Claude Code's logs | Reads the sign-in from [Claude Code](https://claude.com/product/claude-code) on your PC. Nothing to paste. |
| **ChatGPT plan** (Plus / Pro) | Live 5-hour and weekly Codex limits, with reset times, plus any banked usage limit resets and when they expire, and the tokens you used this session and this week (and this PC's share of each limit) from Codex's logs | Reuses the ChatGPT sign-in from the [Codex CLI](https://developers.openai.com/codex/cli) on your PC. Nothing to paste. |
| **Anthropic API** | Spend this month, and what's left of your budget | Admin API key (`sk-ant-admin…`) |
| **OpenAI API** | Spend this month, and what's left of your budget | Admin API key (`sk-admin-…`) |
| **OpenRouter** | Credits left | API key (a management key shows the whole account) |
| **DeepSeek** | Prepaid balance | API key |
| **GitHub Copilot** | Premium requests left this month (plus chat and completions on Free), with the reset date | Reuses the GitHub sign-in from Copilot for JetBrains / Visual Studio / Vim or the [GitHub CLI](https://cli.github.com/) (`gh auth login`). You can also paste a token. |
| **Cursor** | Included plan usage this billing cycle (overall, Auto, named models) and on-demand spend, with the reset date | Reuses the [Cursor CLI](https://cursor.com/cli) sign-in (`cursor-agent login`), or a cursor.com session cookie you paste. The Cursor editor's own storage isn't read. |
| **Antigravity** | Quota left for each model group, with reset times, plus prompt credits | Reads the quota from [Antigravity](https://antigravity.google/) while it's running on your PC. Nothing to paste, and nothing leaves your computer. |

> **Why the ChatGPT and Claude plans work this way:** neither OpenAI nor Anthropic offers a public API for consumer plan limits. Quota calls the same usage endpoints their own command-line tools use (Claude Code's `/usage`, Codex's `/status`). These endpoints are undocumented, so either company could change them at any time.
>
> GitHub Copilot's quota endpoint is also internal. If it refuses your token (fine-grained tokens usually can't use it), Quota switches to GitHub's official billing API. That needs a fine-grained token with the **Plan (read)** account permission, and only reports requests *used*, so you also enter your monthly allowance (e.g. 300 for Pro).
>
> Antigravity has no web API for quotas. Quota asks the Antigravity app on your PC, the same way the app's own quota display does, so Antigravity has to be open. When it's closed, the card keeps the last values it saw and says so.
>
> For ChatGPT, if the live call isn't possible (for example Codex keeps its sign-in in the OS keyring instead of `~/.codex/auth.json`, or the sign-in has expired), Quota falls back to the limits Codex saved in its session logs after your last message, and says so on the card.

## Install

1. Download the latest installer, `Quota_x.y.z_x64-setup.exe`, from the repository's **Releases**. Before releases are set up, you can also get it from the newest green **Build** run in the **Actions** tab, as the `Quota-windows` artifact.
2. Run it. It installs just for you, so no admin rights are needed.
3. Click **Add account**. Anything found on your PC (Claude Code, Codex, Copilot, Antigravity) is offered in one click.

### Debian, Ubuntu and other Debian-based Linux

1. Download `Quota_x.y.z_amd64.deb` from the same release (or the `Quota-linux` artifact of a **Build** run).
2. Install it with `sudo apt install ./Quota_x.y.z_amd64.deb`, which also pulls in what it needs.
3. Start **Quota** from the app menu. It draws with the graphics card, so it needs a working Vulkan driver (`mesa-vulkan-drivers` covers most PCs).

On Linux, API keys are kept in your desktop keyring (GNOME Keyring or KWallet), "Start at login" adds an autostart entry, and the widget floats in the bottom-right corner (drag it anywhere). The app doesn't update itself on Linux: install each new .deb the same way. Built for Debian 12 / Ubuntu 22.04 and newer, 64-bit.

To see your plan limits:
- **Claude:** install Claude Code and run `claude` once to sign in. If the token expires, opening Claude Code renews it.
- **ChatGPT:** install Codex CLI and run `codex login` with your ChatGPT account. The card then updates live on every refresh. If the sign-in expires, running `codex` once renews it.
- **Copilot in VS Code:** VS Code keeps its GitHub sign-in in its own protected storage, which Quota deliberately doesn't read. In the Copilot account, click **Sign in with GitHub** once. This opens GitHub's official CLI sign-in; use the same GitHub account as VS Code. Copilot in JetBrains, Visual Studio or Vim is picked up automatically.
- **Antigravity:** the app or editor extension is read while it's open. With the Antigravity CLI (`agy`), Quota runs its own usage report (`agy -p /usage --output-format json`), at most every 5 minutes; just make sure you've signed in to `agy` once.

## Switch Claude Code and Codex profiles

Windows sign-in windows for Claude, Codex and GitHub try PowerShell 7 first, then Windows PowerShell. If neither can run, Quota opens Command Prompt automatically. Canceling a sign-in ends that attempt.

1. Add your usual **Claude plan** or **ChatGPT plan** account. Give it a name such as Personal.
2. Open the card's **… → Add profile** menu. Name the next account, for example Work. Choose **New profile & sign in** on Windows, or enter the full path to an existing trusted CLI config folder. New folders live under `~/.quota-profiles/`.
3. Complete the CLI's sign-in, click **Test connection**, then **Add account**. Each card continues to track its own folder.
4. Click **Switch** on the desired card. **CLI active** marks the selected folder for new sessions. Claude and Codex switch independently. A Claude access token override is only for monitoring and cannot switch the CLI.

On Windows, Switch updates the current user's `CLAUDE_CONFIG_DIR` or `CODEX_HOME`. Start the CLI in a fresh terminal from the Start menu. Already running terminals and editors can retain their old environment until fully restarted. Quota warns you if Explorer was too busy to pick up the change, or if a variable such as `ANTHROPIC_API_KEY` would override the selected Claude account. Selecting the standard `~/.claude` or `~/.codex` folder clears that user override. If you already use a custom location, add it as a card before switching so you can return to it.

Each folder has its own settings and history. Quota leaves the CLI's login files in place. Removing a card leaves its folder and the current selection unchanged. To return to the default, switch back to that card before removing a custom profile.

### Claude Code in VS Code on Windows

Select your Claude card and turn on **Settings → Sync Claude with VS Code**. Quota sets the `CLAUDE_CONFIG_DIR` entry in `claudeCode.environmentVariables` in the standard VS Code user settings file, `%APPDATA%\Code\User\settings.json`. It applies the current selection immediately and updates it on each Claude switch. Turning sync off removes this override.

The extension only accepts a full folder path here, so the standard `~/.claude` folder is written out too. With it set, Claude in VS Code keeps its setup and user-level MCP servers in `~/.claude/.claude.json`, while the CLI uses `~/.claude.json`. Add any MCP servers you use in both places.

Start a **new Claude chat** after switching. Existing chats may continue on the previous account. The card badge indicates the selected configuration. Check the account in the extension before sending a message. This integration targets local VS Code with the default settings profile. It does not configure Codex, WSL, Remote SSH or VS Code Insiders.

### Codex in VS Code on Windows

Click **VS Code** on a ChatGPT card to open a window for that account. This leaves your CLI selection and existing windows alone. To launch that window automatically when you click **Switch**, turn on **Settings → Open VS Code on Codex switch**.

The Codex extension reads `CODEX_HOME` from VS Code at startup. Quota starts local VS Code with that folder and a separate `--user-data-dir` for each Codex profile. Open your project in the new window. Editor settings and workspace history are separate. The installed extensions directory is shared. The first launch uses the card name in the window title. Existing windows, remote sessions and Codex Desktop keep their own state.

Use the standard Windows installation of VS Code with the OpenAI Codex extension installed in the default profile. If the standalone Codex CLI isn't on PATH, **New profile & sign in** can use the CLI bundled with this extension.

### Linux shell setup

Choose **New profile** and run the sign-in command shown in the form. To make Switch apply to subsequent CLI launches, add these functions once to `~/.bashrc` or `~/.zshrc` and open a new shell. They read a plain path from Quota on every launch.

```sh
claude() (
  file="$HOME/.quota-profiles/CLAUDE_CONFIG_DIR"
  if [ -f "$file" ]; then
    CLAUDE_CONFIG_DIR=$(cat "$file") || exit 1
    export CLAUDE_CONFIG_DIR
    # Empty means the default account, which needs the variable unset.
    [ -n "$CLAUDE_CONFIG_DIR" ] || unset CLAUDE_CONFIG_DIR
  fi
  command claude "$@"
)
codex() (
  file="$HOME/.quota-profiles/CODEX_HOME"
  if [ -f "$file" ]; then
    CODEX_HOME=$(cat "$file") || exit 1
    export CODEX_HOME
  fi
  command codex "$@"
)
```

## Automatic updates

Every push to the default branch builds a new version (`0.1.<build number>`), signs it and publishes it as a GitHub Release. The app checks every hour and updates itself silently: there's no prompt or installer window. If you're using the Quota window at that moment, it waits (up to an hour) until you're done, then installs and restarts. If it was in the tray, it restarts in the tray. Updates are always on; Settings → Updates shows the status and has a **Check now** button. An update is only installed if its signature matches the public key built into the app.

Quota used to be called UsageCheck. Updating from UsageCheck installs Quota and then silently removes the old UsageCheck copy; your accounts, keys, settings and "start with Windows" choice carry over.

One-time setup in the GitHub repository (**Settings → Secrets and variables → Actions**):

1. Add the secret **`TAURI_SIGNING_PRIVATE_KEY`** with the contents of the private key file.
2. Add the secret **`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`** with its password.
3. Make sure the app can download releases. The installed app downloads updates without logging in to GitHub, so the releases must be public. Choose one:
   - make this repository public, or
   - keep it private and publish releases to a separate **public** repository:
     1. Create it (for example `usagecheck-releases`) with a README so it isn't empty.
     2. Add a variable **`RELEASE_REPO`** = `devbehkame/usagecheck-releases`.
     3. Add a secret **`RELEASES_TOKEN`**: a fine-grained personal access token with **Contents: read and write** on that repository.

Until the signing secrets exist, builds still run and produce installers, but no release is published.

## Security

- **Keys live in Windows Credential Manager**, which encrypts them with DPAPI under your Windows account. They are never written to the app's config file.
- **Saved keys are never shown again.** You can replace a key, but the app doesn't read it back into the form. Only the code that calls a provider loads its key.
- **Your Claude, Codex and GitHub sign-ins are only read.** Quota never refreshes or rewrites them, so those tools keep working normally. Each is sent only to its own service (api.anthropic.com, chatgpt.com, api.github.com).
- **Antigravity stays on your PC.** Quota only talks to Antigravity's local server on `127.0.0.1`, using the per-session token Antigravity gives it on its command line. That local server uses a self-signed certificate, so certificate checks are off for that one loopback connection only. Nothing goes over the internet.
- **Network access is locked down:** HTTPS only, no redirects followed, strict timeouts, and each key goes only to its own provider's host. Requests follow your Windows proxy setting (so a VPN or proxy app that sets it works), and certificates trusted by Windows are accepted alongside the built-in list.
- **No web view:** the interface is native code, so there are no scripts or web pages in the app. Links open in your browser, and only for an allow-listed set of provider sites.
- **No telemetry, no analytics, no accounts.**

## Features

- Every account on one dashboard, coloured green, amber or red by how much is left.
- Reset countdowns ("Resets in 2h 18m"). Hover one for the exact time.
- Requests are paced so providers aren't hammered. Automatic checks never ask one account more than once a minute, a repeat **Refresh** click within 20 seconds reuses the last result, and if a provider says "too many requests", Quota keeps showing the last numbers and waits 5 minutes (doubling up to 30) before asking again.
- Auto-refresh (off, or every 1–60 min) runs in the background, so the tray and taskbar widget stay current even when the window is closed to the tray. There's also a refresh of anything older than a minute when you bring the window back. Ctrl+R / F5 refreshes now.
- **Taskbar widget:** your chosen accounts sit on the taskbar next to the clock, each as its icon plus how much is left (e.g. `C 65%  G 88%`), coloured green, amber or red. In Settings → Taskbar widget, add as many slots as you like (up to 8) and pick an account for each, showing either its tightest limit or a specific gauge. The same account can appear twice (e.g. Claude's weekly limit). It sits in free taskbar space next to the clock and moves aside so it never covers your app buttons; if the taskbar is full, it floats just above the clock. Click it to open Quota, or drag it anywhere; "Dock to clock" puts it back. It hides while a full-screen app or game is in front, follows the taskbar's light or dark colour, and can also be toggled from the tray menu.
- **Usage history:** the chart button at the top (or **Usage history** in a card's menu) opens a page with the last 7 or 30 days of an account: how much of each limit was used each day, and which days reached it. For Claude and ChatGPT plans it also shows which projects your tokens on this PC went to, from the Claude Code and Codex logs. The services don't report past limits, so Quota notes them at each refresh, in `history.json` next to its settings, from the first version with this page on.
- Drag any card to reorder the dashboard; the order is remembered.
- **Active profiles** in Settings → Taskbar widget follow the **Switch** button. Pick **Active Claude** or **Active Codex** to keep the same gauge as you switch, or pick a named account to keep it fixed. Existing slots follow automatically unless they compare different accounts from the same provider or use a manual token.
- **Hover card:** rest the pointer on a widget item to see that account's full card, with every limit, its reset time and notes, just like in the app.
- Each card shows which account it is signed in as (email or GitHub username) for Claude, ChatGPT, Copilot and Antigravity, read from the same sign-in Quota already uses.
- Tray icon: hover it to see each account's tightest limit; right-click it to refresh, toggle the taskbar widget, or quit.
- Starts with Windows in the background: just the tray icon and the taskbar widget, no window. Turn it off in Settings. If the startup entry goes missing, for example after running the setup again, Quota adds it back the next time it starts.
- Light, dark or system theme.
- A **Test connection** button before you save a key.

## Development

Requirements: Rust (stable), and on Windows the MSVC build tools. On Linux, also the packages listed as `LINUX_PACKAGES` in [build.yml](.github/workflows/build.yml).

```sh
cargo run                                        # run it
cargo test --workspace                           # tests
cargo clippy --workspace --all-targets           # lints
cargo build --release                            # target/release/Quota
```

To work on the interface without touching your own accounts, set `QUOTA_DEMO=1` before `cargo run`. It starts beside an installed Quota with made-up accounts. `app/src/demo.rs` lists the other options, such as opening a certain screen.

The installers (CI builds these on every push):

```sh
# Windows, with NSIS
makensis -DVERSION=0.1.0 -DEXE=%CD%\target\release\Quota.exe -DOUT=%CD%\Quota-setup.exe packaging/windows/installer.nsi
# Debian and Ubuntu
packaging/linux/deb.sh target/release/Quota 0.1.0 .
```

Layout:

```
crates/usage-core/   Provider clients and parsing (pure Rust, unit-tested, no UI)
crates/release/      What CI runs to version, sign and publish a build
app/src/             The app: commands, Credential Manager, tray, updates, config
app/src/ui/          The interface, with GPUI: main window, dialogs, taskbar widget
packaging/           Installers
vendor/              GPUI's Windows part, changed so an idle window costs nothing (see its QUOTA.md)
```

Adding a provider means one file in `crates/usage-core/src/providers/`, one enum variant, one entry in `app/src/ui/providers.rs` and its logo in `app/src/ui/assets.rs`.

## Why GPUI + Rust

- **Light and fast:** [GPUI](https://www.gpui.rs/) is the framework behind the Zed editor. It draws with the graphics card, in one process, without a browser engine.
- **Secure by construction:** one memory-safe program, with no web page in it.
- **Feels native:** tray, taskbar widget, start at sign-in and a single running copy.

## Credits

Provider logos come from [LobeHub Icons](https://github.com/lobehub/lobe-icons) (MIT). Claude, ChatGPT, OpenAI, Anthropic, GitHub Copilot, Antigravity, OpenRouter and DeepSeek are trademarks of their owners; their logos are used only to identify each service.
