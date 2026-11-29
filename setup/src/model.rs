//! The state of the window, from the events of `inband install`. No window and no process here.

use serde_json::Value;

/// The plug of an agent on the switchboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plug {
    Absent,
    Rest,
    Working,
    Ready,
    Confirm,
    /// The user turned InBand off in the agent.
    Off,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub id: &'static str,
    pub name: &'static str,
    pub plug: Plug,
    /// It runs with the settings of before.
    pub reopen: bool,
}

impl Agent {
    #[must_use]
    pub fn is_here(&self) -> bool {
        self.plug != Plug::Absent
    }

    #[must_use]
    pub fn is_connected(&self) -> bool {
        matches!(self.plug, Plug::Ready | Plug::Confirm)
    }
}

/// Why an install did not end well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// An agent could not be connected.
    Agent,
    /// The daemon does not answer.
    Daemon,
    /// Agents hold the previous version.
    Busy,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The question of the language.
    Language,
    /// The user started it "as administrator": it does nothing.
    Refused,
    Start,
    Running,
    Done,
    Failed(Failure),
    UninstallAsk,
    Uninstalling,
    Uninstalled,
    UninstallFailed(Failure),
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts, not a state"
)]
pub struct Model {
    pub phase: Phase,
    pub agents: [Agent; 3],
    /// InBand was on this PC before.
    pub installed: bool,
    /// This program carries the installer. Without it, it is the window of an installed InBand.
    pub has_engine: bool,
    /// This run updates.
    pub update: bool,
    /// The `result` event came.
    pub has_result: bool,
}

/// The exit codes of Inno Setup when a program holds a file: the setup cannot start to install.
pub const EXIT_BUSY: [i32; 2] = [7, 8];

impl Model {
    #[must_use]
    pub fn new(has_engine: bool) -> Self {
        let agent = |id, name| Agent {
            id,
            name,
            plug: Plug::Absent,
            reopen: false,
        };
        Self {
            phase: Phase::Start,
            agents: [
                agent("claude", "Claude Code"),
                agent("codex", "Codex"),
                agent("opencode", "OpenCode"),
            ],
            installed: false,
            has_engine,
            update: false,
            has_result: false,
        }
    }

