//! The texts of the window, in French and in English.

use crate::model::{Agent, Failure, Model, Phase, Plug};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    French,
    English,
}

impl Language {
    /// The language of a Windows language name such as `fr-CA`. `None` when the window has none for
    /// it: the user chooses.
    #[must_use]
    pub fn of(name: &str) -> Option<Self> {
        match name.split(['-', '_']).next()?.to_lowercase().as_str() {
            "fr" => Some(Self::French),
            "en" => Some(Self::English),
            _ => None,
        }
    }

    fn pick(self, french: &str, english: &str) -> String {
        match self {
            Self::French => french,
            Self::English => english,
        }
        .to_owned()
    }

    /// The name of the language for Inno Setup.
    #[must_use]
    pub fn inno(self) -> &'static str {
        match self {
            Self::French => "french",
            Self::English => "english",
        }
    }
}

/// What the window shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Texts {
    pub title: String,
    pub body: String,
    /// A title and a text for each agent.
    pub rows: Vec<(String, String)>,
    pub primary: String,
    pub secondary: String,
    pub check: String,
    pub details: String,
}

/// The texts of the buttons of the window.
#[must_use]
pub fn window_buttons(language: Language) -> (String, String) {
    (
        language.pick("Réduire", "Minimize"),
        language.pick("Fermer la fenêtre", "Close the window"),
    )
}

/// What the screen reader says for an agent.
#[must_use]
pub fn label(language: Language, agent: &Agent) -> String {
    let state = match agent.plug {
        Plug::Absent => language.pick("absent de ce PC", "not on this PC"),
        Plug::Rest => language.pick("pas branché", "not connected"),
        Plug::Working => language.pick("branchement en cours", "connecting"),
        Plug::Ready => language.pick("prêt", "ready"),
        Plug::Confirm => language.pick("à accepter", "needs your approval"),
        Plug::Off => language.pick("désactivé par vous", "turned off by you"),
        Plug::Failed => language.pick("pas branché, erreur", "not connected, error"),
    };
    format!("{}, {state}", agent.name)
}

/// Returns `A`, `A et B`, or `A, B et C`.
fn list(language: Language, names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!(
            "{}{}{last}",
            first.join(", "),
            language.pick(" et ", " and ")
        ),
    }
}

fn agent_row(language: Language, agent: &Agent) -> String {
    match (agent.plug, agent.reopen) {
        (Plug::Ready, false) => language.pick("Prêt", "Ready"),
        (Plug::Ready, true) => language.pick(
            "Fermez-le, puis rouvrez-le.",
            "Close it, then open it again.",
        ),
        (Plug::Confirm, false) => language.pick(
            "À son ouverture, il vous demande d’accepter InBand.",
            "When it opens, it asks you to accept InBand.",
        ),
        (Plug::Confirm, true) => language.pick(
            "Fermez-le, puis rouvrez-le : il vous demande d’accepter InBand.",
            "Close it, then open it again: it asks you to accept InBand.",
        ),
        (Plug::Off, _) => language.pick(
            "Vous y avez désactivé InBand : il le reste.",
            "You turned InBand off there: it stays off.",
        ),
        (Plug::Failed, _) => language.pick(
            "Ses réglages n’ont pas pu être modifiés.",
            "Its settings could not be changed.",
        ),
        _ => String::new(),
    }
}

/// A row for each agent of this PC. The ready ones share a row.
fn rows(language: Language, model: &Model) -> Vec<(String, String)> {
    let mut rows: Vec<(String, Vec<&str>)> = Vec::new();
    for agent in model.agents.iter().filter(|agent| agent.is_here()) {
        let text = agent_row(language, agent);
        match rows.iter_mut().find(|(other, _)| *other == text) {
            Some((_, names)) => names.push(agent.name),
            None => rows.push((text, vec![agent.name])),
        }
    }
    rows.into_iter()
        .map(|(text, names)| {
            let text = match text.as_str() {
                "Prêt" if names.len() > 1 => "Prêts".to_owned(),
                "Fermez-le, puis rouvrez-le." if names.len() > 1 => {
                    "Fermez-les, puis rouvrez-les.".to_owned()
                }
                "Close it, then open it again." if names.len() > 1 => {
                    "Close them, then open them again.".to_owned()
                }
                _ => text,
            };
            (names.join(", "), text)
        })
        .collect()
}

