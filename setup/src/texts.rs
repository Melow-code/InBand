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

/// The names that the window has for a screen reader, in the order of the keyboard for the controls:
/// the kind and the name.
#[cfg_attr(not(feature = "preview"), allow(dead_code))]
#[must_use]
pub fn names(language: Language, model: &Model) -> Vec<(&'static str, String)> {
    let texts = texts(language, model);
    let mut names = vec![("Text", texts.title)];
    names.push(("Text", texts.body));
    for (title, text) in texts.rows {
        names.extend([("Text", title), ("Text", text)]);
    }
    names.push(("CheckBox", texts.check));
    for button in [texts.primary, texts.secondary, texts.details] {
        names.push(("Button", button));
    }
    for agent in &model.agents {
        names.push(("Image", label(language, model.phase, agent)));
    }
    let (minimize, close) = window_buttons(language);
    names.extend([("Button", minimize), ("Button", close)]);
    names.retain(|(_, name)| !name.is_empty());
    names
}

/// What is left to do for an agent that asks the user to accept InBand.
#[must_use]
pub fn hint(language: Language) -> String {
    language.pick("1 clic à faire", "1 click left")
}

/// What the screen reader says for an agent.
#[must_use]
pub fn label(language: Language, phase: Phase, agent: &Agent) -> String {
    let state = match agent.plug {
        Plug::Absent => language.pick("absent de ce PC", "not on this PC"),
        // The uninstall asks before it looks at the settings.
        _ if phase == Phase::UninstallAsk => language.pick("sur ce PC", "on this PC"),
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
            "Vous y avez désactivé InBand : il reste désactivé.",
            "You turned InBand off there: it stays off.",
        ),
        (Plug::Failed, _) => language.pick(
            "Pas branché : voir les détails.",
            "Not connected: see the details.",
        ),
        _ => String::new(),
    }
}

/// A text of [`agent_row`] for more than one agent.
fn plural(text: &str) -> String {
    match text {
        "Prêt" => "Prêts",
        "Fermez-le, puis rouvrez-le." => "Fermez-les, puis rouvrez-les.",
        "Close it, then open it again." => "Close them, then open them again.",
        "À son ouverture, il vous demande d’accepter InBand." => {
            "À leur ouverture, ils vous demandent d’accepter InBand."
        }
        "When it opens, it asks you to accept InBand." => {
            "When they open, they ask you to accept InBand."
        }
        "Fermez-le, puis rouvrez-le : il vous demande d’accepter InBand." => {
            "Fermez-les, puis rouvrez-les : ils vous demandent d’accepter InBand."
        }
        "Close it, then open it again: it asks you to accept InBand." => {
            "Close them, then open them again: they ask you to accept InBand."
        }
        "Pas branché : voir les détails." => "Pas branchés : voir les détails.",
        // The same for one and for more: "Ready", "Not connected: ...", and the one that is off.
        other => other,
    }
    .to_owned()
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
            let text = if names.len() > 1 { plural(&text) } else { text };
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
                format!("{names} is on this PC. InBand connects its sessions.")
            }
            (Language::English, _) => {
                format!("{names} are on this PC. InBand connects them.")
            }
        },
        primary: language.pick("Brancher", "Connect"),
        ..Texts::default()
    }
}

fn running(language: Language, model: &Model) -> Texts {
    let title = language.pick("On branche…", "Connecting…");
    let done: Vec<&str> = model
        .agents
        .iter()
        .filter(|agent| agent.is_connected())
        .map(|agent| agent.name)
        .collect();
    let names = list(language, &done);
    let body = match (language, done.len()) {
        (_, 0) => String::new(),
        (Language::French, 1) => format!("{names} : branché."),
        (Language::French, _) => format!("{names} : branchés."),
        (Language::English, _) => format!("{names}: connected."),
    };
    Texts {
        title,
        body,
        ..Texts::default()
    }
}

