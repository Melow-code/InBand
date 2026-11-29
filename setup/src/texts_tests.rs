use skrifa::instance::{Location, Size};
use skrifa::{FontRef, MetadataProvider as _};

use super::*;

const DISPLAY: &[u8] = include_bytes!("../fonts/RedHatDisplay.ttf");
const TEXT: &[u8] = include_bytes!("../fonts/RedHatText.ttf");
/// The columns of the window, in ui/window.slint.
const COLUMN: f32 = 290.0;
const CARD: f32 = COLUMN - 2.0 * 16.0;
const CHECK: f32 = COLUMN - 34.0;
const BUTTONS: f32 = 310.0;
const SOCKET: f32 = 142.0;
/// From the title to the buttons, less the room between.
const COLUMN_HEIGHT: f32 = 350.0;

/// A text style of the window.
struct Style {
    font: &'static [u8],
    size: f32,
    weight: f32,
    spacing: f32,
    line: f32,
}

const TITLE: Style = Style {
    font: DISPLAY,
    size: 43.0,
    weight: 900.0,
    spacing: -1.2,
    line: 1.02,
};
const BODY: Style = text(16.5, 500.0);
const ROW_TITLE: Style = Style {
    font: DISPLAY,
    size: 16.0,
    weight: 800.0,
    spacing: 0.0,
    line: 1.0,
};
const ROW: Style = text(15.0, 500.0);
const CHECK_TEXT: Style = text(15.5, 420.0);

const fn text(size: f32, weight: f32) -> Style {
    Style {
        font: TEXT,
        size,
        weight,
        spacing: 0.0,
        line: 1.0,
    }
}

impl Style {
    fn location(&self, font: &FontRef<'_>) -> Location {
        font.axes().location([("wght", self.weight)])
    }

    /// The width of a text on one line. Without kerning, which makes it narrower as a rule.
    fn width(&self, text: &str) -> f32 {
        let font = FontRef::new(self.font).unwrap();
        let location = self.location(&font);
        let glyphs = font.glyph_metrics(Size::new(self.size), &location);
        let map = font.charmap();
        text.chars()
            .map(|c| {
                let glyph = map.map(c).unwrap_or_else(|| panic!("no glyph for {c:?}"));
                glyphs.advance_width(glyph).unwrap() + self.spacing
            })
            .sum()
    }

    fn line_height(&self) -> f32 {
        let font = FontRef::new(self.font).unwrap();
        let metrics = font.metrics(Size::new(self.size), &self.location(&font));
        (metrics.ascent - metrics.descent + metrics.leading) * self.line
    }

    /// The height of a text that is broken between its words. Fails on a word that is too wide.
    fn height(&self, text: &str, width: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let mut lines = 0.0;
        for paragraph in text.split('\n') {
            let mut line = String::new();
            lines += 1.0;
            for word in paragraph.split(' ') {
                assert!(
                    self.width(word) <= width,
                    "{word:?} of {text:?} is {} wide, its column {width}",
                    self.width(word)
                );
                let longer = if line.is_empty() {
                    word.to_owned()
                } else {
                    format!("{line} {word}")
                };
                if self.width(&longer) <= width {
                    line = longer;
                } else {
                    lines += 1.0;
                    word.clone_into(&mut line);
                }
            }
        }
        lines * self.line_height()
    }
}

/// Every state of the window, with every state of the agents.
fn models() -> Vec<Model> {
    use crate::model::Plug::{Absent, Confirm, Failed, Off, Ready, Rest, Working};
    let failures = [
        Failure::Agent,
        Failure::Daemon,
        Failure::Busy,
        Failure::Other,
    ];
    let mut phases = vec![
        Phase::Language,
        Phase::Refused,
        Phase::Start,
        Phase::Running,
        Phase::Done,
        Phase::UninstallAsk,
        Phase::Uninstalling,
        Phase::Uninstalled,
    ];
    phases.extend(failures.map(Phase::Failed));
    phases.extend(failures.map(Phase::UninstallFailed));
    let plugs = [Absent, Rest, Working, Ready, Confirm, Off, Failed];
    let mut models = Vec::new();
    for phase in phases {
        for number in 0..plugs.len().pow(3) {
            for flags in 0..8 {
                let mut model = Model::new(flags & 1 != 0);
                model.phase = phase;
                model.installed = flags & 2 != 0;
                model.update = model.installed;
                let mut rest = number;
                for agent in &mut model.agents {
                    agent.plug = plugs[rest % plugs.len()];
                    // One that does not run needs no reopen.
                    agent.reopen = flags & 4 != 0 && agent.id != "opencode";
                    rest /= plugs.len();
                }
                models.push(model);
            }
        }
    }
    models
}

