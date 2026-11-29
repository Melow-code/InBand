//! The states of the window without an install, for the screenshots of CI. Not in a release.
//!
//! `INBAND_PREVIEW` names the state, `INBAND_PREVIEW_LANG` the language (`fr`, `en`) and
//! `INBAND_PREVIEW_THEME` the theme (`light`, `dark`).

use crate::model::Plug::{Absent, Confirm, Failed, Ready, Rest, Working};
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
        "start" => (Phase::Start, [Rest; 3], false),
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
        "run-daemon" => {
            model.daemon_starts = true;
            (Phase::Running, [Ready, Confirm, Ready], false)
        }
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
        "uninstall-failed" => (Phase::UninstallFailed, [Rest; 3], false),
        _ => return,
    };
    model.phase = phase;
    for (agent, plug) in model.agents.iter_mut().zip(plugs) {
        agent.plug = plug;
        agent.reopen = reopen && agent.id != "opencode";
    }
}
