use std::collections::BTreeMap;
use std::future::{Future, Ready, ready};

use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    SelectWindow,
    SelectTab,
    Minimize,
    Restore,
    Clear,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Window(WindowAction),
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
            Self::Window(action) => match action {
                WindowAction::SelectWindow => "Select window",
                WindowAction::SelectTab => "Select tab",
                WindowAction::Minimize => "Minimize",
                WindowAction::Restore => "Restore",
                WindowAction::Clear => "Clear selection",
                WindowAction::ZoomIn => "Zoom in",
                WindowAction::ZoomOut => "Zoom out",
                WindowAction::ZoomReset => "Reset zoom",
            },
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

fn window_command(text: &str) -> Option<WindowAction> {
    use WindowAction::*;
    match text {
        "zoom in" => return Some(ZoomIn),
        "zoom out" => return Some(ZoomOut),
        "reset zoom"
        | "reset the zoom"
        | "reset zoom level"
        | "normal size"
        | "restore normal size" => return Some(ZoomReset),
        "clear selection" | "release selection" | "stop zooming" => return Some(Clear),
        _ => {}
    }
    let words: Vec<_> = text.split_whitespace().collect();
    match words.as_slice() {
        ["select", "this" | "the", item] | ["select", "this" | "the", "whole", item] => match *item
        {
            "window" | "application" | "app" => Some(SelectWindow),
            "tab" => Some(SelectTab),
            _ => None,
        },
        [action, "selected", "window" | "application" | "app" | "tab"]
        | [
            action,
            "the",
            "selected",
            "window" | "application" | "app" | "tab",
        ] => match *action {
            "minimize" | "minimise" => Some(Minimize),
            "restore" => Some(Restore),
            _ => None,
        },
        _ => None,
    }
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
        text => Command::Window(window_command(text)?),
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
    fn window_commands_must_be_complete_and_never_override_typing() {
        use WindowAction::*;
        let router = LocalCommandRouter::default();
        for (phrase, action) in [
            ("Select this whole application.", SelectWindow),
            ("select this app", SelectWindow),
            ("select this window", SelectWindow),
            ("select this tab", SelectTab),
            ("Minimize the selected application!", Minimize),
            ("minimise selected window", Minimize),
            ("Restore the selected app", Restore),
            ("clear selection", Clear),
            ("zoom in", ZoomIn),
            ("zoom out", ZoomOut),
            ("reset zoom", ZoomReset),
            ("normal size", ZoomReset),
        ] {
            assert_eq!(router.parse(phrase), Some(Command::Window(action)));
        }
        for bad in [
            "minimize",
            "select all",
            "don't minimize the selected window",
            "zoom in twice",
        ] {
            assert_eq!(router.parse(bad), None);
        }
        assert_eq!(
            router.parse("type select this tab"),
            Some(Command::Type("select this tab".into()))
        );
    }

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
