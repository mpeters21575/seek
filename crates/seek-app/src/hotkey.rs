//! Activation hotkey: `["Ctrl", "Space"]` → a global shortcut; `["Ctrl", "Ctrl"]` → double-tap.

use std::str::FromStr;
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

pub enum Hotkey {
    Shortcut(Shortcut),
    DoubleTapCtrl,
}

pub fn parse(combo: &[String]) -> Result<Hotkey, String> {
    if combo.len() == 2 && combo.iter().all(|k| k.eq_ignore_ascii_case("ctrl")) {
        return Ok(Hotkey::DoubleTapCtrl);
    }
    let (key, mods) = combo.split_last().ok_or("Empty combination")?;
    let mut m = Modifiers::empty();
    for k in mods {
        m |= match k.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Modifiers::CONTROL,
            "alt" | "option" => Modifiers::ALT,
            "shift" => Modifiers::SHIFT,
            "win" | "cmd" | "meta" | "super" => Modifiers::SUPER,
            other => return Err(format!("“{other}” is not a modifier")),
        };
    }
    // Alone, only a function key (F1–F24) is allowed: a bare letter, even "F",
    // would take that key away from every other app.
    let function_key = key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n));
    if m.is_empty() && !function_key {
        return Err("Add Ctrl, Alt or Shift so normal typing is not captured".into());
    }
    let code = key_code(key).ok_or_else(|| format!("“{key}” can't be used as a hotkey"))?;
    Ok(Hotkey::Shortcut(Shortcut::new(Some(m), code)))
}

fn key_code(key: &str) -> Option<Code> {
    let name = match key {
        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphabetic()) => format!("Key{}", k.to_ascii_uppercase()),
        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_digit()) => format!("Digit{k}"),
        " " | "Space" => "Space".into(),
        "/" => "Slash".into(),
        "\\" => "Backslash".into(),
        "." => "Period".into(),
        "," => "Comma".into(),
        ";" => "Semicolon".into(),
        "'" => "Quote".into(),
        "`" => "Backquote".into(),
        "[" => "BracketLeft".into(),
        "]" => "BracketRight".into(),
        "-" => "Minus".into(),
        "=" => "Equal".into(),
        "Esc" => "Escape".into(),
        other => other.to_string(),
    };
    Code::from_str(&name).ok().filter(|c| !matches!(c, Code::ControlLeft | Code::ControlRight | Code::AltLeft | Code::AltRight | Code::ShiftLeft | Code::ShiftRight))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn presets_parse() {
        for p in [&["Ctrl", "Space"][..], &["Alt", "Space"], &["Ctrl", "Shift", "F"], &["Ctrl", "Ctrl"], &["Win", "K"], &["F2"]] {
            assert!(parse(&s(p)).is_ok(), "{p:?}");
        }
        assert!(matches!(parse(&s(&["Ctrl", "Ctrl"])), Ok(Hotkey::DoubleTapCtrl)));
        assert!(parse(&s(&["A"])).is_err());
        assert!(parse(&s(&["F"])).is_err());
        assert!(parse(&s(&["F25"])).is_err());
        assert!(parse(&s(&["F12"])).is_ok());
        assert!(parse(&s(&["Ctrl", "Shift"])).is_err());
    }
}