    /// Takes the agents of this PC, from `inband::agents::found`.
    pub fn set_found(&mut self, found: &Value) {
        self.installed = found["installed"] == true;
        for agent in &mut self.agents {
            let here = found["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|other| other["agent"] == agent.id && other["found"] == true);
            agent.plug = if here { Plug::Rest } else { Plug::Absent };
            agent.reopen = false;
        }
    }

    /// An install starts, or starts again.
    pub fn start(&mut self) {
        self.phase = Phase::Running;
        self.update = self.installed;
        self.has_result = false;
        for agent in &mut self.agents {
            if agent.is_here() {
                agent.plug = Plug::Rest;
            }
        }
    }

    /// Takes one event of `inband install --json`.
    pub fn event(&mut self, event: &Value) {
        match event["event"].as_str() {
            Some("agent-start") => {
                if let Some(agent) = self.agent(event) {
                    agent.plug = Plug::Working;
                }
            }
            Some("agent") => self.set_agent(event),
            Some("result") => {
                for agent in event["agents"].as_array().into_iter().flatten() {
                    self.set_agent(agent);
                }
                self.has_result = true;
                let failed = self.agents.iter().any(|agent| agent.plug == Plug::Failed);
                self.phase = if failed {
                    Phase::Failed(Failure::Agent)
                } else if event["daemon"] != "running" {
                    Phase::Failed(Failure::Daemon)
                } else if event["ok"] == true {
                    Phase::Done
                } else {
                    Phase::Failed(Failure::Other)
                };
                self.installed = true;
            }
            _ => {}
        }
    }

    /// The uninstaller ended.
    pub fn uninstalled(&mut self, code: Option<i32>) {
        self.phase = match code {
            Some(0) => Phase::Uninstalled,
            Some(code) if EXIT_BUSY.contains(&code) => Phase::UninstallFailed(Failure::Busy),
            _ => Phase::UninstallFailed(Failure::Other),
        };
    }

    /// The installer ended. Without a result, it did not come to the agents.
    pub fn ended(&mut self, code: Option<i32>) {
        if self.phase == Phase::Running {
            let busy = code.is_some_and(|code| EXIT_BUSY.contains(&code));
            self.phase = Phase::Failed(if busy { Failure::Busy } else { Failure::Other });
            for agent in &mut self.agents {
                if agent.plug == Plug::Working {
                    agent.plug = Plug::Rest;
                }
            }
        }
    }

    fn agent(&mut self, event: &Value) -> Option<&mut Agent> {
        self.agents
            .iter_mut()
            .find(|agent| event["agent"] == agent.id)
    }

    fn set_agent(&mut self, event: &Value) {
        let plug = match event["state"].as_str() {
            Some("ready") => Plug::Ready,
            Some("confirm") => Plug::Confirm,
            Some("off") => Plug::Off,
            Some("failed") => Plug::Failed,
            _ => Plug::Absent,
        };
        let reopen = event["reopen"] == true;
        if let Some(agent) = self.agent(event) {
            agent.plug = plug;
            agent.reopen = reopen;
        }
    }

    /// The cords are out of the sockets: the uninstall starts.
    pub fn unplug(&mut self) {
        self.phase = Phase::Uninstalling;
        for agent in &mut self.agents {
            if agent.is_here() {
                agent.plug = Plug::Rest;
            }
        }
    }

    /// The end with something connected.
    #[must_use]
    pub fn has_won(&self) -> bool {
        self.phase == Phase::Done && self.agents.iter().any(Agent::is_connected)
    }

    /// The line is open: the cords go from agent to agent.
    #[must_use]
    pub fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Done | Phase::UninstallAsk)
    }

    /// The pairs of neighbours that the open line connects, by their index.
    #[must_use]
    pub fn links(&self) -> Vec<(usize, usize)> {
        let here: Vec<usize> = (0..self.agents.len())
            .filter(|index| self.agents[*index].is_connected())
            .collect();
        here.windows(2).map(|pair| (pair[0], pair[1])).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn found(ids: &[&str]) -> Value {
        let agents: Vec<Value> = ["claude", "codex", "opencode"]
            .iter()
            .map(|id| json!({ "agent": id, "found": ids.contains(id) }))
            .collect();
        json!({ "agents": agents, "installed": false })
    }

    fn model(ids: &[&str]) -> Model {
        let mut model = Model::new(true);
        model.set_found(&found(ids));
        model.start();
        model
    }

    fn agent(id: &str, state: &str) -> Value {
        json!({ "event": "agent", "agent": id, "state": state, "reopen": state == "ready" })
    }

    #[test]
    fn the_plugs_follow_the_events() {
        let mut model = model(&["claude", "codex"]);
        model.event(&json!({ "event": "agent-start", "agent": "claude" }));
        assert_eq!(model.agents[0].plug, Plug::Working);
        model.event(&agent("claude", "ready"));
        assert!(model.agents[0].is_connected() && model.agents[0].reopen);
        model.event(&agent("codex", "confirm"));
        model.event(&agent("opencode", "absent"));
        assert_eq!(model.agents[2].plug, Plug::Absent);
        model.event(&json!({ "event": "daemon-start" }));
        assert_eq!(model.phase, Phase::Running);
        model.event(&json!({ "event": "result", "ok": true, "daemon": "running",
            "agents": [agent("claude", "ready"), agent("codex", "confirm"), agent("opencode", "absent")] }));
        assert_eq!(model.phase, Phase::Done);
        assert_eq!(model.links(), [(0, 1)]);
        model.ended(Some(0));
        assert_eq!(model.phase, Phase::Done);
    }

    /// An agent where the user turned InBand off is not connected, and nothing failed.
    #[test]
    fn an_agent_that_is_off_is_not_a_failure() {
        let mut model = model(&["claude", "codex", "opencode"]);
        let agents = [
            agent("claude", "ready"),
            agent("codex", "off"),
            agent("opencode", "ready"),
        ];
        model.event(
            &json!({ "event": "result", "ok": true, "daemon": "running", "agents": agents }),
        );
        assert_eq!(model.phase, Phase::Done);
        assert_eq!(model.agents[1].plug, Plug::Off);
        assert_eq!(model.links(), [(0, 2)]);
    }

    #[test]
    fn each_failure_has_its_state() {
        let result = |daemon: &str, state: &str, ok: bool| {
            let mut model = model(&["claude"]);
            model.event(&json!({ "event": "result", "ok": ok, "daemon": daemon, "agents": [agent("claude", state)] }));
            model.phase
        };
        assert_eq!(
            result("running", "failed", false),
            Phase::Failed(Failure::Agent)
        );
        assert_eq!(
            result("stopped", "ready", false),
            Phase::Failed(Failure::Daemon)
        );
        assert_eq!(
            result("running", "ready", false),
            Phase::Failed(Failure::Other)
        );
        for (code, failure) in [
            (Some(7), Failure::Busy),
            (Some(1), Failure::Other),
            (None, Failure::Other),
        ] {
            let mut model = model(&["claude"]);
            model.event(&json!({ "event": "agent-start", "agent": "claude" }));
            model.ended(code);
            assert_eq!(model.phase, Phase::Failed(failure));
            assert_eq!(model.agents[0].plug, Plug::Rest);
            // The retry.
            model.start();
            assert_eq!(model.phase, Phase::Running);
        }
    }

    #[test]
    fn an_uninstall_tells_its_cause() {
        for (code, phase) in [
            (Some(0), Phase::Uninstalled),
            (Some(7), Phase::UninstallFailed(Failure::Busy)),
            (Some(1), Phase::UninstallFailed(Failure::Other)),
            (None, Phase::UninstallFailed(Failure::Other)),
        ] {
            let mut model = model(&["claude"]);
            model.unplug();
            model.uninstalled(code);
            assert_eq!(model.phase, phase);
        }
    }

    #[test]
    fn only_neighbours_are_linked() {
        let mut model = model(&["claude", "codex", "opencode"]);
        for id in ["claude", "opencode"] {
            model.event(&agent(id, "ready"));
        }
        model.event(&agent("codex", "failed"));
        assert_eq!(model.links(), [(0, 2)]);
        model.event(&agent("codex", "ready"));
        assert_eq!(model.links(), [(0, 1), (1, 2)]);
        model.unplug();
        assert!(model.links().is_empty() && !model.is_open());
    }
}