/// A hyphen can break a line, but a word must not: no word of any text is wider than its column, the
/// texts fit in their place, and the buttons stand on one line.
#[test]
fn every_text_fits_in_its_place() {
    let mut seen = std::collections::HashSet::new();
    for language in [Language::French, Language::English] {
        for model in models() {
            let shown = texts(language, &model);
            if !seen.insert((format!("{shown:?}"), model.has_won())) {
                continue;
            }
            let in_card = model.has_won();
            let width = if in_card { CARD } else { COLUMN };
            let mut heights = vec![TITLE.height(&shown.title, COLUMN)];
            heights.push(BODY.height(&shown.body, COLUMN));
            let mut rows = if in_card { 32.0 } else { 0.0 };
            for (index, (title, text)) in shown.rows.iter().enumerate() {
                rows += ROW_TITLE.height(title, width) + ROW.height(text, width);
                rows += if index > 0 { 11.0 } else { 0.0 };
            }
            heights.push(if shown.rows.is_empty() { 0.0 } else { rows });
            heights.push(CHECK_TEXT.height(&shown.check, CHECK));
            heights.retain(|height| *height > 0.0);
            let between = 16.0 * f32::from(u16::try_from(heights.len() - 1).unwrap());
            let height = heights.iter().sum::<f32>() + between;
            assert!(height <= COLUMN_HEIGHT, "{height}: {shown:?}");

            let primary = Style {
                size: 18.0,
                ..ROW_TITLE
            };
            let link = Style {
                size: 16.0,
                weight: 600.0,
                ..ROW_TITLE
            };
            let mut widths = vec![primary.width(&shown.primary) + 56.0];
            for button in [&shown.secondary, &shown.details] {
                if !button.is_empty() {
                    widths.push(link.width(button) + 4.0 + 22.0);
                }
            }
            assert!(widths.iter().sum::<f32>() <= BUTTONS, "{shown:?}");
        }
    }
    assert!(seen.len() > 60, "{}", seen.len());
    let name = Style {
        size: 18.0,
        spacing: -0.3,
        ..ROW_TITLE
    };
    for agent in Model::new(true).agents {
        assert!(name.width(agent.name) < SOCKET - 8.0, "{}", agent.name);
    }
}

/// The measure finds a word that is too wide: the first title of the refused start was.
#[test]
#[should_panic(expected = "administrateur")]
fn a_word_that_is_too_wide_is_found() {
    TITLE.height("Sans administrateur.", COLUMN);
}

/// Each state has a name for each control and each agent, and no two controls have the same one.
#[test]
fn every_control_has_its_own_name() {
    for language in [Language::French, Language::English] {
        for model in models() {
            let names = names(language, &model);
            assert!(names.iter().all(|(_, name)| !name.trim().is_empty()));
            let of = |kind: &str| -> Vec<&String> {
                names
                    .iter()
                    .filter(|(other, _)| *other == kind)
                    .map(|(_, name)| name)
                    .collect()
            };
            let mut controls = of("Button");
            controls.extend(of("CheckBox"));
            let count = controls.len();
            controls.sort();
            controls.dedup();
            assert_eq!(controls.len(), count, "{names:?}");
            // The two of the window, and one at least to go on, unless the work runs.
            let works = matches!(model.phase, Phase::Running | Phase::Uninstalling);
            assert!(count >= if works { 2 } else { 3 }, "{names:?}");
            assert_eq!(of("Image").len(), 3);
            assert_eq!(
                of("CheckBox").len(),
                usize::from(model.phase == Phase::UninstallAsk)
            );
            for (agent, image) in model.agents.iter().zip(of("Image")) {
                assert!(image.starts_with(agent.name) && image.len() > agent.name.len() + 2);
            }
        }
    }
}