fn start(language: Language, model: &Model) -> Texts {
    let here: Vec<&str> = model
        .agents
        .iter()
        .filter(|agent| agent.is_here())
        .map(|agent| agent.name)
        .collect();
    if here.is_empty() {
        return Texts {
            title: language.pick("Aucun agent.", "No agent."),
            body: language.pick(
                "InBand relie Claude Code, Codex et OpenCode. Aucun n’est sur ce PC : installez l’un d’eux, puis cherchez à nouveau.",
                "InBand connects Claude Code, Codex and OpenCode. None of them is on this PC: install one, then search again.",
            ),
            primary: language.pick("Chercher", "Search"),
            secondary: language.pick("Fermer", "Close"),
            ..Texts::default()
        };
    }
    let names = list(language, &here);
    if model.installed && !model.has_engine {
        return Texts {
            title: language.pick("InBand est là.", "InBand is here."),
            body: language.pick(
                "Vérifiez que vos agents sont bien branchés, ou branchez un nouvel agent.",
                "Check that your agents are connected, or connect a new one.",
            ),
            primary: language.pick("Vérifier", "Check"),
            secondary: language.pick("Désinstaller", "Uninstall"),
            ..Texts::default()
        };
    }
    if model.installed {
        return Texts {
            title: language.pick("Nouvelle version.", "New version."),
            body: language.pick(
                "Vos messages et vos réglages restent en place.",
                "Your messages and your settings stay in place.",
            ),
            primary: language.pick("Mettre à jour", "Update"),
            ..Texts::default()
        };
    }
    Texts {
        title: language.pick("Faites-les parler.", "Let them talk."),
        body: match (language, here.len()) {
            (Language::French, 1) => {
                format!("{names} est sur ce PC. InBand branche ses sessions ensemble.")
            }
            (Language::French, _) => {
                format!("{names} sont sur ce PC. InBand les branche ensemble.")
            }
            (Language::English, 1) => {
                format!("{names} is on this PC. InBand plugs its sessions together.")
            }
            (Language::English, _) => {
                format!("{names} are on this PC. InBand plugs them together.")
            }
        },
        primary: language.pick("Brancher", "Connect"),
        ..Texts::default()
    }
}

fn running(language: Language, model: &Model) -> Texts {
    let title = language.pick("On branche…", "Plugging in…");
    let done: Vec<&str> = model
        .agents
        .iter()
        .filter(|agent| agent.is_connected())
        .map(|agent| agent.name)
        .collect();
    let names = list(language, &done);
    let body = match (language, done.len()) {
        (_, 0) => String::new(),
        (Language::French, 1) => format!("{names} est en ligne."),
        (Language::French, _) => format!("{names} sont en ligne."),
        (Language::English, 1) => format!("{names} is on the line."),
        (Language::English, _) => format!("{names} are on the line."),
    };
    Texts {
        title,
        body,
        ..Texts::default()
    }
}

fn failed(language: Language, model: &Model, failure: Failure) -> Texts {
    let (title, body) = match failure {
        Failure::Agent => (
            language.pick("Un câble résiste.", "One cable resists."),
            String::new(),
        ),
        Failure::Daemon => (
            language.pick("Pas de tonalité.", "No dial tone."),
            language.pick(
                "InBand n’a pas pu démarrer sur ce PC.",
                "InBand could not start on this PC.",
            ),
        ),
        Failure::Busy => (
            language.pick("Fermez vos agents.", "Close your agents."),
            language.pick(
                "Claude Code, Codex ou OpenCode utilise InBand. Fermez-les, puis réessayez.",
                "Claude Code, Codex or OpenCode uses InBand. Close them, then try again.",
            ),
        ),
        Failure::Other => (
            language.pick("Pas terminé.", "Not finished."),
            language.pick(
                "Rien n’est perdu : réessayez, ou ouvrez les détails.",
                "Nothing is lost: try again, or open the details.",
            ),
        ),
    };
    Texts {
        title,
        body,
        rows: if failure == Failure::Agent {
            rows(language, model)
        } else {
            Vec::new()
        },
        primary: language.pick("Réessayer", "Try again"),
        details: language.pick("Détails", "Details"),
        ..Texts::default()
    }
}

