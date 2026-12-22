//! The running VS Code process may have inherited a previous profile. The Claude
//! extension watches this machine-scoped setting and applies it to new chats.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use jsonc_parser::{cst::CstRootNode, json, ParseOptions};

const KEY: &str = "claudeCode.environmentVariables";
const VAR: &str = "CLAUDE_CONFIG_DIR";
const INVALID: &str = "Check claudeCode.environmentVariables in VS Code user settings. No changes were made.";

fn edit(text: &str, dir: Option<&str>) -> Result<String, String> {
    let options = ParseOptions {
        allow_missing_commas: false,
        allow_loose_object_property_names: false,
        allow_single_quoted_strings: false,
        ..Default::default()
    };
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let body = if body.trim().is_empty() { "{}" } else { body };
    let root = CstRootNode::parse(body, &options).map_err(|_| "Fix the JSON errors in VS Code user settings first.")?;
    let obj = root.object_value().ok_or(INVALID)?;
    if obj
        .properties()
        .iter()
        .filter(|p| p.decoded_name().as_deref() == Some(KEY))
        .count()
        > 1
    {
        return Err(INVALID.into());
    }
    if dir.is_none() && obj.get(KEY).is_none() {
        return Ok(text.to_owned());
    }
    let env = obj.array_value_or_create(KEY).ok_or(INVALID)?;
    let mut found = false;
    for item in env.elements() {
        let entry = item.as_object().ok_or(INVALID)?;
        let name = entry
            .get("name")
            .and_then(|p| p.value())
            .and_then(|n| n.as_string_lit())
            .and_then(|s| s.decoded_value().ok())
            .ok_or(INVALID)?;
        if !name.eq_ignore_ascii_case(VAR) {
            continue;
        }
        if found {
            return Err(INVALID.into());
        }
        found = true;
        if let Some(path) = dir {
            entry.get("value").ok_or(INVALID)?.set_value(path.into());
        } else {
            item.remove();
        }
    }
    if let Some(path) = dir.filter(|_| !found) {
        env.append(json!({ "name": VAR, "value": path }));
    }
    let result = root.to_string();
    Ok(if text.starts_with('\u{feff}') {
        format!("\u{feff}{result}")
    } else {
        result
    })
}

/// VS Code has no settings file until a setting is changed.
fn read(file: &Path) -> std::io::Result<String> {
    match fs::read_to_string(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        other => other,
    }
}

/// Write only if the editor hasn't changed the file since we parsed it. Avoid
/// sending any other extension settings (which can contain secrets) to the UI.
fn replace(file: &Path, before: &str, after: &str) -> Result<(), String> {
    if before == after {
        return Ok(());
    }
    let tmp = file.with_file_name(format!(".quota-{}.tmp", uuid::Uuid::new_v4()));
    let mut out = fs::File::create_new(&tmp).map_err(|_| "Cannot write VS Code user settings.")?;
    let result = (|| {
        out.write_all(after.as_bytes())
            .map_err(|_| "Cannot save VS Code user settings.")?;
        drop(out);
        if read(file).ok().as_deref() != Some(before) {
            return Err("VS Code settings changed during the switch. Try again.".into());
        }
        fs::rename(&tmp, file).map_err(|_| "Cannot replace VS Code user settings.".to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub struct Change {
    file: PathBuf,
    before: String,
    after: String,
}

impl Change {
    /// Sets the folder for Claude in VS Code, or removes the setting. The extension
    /// ignores anything but a full path and falls back to the folder VS Code started
    /// with, so the default folder has to be named too, not left empty.
    pub fn apply(dir: Option<&Path>) -> Result<Self, String> {
        let value = dir.map(crate::profiles::path_string).transpose()?;
        let file = PathBuf::from(std::env::var_os("APPDATA").ok_or("Missing Windows application data folder.")?)
            .join("Code/User/settings.json");
        if file.is_symlink() {
            return Err("VS Code settings are symlinked. Set the Claude folder manually.".into());
        }
        if dir.is_some() && !file.parent().is_some_and(Path::is_dir) {
            return Err("Open VS Code once before linking Claude.".into());
        }
        let before = read(&file).map_err(|_| "Cannot read VS Code user settings.")?;
        let after = edit(&before, value.as_deref())?;
        replace(&file, &before, &after)?;
        Ok(Self { file, before, after })
    }

    pub fn rollback(self, error: String) -> String {
        if replace(&self.file, &self.after, &self.before).is_err() {
            format!("{error} Check the Claude folder in VS Code settings as well.")
        } else {
            error
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_and_unlinks_without_losing_other_settings() {
        let text = "\u{feff}{\r\n  // keep me\r\n  \"other\":true,\r\n  \"claudeCode.environmentVariables\": [{\"name\":\"OTHER\",\"value\":\"kept\"}],\r\n}";
        let a = edit(text, Some(r"C:\Users\A B\profile")).unwrap();
        assert!(a.contains(r#"C:\\Users\\A B\\profile"#));
        let b = edit(&a, Some(r"C:\Users\A B\.claude")).unwrap();
        assert!(!b.contains("profile"));
        assert_eq!(b.matches(VAR).count(), 1);
        let c = edit(&b, None).unwrap();
        assert!(!c.contains(VAR));
        assert!(c.starts_with("\u{feff}{\r\n  // keep me"));
        assert!(c.contains("kept") && c.contains("\"other\":true"));
    }

    #[test]
    fn adds_to_plain_settings_and_rejects_ambiguous_edits() {
        let text = edit("{}", Some(r"C:\work")).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap()[KEY][0]["value"],
            r"C:\work"
        );
        assert!(!edit(&text, None).unwrap().contains(VAR));
        for bad in [
            "{",
            "[]",
            r#"{"claudeCode.environmentVariables":{}}"#,
            r#"{"claudeCode.environmentVariables":[{"name":"CLAUDE_CONFIG_DIR","value":"a"},{"name":"claude_config_dir","value":"b"}]}"#,
        ] {
            assert!(edit(bad, Some("work")).is_err());
        }
    }

    #[test]
    fn starts_a_missing_or_empty_settings_file() {
        for text in ["", "\u{feff}", " \r\n"] {
            assert!(edit(text, Some(r"C:\work")).unwrap().contains(VAR));
            assert_eq!(edit(text, None).unwrap(), text);
        }
        let file = std::env::temp_dir().join(format!("quota-{}.json", uuid::Uuid::new_v4()));
        assert_eq!(read(&file).unwrap(), "");
        replace(&file, "", &edit("", Some(r"C:\work")).unwrap()).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&read(&file).unwrap()).unwrap();
        assert_eq!(saved[KEY][0]["value"], r"C:\work");
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn never_writes_an_empty_folder_which_the_extension_would_ignore() {
        assert!(crate::profiles::path_string(Path::new("")).is_err());
        let claude = crate::profiles::cli(usage_core::ProviderKind::ClaudePlan).unwrap();
        let default = PathBuf::from(claude.default_path().unwrap());
        let path = crate::profiles::path_string(&default).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&edit("{}", Some(&path)).unwrap()).unwrap();
        assert!(Path::new(saved[KEY][0]["value"].as_str().unwrap()).is_absolute());
    }

    #[test]
    fn refuses_to_overwrite_concurrent_edits() {
        let file = std::env::temp_dir().join(format!("quota-{}.json", uuid::Uuid::new_v4()));
        fs::write(&file, "{}").unwrap();
        let after = edit("{}", Some("work")).unwrap();
        replace(&file, "{}", &after).unwrap();
        assert!(replace(&file, "{}", "bad").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), after);
        fs::remove_file(file).unwrap();
    }
}