fn retry(language: Language) -> String {
    language.pick(
        "Réessayez, ou ouvrez les détails.",
        "Try again, or open the details.",
    )
}

/// The title when an agent failed. The row has its name.
fn not_connected(language: Language, model: &Model) -> String {
    let mut others = model
        .agents
        .iter()
        .filter(|agent| agent.plug != Plug::Failed);
    if others.any(|agent| agent.is_connected() || agent.plug == Plug::Confirm) {
        language.pick("Pas tous branchés.", "Not all connected.")
    } else {
        language.pick("Pas branché.", "Not connected.")
    }
}

/// The title of the end. It says no more than what is true now.
fn done_title(language: Language, model: &Model) -> String {
    let waits = model
        .agents
        .iter()
        .any(|agent| agent.plug == Plug::Confirm || (agent.is_connected() && agent.reopen));
    if !model.has_won() {
        language.pick("Installé.", "Installed.")
    } else if model.update {
        language.pick("À jour.", "Up to date.")
    } else if waits || model.links().is_empty() {
        language.pick("C’est branché.", "Connected.")
    } else {
        language.pick("Ils se parlent.", "They can talk.")
    }
}

fn failed(language: Language, model: &Model, failure: Failure) -> Texts {
    let (title, body) = match failure {
        Failure::Agent => (not_connected(language, model), String::new()),
        Failure::Daemon => (
            language.pick("InBand ne démarre pas.", "InBand does not start."),
            retry(language),
        ),
        Failure::Busy => (
            language.pick("Fermez vos agents.", "Close your agents."),
            language.pick(
                "Un agent utilise InBand. Quittez Claude Code, Codex et OpenCode, aussi dans la zone près de l’horloge, puis réessayez.",
                "An agent is using InBand. Quit Claude Code, Codex and OpenCode, also near the clock, then try again.",
            ),
        ),
        Failure::Other => (
            language.pick("Pas terminé.", "Not finished."),
            retry(language),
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
            title: done_title(language, model),
            rows: rows(language, model),
            primary: language.pick("Terminer", "Finish"),
            details: language.pick("Détails", "Details"),
            ..Texts::default()
        },
        Phase::UninstallAsk => Texts {
            title: language.pick("Désinstaller InBand ?", "Uninstall InBand?"),
            body: language.pick(
                "Vos agents ne pourront plus s’écrire.",
                "Your agents will no longer be able to write to each other.",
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
            title: language.pick("On désinstalle…", "Uninstalling…"),
            ..Texts::default()
        },
        Phase::Uninstalled => Texts {
            title: language.pick("Désinstallé.", "Uninstalled."),
            body: language.pick(
                "InBand n’est plus dans les réglages de vos agents. Ce que vous avez modifié vous-même reste.",
                "InBand is no longer in the settings of your agents. What you changed yourself stays.",
            ),
            primary: language.pick("Fermer", "Close"),
            ..Texts::default()
        },
        // The same words for the same causes.
        Phase::Failed(failure) | Phase::UninstallFailed(failure) => {
            failed(language, model, failure)
        }
        Phase::Refused if model.has_engine => Texts {
            title: language.pick("Un simple double-clic.", "Just double-click."),
            body: language.pick(
                "Relancez InBand-Setup, sans droits d’administrateur.",
                "Start InBand-Setup again, without administrator rights.",
            ),
            primary: language.pick("Fermer", "Close"),
            ..Texts::default()
        },
        // The window of an installed InBand.
        Phase::Refused => Texts {
            title: language.pick("Un simple clic.", "Just click."),
            body: language.pick(
                "Rouvrez InBand depuis le menu Démarrer, sans droits d’administrateur.",
                "Open InBand again from the Start menu, without administrator rights.",
            ),
            primary: language.pick("Fermer", "Close"),
            ..Texts::default()
        },
    }
}

#[cfg(test)]
#[path = "texts_tests.rs"]
mod tests;
