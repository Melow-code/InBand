//! The states of the window without an install, for the screenshots of CI. Not in a release.
//!
//! `INBAND_PREVIEW` names the state, `INBAND_PREVIEW_LANG` the language (`fr`, `en`) and
//! `INBAND_PREVIEW_THEME` the theme (`light`, `dark`).

use crate::engine::Message;
use crate::model::Plug::{Absent, Confirm, Failed, Off, Ready, Rest, Working};
use crate::model::{Failure, Model, Phase};
use crate::texts::Language;
use crate::window::SetupWindow;

pub fn language() -> Option<Language> {
    Language::of(&std::env::var("INBAND_PREVIEW_LANG").ok()?)
}

pub fn apply(model: &mut Model, window: &SetupWindow) {
    if let Ok(theme) = std::env::var("INBAND_PREVIEW_THEME") {
        window.set_force_dark(theme == "dark");
    }
    let Ok(state) = std::env::var("INBAND_PREVIEW") else {
        return;
    };
    model.installed = false;
    let (phase, plugs, reopen) = match state.as_str() {
        "language" => (Phase::Language, [Rest; 3], false),
        "refused" => (Phase::Refused, [Rest; 3], false),
        "done-off" => (Phase::Done, [Ready, Off, Ready], false),
        "uninstall-other" => (Phase::UninstallFailed(Failure::Other), [Rest; 3], false),
        "start" | "film" => (Phase::Start, [Rest; 3], false),
        "start-two" => (Phase::Start, [Rest, Absent, Rest], false),
        "start-one" => (Phase::Start, [Absent, Rest, Absent], false),
        "none" => (Phase::Start, [Absent; 3], false),
        "update" => {
            model.installed = true;
            (Phase::Start, [Rest; 3], false)
        }
        "installed" => {
            model.installed = true;
            model.has_engine = false;
            (Phase::Start, [Rest; 3], false)
        }
        "run-1" => (Phase::Running, [Working, Rest, Rest], false),
        "run-3" => (Phase::Running, [Ready, Confirm, Working], false),
        "run-daemon" => (Phase::Running, [Ready, Confirm, Ready], false),
        "done" => (Phase::Done, [Ready, Confirm, Ready], false),
        "done-reopen" => (Phase::Done, [Ready, Confirm, Ready], true),
        "done-ready" => (Phase::Done, [Ready, Ready, Ready], false),
        "done-two" => (Phase::Done, [Ready, Absent, Ready], false),
        "done-one" => (Phase::Done, [Absent, Confirm, Absent], true),
        "done-update" => {
            model.update = true;
            (Phase::Done, [Ready, Ready, Ready], true)
        }
        "failed-agent" => (Phase::Failed(Failure::Agent), [Ready, Failed, Ready], true),
        "failed-daemon" => (
            Phase::Failed(Failure::Daemon),
            [Ready, Confirm, Ready],
            false,
        ),
        "failed-busy" => (Phase::Failed(Failure::Busy), [Rest; 3], false),
        "failed-other" => (Phase::Failed(Failure::Other), [Rest; 3], false),
        "uninstall" => (Phase::UninstallAsk, [Ready; 3], false),
        "uninstalling" => (Phase::Uninstalling, [Rest; 3], false),
        "uninstalled" => (Phase::Uninstalled, [Rest; 3], false),
        "uninstall-failed" => (Phase::UninstallFailed(Failure::Busy), [Rest; 3], false),
        _ => return,
    };
    model.phase = phase;
    for (agent, plug) in model.agents.iter_mut().zip(plugs) {
        agent.plug = plug;
        agent.reopen = reopen && agent.id != "opencode";
    }
}

/// Writes the names that a screen reader must find, one `kind: name` on each line, to the file of
/// `INBAND_PREVIEW_NAMES`: the test compares them with the tree of Windows.
pub fn write_names(model: &Model, language: Language) {
    let Ok(path) = std::env::var("INBAND_PREVIEW_NAMES") else {
        return;
    };
    let lines: Vec<String> = crate::texts::names(language, model)
        .into_iter()
        .map(|(kind, name)| format!("{kind}: {}", name.replace('\n', "\\n")))
        .collect();
    // The test fails without the file.
    let _ = std::fs::write(path, lines.join("\n"));
}

/// With `film`, the events of an install that goes as fast as a real one.
pub fn film() -> Option<std::sync::mpsc::Receiver<Message>> {
    if std::env::var("INBAND_PREVIEW").ok()? != "film" {
        return None;
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let agent = |id: &str, state: &str| serde_json::json!({ "event": "agent", "agent": id, "state": state, "reopen": false });
        let mut agents = Vec::new();
        for (id, state) in [
            ("claude", "ready"),
            ("codex", "confirm"),
            ("opencode", "ready"),
        ] {
            std::thread::sleep(std::time::Duration::from_millis(150));
            let start = serde_json::json!({ "event": "agent-start", "agent": id });
            let _ = sender.send(Message::Event(start));
            std::thread::sleep(std::time::Duration::from_millis(60));
            let _ = sender.send(Message::Event(agent(id, state)));
            agents.push(agent(id, state));
        }
        let _ = sender.send(Message::Event(
            serde_json::json!({ "event": "daemon-start" }),
        ));
        std::thread::sleep(std::time::Duration::from_millis(500));
        let result = serde_json::json!({ "event": "result", "ok": true, "daemon": "running", "agents": agents });
        let _ = sender.send(Message::Event(result));
    });
    Some(receiver)
}
