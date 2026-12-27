use std::collections::BTreeMap;
use std::future::{Future, Ready, ready};

use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Copy,
    Paste,
    Undo,
    SwitchWindow,
    CloseWindow,
    ScrollUp,
    ScrollDown,
    PressEnter,
    Mute,
    Pause,
    Type(String),
}

impl Command {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::Undo => "Undo",
            Self::SwitchWindow => "Switch window",
            Self::CloseWindow => "Close window",
            Self::ScrollUp => "Scroll up",
            Self::ScrollDown => "Scroll down",
            Self::PressEnter => "Press enter",
            Self::Mute => "Mute",
            Self::Pause => "Pause",
            Self::Type(_) => "Dictation",
        }
    }
}

/// Interpret speech without granting a recognizer direct access to the keyboard.
pub trait CommandExecutor {
    type Response<'a>: Future<Output = Option<Command>> + Send
    where
        Self: 'a;

    fn execute<'a>(&'a self, phrase: &'a str) -> Self::Response<'a>;
}

#[derive(Default)]
pub struct LocalCommandRouter {
    macros: BTreeMap<String, Command>,
}

fn normalize(text: &str) -> String {
    text.trim()
        .trim_end_matches(['.', '!', '?', ','])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn builtin(raw: &str) -> Option<Command> {
    // Match the prefix alone so dictated punctuation, spacing and case survive.
    if let Some((prefix, rest)) = raw.trim().split_once(char::is_whitespace)
        && prefix
            .trim_end_matches([',', ':'])
            .eq_ignore_ascii_case("type")
    {
        return Some(Command::Type(rest.trim_start().to_owned()));
    }
    Some(match normalize(raw).as_str() {
        "copy" => Command::Copy,
        "paste" => Command::Paste,
        "undo" => Command::Undo,
        "switch window" => Command::SwitchWindow,
        "close window" => Command::CloseWindow,
        "scroll up" => Command::ScrollUp,
        "scroll down" => Command::ScrollDown,
        "press enter" => Command::PressEnter,
        "mute" => Command::Mute,
        "pause" => Command::Pause,
        _ => return None,
    })
}

impl LocalCommandRouter {
    pub fn new(macros: &BTreeMap<String, String>) -> Result<Self> {
        let mut router = Self::default();
        for (phrase, action) in macros {
            let key = normalize(phrase);
            ensure!(
                !key.is_empty() && key != "type" && builtin(phrase).is_none(),
                "Use a unique, non-empty phrase for each voice macro"
            );
            let command = builtin(action).context("Unknown action in a voice macro")?;
            ensure!(
                router.macros.insert(key, command).is_none(),
                "Duplicate voice macro"
            );
        }
        Ok(router)
    }

    pub fn parse(&self, phrase: &str) -> Option<Command> {
        self.execute(phrase).into_inner()
    }
}

impl CommandExecutor for LocalCommandRouter {
    type Response<'a> = Ready<Option<Command>>;

    fn execute<'a>(&'a self, phrase: &'a str) -> Self::Response<'a> {
        ready(builtin(phrase).or_else(|| self.macros.get(&normalize(phrase)).cloned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_labels_never_include_dictation_or_macro_phrases() {
        let router = LocalCommandRouter::new(&BTreeMap::from([(
            "private phrase".into(),
            "type private text".into(),
        )]))
        .unwrap();
        for phrase in ["type secret words", "private phrase"] {
            assert_eq!(router.parse(phrase).unwrap().label(), "Dictation");
        }
        assert_eq!(router.parse("copy").unwrap().label(), "Copy");
    }

    #[test]
    fn only_complete_commands_trigger_input() {
        let router = LocalCommandRouter::default();
        for (phrase, expected) in [
            (" Copy. ", Command::Copy),
            ("Paste!", Command::Paste),
            ("undo", Command::Undo),
            ("SWITCH   Window.", Command::SwitchWindow),
            ("close window", Command::CloseWindow),
            ("scroll up", Command::ScrollUp),
            ("scroll down", Command::ScrollDown),
            ("press enter", Command::PressEnter),
            ("mute", Command::Mute),
            ("pause", Command::Pause),
        ] {
            assert_eq!(router.parse(phrase), Some(expected));
        }
        for unknown in [
            "",
            "copy that",
            "type ",
            "typewriter",
            "unmute",
            "please close window",
        ] {
            assert_eq!(router.parse(unknown), None);
        }
    }

    #[test]
    fn dictation_is_literal_even_when_it_contains_commands() {
        let router = LocalCommandRouter::default();
        assert_eq!(
            router.parse("Type,  Copy  this Café address!"),
            Some(Command::Type("Copy  this Café address!".into()))
        );
        assert_eq!(
            router.parse("TYPE close window"),
            Some(Command::Type("close window".into()))
        );
    }

    #[test]
    fn macros_are_validated_and_never_expand_recursively() {
        let mut macros = BTreeMap::from([
            ("My sign-off".into(), "type All the best!".into()),
            ("go back".into(), "undo".into()),
        ]);
        let router = LocalCommandRouter::new(&macros).unwrap();
        assert_eq!(router.parse("GO BACK."), Some(Command::Undo));
        assert_eq!(
            router.parse("My sign-off"),
            Some(Command::Type("All the best!".into()))
        );
        for (phrase, action) in [
            ("another", "go back"),
            ("macro", "not a command"),
            ("go BACK!", "copy"),
            ("Pause", "paste"),
            ("TYPE text", "copy"),
            ("", "paste"),
        ] {
            macros.insert(phrase.into(), action.into());
            assert!(LocalCommandRouter::new(&macros).is_err());
            macros.remove(phrase);
        }
    }
}