/// The texts of the state of the model.
#[must_use]
pub fn texts(language: Language, model: &Model) -> Texts {
    match model.phase {
        Phase::Language => Texts {
            title: "Français ou English ?".to_owned(),
            body: "Choisissez votre langue.\nChoose your language.".to_owned(),
            primary: "Français".to_owned(),
            secondary: "English".to_owned(),
            ..Texts::default()
        },
        Phase::Start => start(language, model),
        Phase::Running => running(language, model),
        Phase::Done => Texts {
            title: if model.update {
                language.pick("À jour.", "Up to date.")
            } else if model.links().is_empty() {
                language.pick("C’est branché.", "Plugged in.")
            } else {
                language.pick("Ils se parlent.", "They talk.")
            },
            rows: rows(language, model),
            primary: language.pick("Terminer", "Finish"),
            details: language.pick("Détails", "Details"),
            ..Texts::default()
        },
        Phase::UninstallAsk => Texts {
            title: language.pick("Tout débrancher ?", "Unplug it all?"),
            body: language.pick(
                "InBand s’en va de ce PC : vos agents ne pourront plus s’écrire.",
                "InBand leaves this PC: your agents will not write to each other any more.",
            ),
            check: language.pick(
                "Supprimer aussi mes messages et mes réglages InBand",
                "Also delete my InBand messages and settings",
            ),
            primary: language.pick("Désinstaller", "Uninstall"),
            secondary: language.pick("Annuler", "Cancel"),
            ..Texts::default()
        },
        Phase::Uninstalling => Texts {
            title: language.pick("On débranche…", "Unplugging…"),
            ..Texts::default()
        },
        Phase::Uninstalled => Texts {
            title: language.pick("Débranché.", "Unplugged."),
            body: language.pick(
                "InBand est désinstallé. Les réglages de vos agents sont comme avant.",
                "InBand is uninstalled. The settings of your agents are as before.",
            ),
            primary: language.pick("Fermer", "Close"),
            ..Texts::default()
        },
        // The same words for the same causes.
        Phase::Failed(failure) | Phase::UninstallFailed(failure) => {
            failed(language, model, failure)
        }
        Phase::Refused => Texts {
            title: language.pick("Sans administrateur.", "No administrator."),
            body: language.pick(
                "Lancez InBand-Setup par un double clic, sans droits d’administrateur.",
                "Start InBand-Setup with a double click, without administrator rights.",
            ),
            primary: language.pick("Fermer", "Close"),
            ..Texts::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_of_windows_is_followed() {
        assert_eq!(Language::of("fr-CA"), Some(Language::French));
        assert_eq!(Language::of("en_US"), Some(Language::English));
        assert_eq!(Language::of("de-DE"), None);
    }

    #[test]
    fn a_start_as_administrator_gets_one_sentence_and_no_way_on() {
        let mut model = Model::new(true);
        model.phase = Phase::Refused;
        for language in [Language::French, Language::English] {
            let texts = texts(language, &model);
            assert_eq!(texts.body.matches('.').count(), 1);
            assert!(texts.body.contains("InBand-Setup") && !texts.primary.is_empty());
            assert_eq!((texts.secondary.as_str(), texts.details.as_str()), ("", ""));
        }
    }

    #[test]
    fn the_agents_with_the_same_state_share_a_row() {
        let mut model = Model::new(true);
        model.phase = Phase::Done;
        for agent in &mut model.agents {
            agent.plug = Plug::Ready;
            agent.reopen = agent.id != "opencode";
        }
        let rows = texts(Language::French, &model).rows;
        assert_eq!(
            rows,
            [
                (
                    "Claude Code, Codex".to_owned(),
                    "Fermez-les, puis rouvrez-les.".to_owned()
                ),
                ("OpenCode".to_owned(), "Prêt".to_owned()),
            ]
        );
    }
}