#[test]
fn the_language_of_windows_is_followed() {
    assert_eq!(Language::of("fr-CA"), Some(Language::French));
    assert_eq!(Language::of("en_US"), Some(Language::English));
    assert_eq!(Language::of("de-DE"), None);
}

#[test]
fn a_start_as_administrator_gets_one_sentence_and_no_way_on() {
    for has_engine in [true, false] {
        let mut model = Model::new(has_engine);
        model.phase = Phase::Refused;
        for language in [Language::French, Language::English] {
            let texts = texts(language, &model);
            assert_eq!(texts.body.matches('.').count(), 1);
            // The window of an installed InBand is not the setup.
            assert_eq!(texts.body.contains("InBand-Setup"), has_engine);
            assert_ne!(texts.primary, "");
            assert_eq!((texts.secondary.as_str(), texts.details.as_str()), ("", ""));
        }
    }
}

/// The title of the end and the pink are for what is connected now.
#[test]
fn the_end_says_no_more_than_what_is_true() {
    use crate::model::Plug::{Absent, Confirm, Off, Ready};
    for (plugs, reopen, french, won) in [
        ([Ready, Ready, Ready], false, "Ils se parlent.", true),
        ([Ready, Off, Ready], false, "Ils se parlent.", true),
        ([Ready, Ready, Ready], true, "C’est branché.", true),
        ([Ready, Confirm, Ready], false, "C’est branché.", true),
        ([Ready, Absent, Absent], false, "C’est branché.", true),
        ([Ready, Off, Absent], false, "C’est branché.", true),
        ([Absent, Off, Absent], false, "Installé.", false),
        ([Absent; 3], false, "Installé.", false),
    ] {
        let mut model = Model::new(true);
        model.phase = Phase::Done;
        for (agent, plug) in model.agents.iter_mut().zip(plugs) {
            agent.plug = plug;
            agent.reopen = reopen;
        }
        assert_eq!(texts(Language::French, &model).title, french, "{plugs:?}");
        assert_eq!(model.has_won(), won, "{plugs:?}");
    }
}

/// More than one agent in a row: no text in it speaks of one.
#[test]
fn a_row_of_more_agents_has_a_plural() {
    use crate::model::Plug::{Confirm, Failed, Off, Ready};
    for plug in [Ready, Confirm, Off, Failed] {
        for reopen in [false, true] {
            let mut model = Model::new(true);
            model.phase = Phase::Done;
            for agent in &mut model.agents {
                agent.plug = plug;
                agent.reopen = reopen;
            }
            for (language, single) in [
                (
                    Language::French,
                    vec![" il ", "-le ", "-le,", "-le.", " son ", "branché "],
                ),
                (Language::English, vec![" it ", " it:", " it."]),
            ] {
                let rows = texts(language, &model).rows;
                assert_eq!(rows.len(), 1);
                let text = format!(" {} ", rows[0].1);
                // "il reste désactivé" is InBand.
                let text = text
                    .replace(": il reste désactivé", "")
                    .replace(": it stays off", "");
                for word in single {
                    assert!(!text.contains(word), "{word:?} in {text:?}");
                }
            }
        }
    }
}

/// The title of a failure says what is connected, and the row has the name.
#[test]
fn the_title_of_a_failure_says_what_is_connected() {
    let mut model = Model::new(true);
    model.phase = Phase::Failed(Failure::Agent);
    for agent in &mut model.agents {
        agent.plug = Plug::Ready;
    }
    model.agents[1].plug = Plug::Failed;
    let english = texts(Language::English, &model);
    assert_eq!(english.title, "Not all connected.");
    assert!(
        english
            .rows
            .iter()
            .any(|(name, text)| name == "Codex" && text == "Not connected: see the details.")
    );
    assert_eq!(texts(Language::French, &model).title, "Pas tous branchés.");
    model.agents[0].plug = Plug::Absent;
    model.agents[2].plug = Plug::Failed;
    assert_eq!(texts(Language::English, &model).title, "Not connected.");
    model.agents[2].plug = Plug::Ready;
    // An uninstall of an agent that is off does not call it ready.
    let agent = &model.agents[2];
    assert_eq!(
        label(Language::English, Phase::UninstallAsk, agent),
        "OpenCode, on this PC"
    );
    assert_eq!(
        label(Language::English, Phase::Done, agent),
        "OpenCode, ready"
    );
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
