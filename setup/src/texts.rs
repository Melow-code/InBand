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
            "Il est ouvert : fermez-le, puis rouvrez-le.",
            "It is open: close it, then open it again.",
        ),
        (Plug::Confirm, false) => language.pick(
            "À son ouverture, il vous demande d’accepter InBand.",
            "When it opens, it asks you to accept InBand.",
        ),
        (Plug::Confirm, true) => language.pick(
            "Fermez-le, puis rouvrez-le : il vous demande d’accepter InBand.",
            "Close it, then open it again: it asks you to accept InBand.",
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
            let text = if names.len() > 1 && text == language.pick("Prêt", "Ready") {
                language.pick("Prêts", "Ready")
            } else {
                text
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
            title: language.pick("Aucun agent sur ce PC.", "No agent on this PC."),
            body: language.pick(
                "InBand relie Claude Code, Codex et OpenCode. Installez l’un d’eux, puis cherchez à nouveau.",
                "InBand connects Claude Code, Codex and OpenCode. Install one of them, then search again.",
            ),
            primary: language.pick("Chercher", "Search"),
            secondary: language.pick("Fermer", "Close"),
            ..Texts::default()
        };
    }
    let names = list(language, &here);
    if model.installed && !model.has_engine {
        return Texts {
            title: language.pick("InBand est installé.", "InBand is installed."),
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
            title: language.pick("Mettez InBand à jour.", "Update InBand."),
            body: language.pick(
                "Vos messages et vos réglages restent en place.",
                "Your messages and your settings stay in place.",
            ),
            primary: language.pick("Mettre à jour", "Update"),
            ..Texts::default()
        };
    }
    Texts {
        title: language.pick(
            "Branchez vos agents ensemble.",
            "Connect your agents together.",
        ),
        body: match (language, here.len()) {
            (Language::French, 1) => {
                format!("{names} est sur ce PC. InBand met ses sessions en relation.")
            }
            (Language::French, _) => format!("{names} sont sur ce PC. InBand les met en relation."),
            (Language::English, 1) => {
                format!("{names} is on this PC. InBand connects its sessions.")
            }
            (Language::English, _) => format!("{names} are on this PC. InBand connects them."),
        },
        primary: language.pick("Brancher", "Connect"),
        ..Texts::default()
    }
}

fn running(language: Language, model: &Model) -> Texts {
    let working = model
        .agents
        .iter()
        .find(|agent| agent.plug == Plug::Working);
    let title = match (working, model.daemon_starts) {
        (Some(agent), _) => match language {
            Language::French => format!("{},\nen cours…", agent.name),
            Language::English => format!("Connecting\n{}…", agent.name),
        },
        (None, true) => language.pick("On ouvre la ligne…", "Opening the line…"),
        (None, false) => language.pick("On prépare la ligne…", "Preparing the line…"),
    };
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
            language.pick("Un branchement a échoué.", "One connection failed."),
            String::new(),
        ),
        Failure::Daemon => (
            language.pick("La ligne ne s’ouvre pas.", "The line does not open."),
            language.pick(
                "InBand n’a pas pu démarrer sur ce PC.",
                "InBand could not start on this PC.",
            ),
        ),
        Failure::Busy => (
            language.pick("Vos agents sont ouverts.", "Your agents are open."),
            language.pick(
                "Fermez Claude Code, Codex et OpenCode, puis réessayez.",
                "Close Claude Code, Codex and OpenCode, then try again.",
            ),
        ),
        Failure::Other => (
            language.pick(
                "L’installation n’a pas abouti.",
                "The installation did not finish.",
            ),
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
                language.pick("InBand est à jour.", "InBand is up to date.")
            } else {
                language.pick("La ligne est ouverte.", "The line is open.")
            },
            rows: rows(language, model),
            primary: language.pick("Terminer", "Finish"),
            details: language.pick("Détails", "Details"),
            ..Texts::default()
        },
        Phase::Failed(failure) => failed(language, model, failure),
        Phase::UninstallAsk => Texts {
            title: language.pick("Désinstaller InBand ?", "Uninstall InBand?"),
            body: language.pick(
                "Vos agents ne pourront plus s’écrire.",
                "Your agents will not write to each other any more.",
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
            title: language.pick("InBand est désinstallé.", "InBand is uninstalled."),
            body: language.pick(
                "Les réglages de vos agents sont comme avant.",
                "The settings of your agents are as before.",
            ),
            primary: language.pick("Fermer", "Close"),
            ..Texts::default()
        },
        Phase::UninstallFailed => Texts {
            title: language.pick("InBand est encore utilisé.", "InBand is still in use."),
            body: language.pick(
                "Fermez Claude Code, Codex et OpenCode, puis réessayez.",
                "Close Claude Code, Codex and OpenCode, then try again.",
            ),
            primary: language.pick("Réessayer", "Try again"),
            details: language.pick("Détails", "Details"),
            ..Texts::default()
        },
    }
}
