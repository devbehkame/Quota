//! What each kind of account is called and needs, for the cards and the forms.

use usage_core::ProviderKind;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Secret {
    /// A key must be pasted.
    Required,
    /// An advanced override.
    Optional,
    None,
}

/// An optional monthly limit the user can enter (USD budget, or a request allowance).
pub struct Budget {
    pub label: &'static str,
    pub hint: &'static str,
    pub prefix: Option<&'static str>,
    pub placeholder: &'static str,
}

pub struct Provider {
    pub kind: ProviderKind,
    pub name: &'static str,
    pub tagline: &'static str,
    pub color: u32,
    pub secret: Secret,
    pub secret_label: &'static str,
    pub secret_placeholder: &'static str,
    pub budget: Option<Budget>,
    /// The folder field's label and placeholder.
    pub folder: Option<(&'static str, &'static str)>,
    pub help: &'static str,
    /// Link text and address.
    pub link: (&'static str, &'static str),
}

pub fn provider(kind: ProviderKind) -> &'static Provider {
    PROVIDERS.iter().find(|p| p.kind == kind).unwrap_or(&PROVIDERS[0])
}

pub static PROVIDERS: [Provider; 9] = [
    Provider {
        kind: ProviderKind::ClaudePlan,
        name: "Claude plan",
        tagline: "Pro / Max · session and weekly limits",
        color: 0xd97757,
        secret: Secret::Optional,
        secret_label: "Access token override",
        secret_placeholder: "Leave empty to use Claude Code's sign-in",
        budget: None,
        folder: Some(("Claude config folder", "Default: ~/.claude")),
        help: "Uses the sign-in from Claude Code on this PC. Install Claude Code and run `claude` once. The token is only read, never changed, and is sent only to Anthropic.",
        link: ("Get Claude Code", "https://claude.com/product/claude-code"),
    },
    Provider {
        kind: ProviderKind::CodexPlan,
        name: "ChatGPT plan",
        tagline: "Plus / Pro · live Codex limits",
        color: 0x10a37f,
        secret: Secret::None,
        secret_label: "API key",
        secret_placeholder: "",
        budget: None,
        folder: Some(("Codex folder", "Default: ~/.codex")),
        help: "Uses the ChatGPT sign-in from the Codex CLI on this PC (run `codex login` once) to read live limits, the same ones Codex shows in /status. The sign-in is only read, never changed, and is sent only to chatgpt.com.",
        link: ("Get Codex CLI", "https://developers.openai.com/codex/cli"),
    },
    Provider {
        kind: ProviderKind::AnthropicApi,
        name: "Anthropic API",
        tagline: "Monthly spend · Admin key",
        color: 0xc96442,
        secret: Secret::Required,
        secret_label: "Admin API key",
        secret_placeholder: "sk-ant-admin01-…",
        budget: Some(Budget {
            label: "Monthly budget (USD)",
            hint: "Optional. Used to show how much is left this month.",
            prefix: Some("$"),
            placeholder: "e.g. 100",
        }),
        folder: None,
        help: "Needs an Admin key (not a normal API key) to read your organization's cost report.",
        link: ("Create an Admin key", "https://platform.claude.com/settings/admin-keys"),
    },
    Provider {
        kind: ProviderKind::OpenaiApi,
        name: "OpenAI API",
        tagline: "Monthly spend · Admin key",
        color: 0x1f2328,
        secret: Secret::Required,
        secret_label: "Admin API key",
        secret_placeholder: "sk-admin-…",
        budget: Some(Budget {
            label: "Monthly budget (USD)",
            hint: "Optional. Used to show how much is left this month.",
            prefix: Some("$"),
            placeholder: "e.g. 100",
        }),
        folder: None,
        help: "Needs an organization Admin key to read the Costs API.",
        link: ("Create an Admin key", "https://platform.openai.com/settings/organization/admin-keys"),
    },
    Provider {
        kind: ProviderKind::Openrouter,
        name: "OpenRouter",
        tagline: "Credit balance",
        color: 0x8b5cf6,
        secret: Secret::Required,
        secret_label: "API key",
        secret_placeholder: "sk-or-v1-…",
        budget: None,
        folder: None,
        help: "A management key shows your whole account balance. A regular key shows that key's own limit.",
        link: ("Manage keys", "https://openrouter.ai/settings/keys"),
    },
    Provider {
        kind: ProviderKind::Deepseek,
        name: "DeepSeek",
        tagline: "Prepaid balance",
        color: 0x4d6bfe,
        secret: Secret::Required,
        secret_label: "API key",
        secret_placeholder: "sk-…",
        budget: None,
        folder: None,
        help: "Any DeepSeek API key can read the account balance.",
        link: ("Manage keys", "https://platform.deepseek.com/api_keys"),
    },
    Provider {
        kind: ProviderKind::Copilot,
        name: "GitHub Copilot",
        tagline: "Premium requests · monthly quota",
        color: 0x2f81f7,
        secret: Secret::Optional,
        secret_label: "GitHub token",
        secret_placeholder: "Leave empty to use your Copilot or GitHub CLI sign-in",
        budget: Some(Budget {
            label: "Monthly premium requests",
            hint: "Only needed if you paste a fine-grained token: e.g. 300 for Pro, 1500 for Pro+.",
            prefix: None,
            placeholder: "e.g. 300",
        }),
        folder: Some(("Copilot config folder", "Default: %LOCALAPPDATA%\\github-copilot")),
        help: "Using Copilot in VS Code? VS Code keeps its GitHub sign-in in its own protected storage, which Quota doesn't read, so sign in once below with the GitHub CLI using the same GitHub account. Copilot in JetBrains, Visual Studio or Vim works automatically. Tokens are only read, and only sent to GitHub.",
        link: ("Get the GitHub CLI", "https://cli.github.com/"),
    },
    Provider {
        kind: ProviderKind::Antigravity,
        name: "Antigravity",
        tagline: "Per-model quotas · Google",
        color: 0x4285f4,
        secret: Secret::None,
        secret_label: "API key",
        secret_placeholder: "",
        budget: None,
        folder: None,
        help: "Reads the quotas Antigravity itself shows: from the Antigravity app or editor extension while it's open, or from the Antigravity CLI's own usage report (`agy`). No Google sign-in is read or sent anywhere by Quota.",
        link: ("Get Antigravity", "https://antigravity.google/"),
    },
    Provider {
        kind: ProviderKind::Cursor,
        name: "Cursor",
        tagline: "Plan usage · on-demand spend",
        color: 0x14120b,
        secret: Secret::Optional,
        secret_label: "cursor.com session cookie",
        secret_placeholder: "Leave empty to use the Cursor CLI sign-in",
        budget: None,
        folder: Some(("Cursor CLI config folder", "Default: %APPDATA%\\cursor")),
        help: "Uses the Cursor CLI's sign-in: run `cursor-agent login` once. Or, under Advanced, paste the value of your WorkosCursorSessionToken cookie from cursor.com (browser DevTools → Application → Cookies). The Cursor editor's own storage isn't read. Only sent to cursor.com.",
        link: ("Open the Cursor dashboard", "https://cursor.com/dashboard"),
    },
];
