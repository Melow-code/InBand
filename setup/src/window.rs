//! The window: shows the [`Model`], and runs the [`engine`].

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use slint::winit_030::WinitWindowAccessor as _;
use slint::{ComponentHandle as _, ModelRc, SharedString, VecModel};

use crate::engine::{self, Logs, Message};
use crate::fit::{self, Area, Step};
use crate::model::{Model, Phase, Plug};
use crate::texts::{self, Language};

#[allow(clippy::all, clippy::pedantic, reason = "Slint writes this code")]
mod ui {
    slint::include_modules!();
}
use ui::Row;
pub use ui::SetupWindow;

const TICK: Duration = Duration::from_millis(30);
/// The window settles after the last move or change of its screen.
const SETTLE: Duration = Duration::from_millis(250);
/// The shortest time between two steps that the window shows: a plug needs it to move. With three
/// agents, the steps take under 4 s together, whatever the speed of the install.
const STEP: Duration = Duration::from_millis(340);
/// The horizontal places of the sockets, and how low the cord between two neighbours hangs.
const SOCKETS: [f32; 3] = [96.0, 250.0, 404.0];
const LOW: [f32; 2] = [440.0, 400.0];
const LONG: f32 = 470.0;

struct App {
    model: Model,
    language: Language,
    installed: Option<PathBuf>,
    logs: Logs,
    worker: Option<Receiver<Message>>,
    /// What came from the worker and is not shown yet.
    queue: VecDeque<Message>,
    last_step: Instant,
    after_language: Phase,
    /// The user asked to try again before the last try ended.
    again: bool,
    /// The window was closed: the install ends without it.
    hidden: bool,
}

/// Opens the window, and returns when it is closed. `installed` is the directory of InBand, in the
/// window of an installed InBand.
///
/// # Errors
///
/// Returns an error when this PC cannot show the window.
pub fn run(installed: Option<PathBuf>, uninstall: bool) -> Result<(), slint::PlatformError> {
    open(installed, uninstall, false)
}

/// Says that the program does not work "as administrator".
///
/// # Errors
///
/// As [`run`].
pub fn refuse() -> Result<(), slint::PlatformError> {
    open(None, false, true)
}

fn open(
    installed: Option<PathBuf>,
    uninstall: bool,
    refused: bool,
) -> Result<(), slint::PlatformError> {
    slint::BackendSelector::new()
        .backend_name("winit".to_owned())
        .renderer_name("software".to_owned())
        .select()?;
    let window = SetupWindow::new()?;
    // The refused start has no directory: what it carries tells which program it is.
    let mut model = Model::new(if refused {
        engine::is_embedded()
    } else {
        installed.is_none()
    });
    let system = system_language();
    if uninstall {
        model.set_found(&engine::found());
        for agent in &mut model.agents {
            if agent.is_here() {
                agent.plug = Plug::Ready;
            }
        }
    } else {
        model.set_found(&engine::found());
    }
    let first = if refused {
        Phase::Refused
    } else if uninstall {
        Phase::UninstallAsk
    } else {
        Phase::Start
    };
    model.phase = if system.is_some() {
        first
    } else {
        Phase::Language
    };
    let app = Rc::new(RefCell::new(App {
        model,
        language: system.unwrap_or(Language::English),
        installed,
        logs: Logs::new(),
        worker: None,
        queue: VecDeque::new(),
        last_step: Instant::now(),
        after_language: first,
        again: false,
        hidden: false,
    }));
    #[cfg(feature = "preview")]
    crate::preview::apply(&mut app.borrow_mut().model, &window);
    #[cfg(feature = "preview")]
    if let Some(language) = crate::preview::language() {
        app.borrow_mut().language = language;
    }
    show(&app.borrow(), &window);
    #[cfg(feature = "preview")]
    crate::preview::write_names(&app.borrow().model, app.borrow().language);
    connect(&app, &window);

    let timer = slint::Timer::default();
    let (shown, weak) = (Rc::clone(&app), window.as_weak());
    timer.start(slint::TimerMode::Repeated, TICK, move || {
        if let Some(window) = weak.upgrade() {
            tick(&mut shown.borrow_mut(), &window);
        }
    });
    window.show()?;
    keep_in_place(&window);
    slint::run_event_loop_until_quit()?;
    Ok(())
}

/// The language of Windows, when the window has it.
fn system_language() -> Option<Language> {
    sys_locale::get_locale().and_then(|name| Language::of(&name))
}

/// Where the window was put the last time: the work area and the scale.
type Place = Rc<Cell<Option<(Area, f64)>>>;

/// Keeps the window inside the work area of its screen, also when the scale or the screen changes.
fn keep_in_place(window: &SetupWindow) {
    let place: Place = Rc::default();
    // As soon as there is a window of the system.
    let (weak, first) = (window.as_weak(), Rc::clone(&place));
    let put_first = slint::spawn_local(async move {
        if let Some(window) = weak.upgrade()
            && window.window().winit_window().await.is_ok()
        {
            put(&window, &first);
        }
    });
    if put_first.is_err() {
        // There is no event loop: an event puts it.
        put(window, &place);
    }
    let timer = Rc::new(slint::Timer::default());
    let weak = window.as_weak();
    window.window().on_winit_window_event(move |_, event| {
        use slint::winit_030::winit::event::WindowEvent;
        if place.get().is_none()
            || matches!(
                event,
                WindowEvent::Moved(_)
                    | WindowEvent::Resized(_)
                    | WindowEvent::ScaleFactorChanged { .. }
                    | WindowEvent::Focused(true)
            )
        {
            // Not inside the event.
            let delay = if place.get().is_some() {
                SETTLE
            } else {
                Duration::ZERO
            };
            let (weak, place) = (weak.clone(), Rc::clone(&place));
            timer.start(slint::TimerMode::SingleShot, delay, move || {
                settle(&weak, &place);
            });
        }
        slint::winit_030::EventResult::Propagate
    });
}

/// Puts the window, or looks again later while the user holds it.
fn settle(weak: &slint::Weak<SetupWindow>, place: &Place) {
    let Some(window) = weak.upgrade() else {
        return;
    };
    if put(&window, place) == Some(Step::Wait) {
        let (weak, place) = (weak.clone(), Rc::clone(place));
        slint::Timer::single_shot(SETTLE, move || settle(&weak, &place));
    }
}

/// Gives the window its size for the screen, and puts it in the middle when it is not inside. A
/// window that the user moved on the same screen stays where it is.
fn put(window: &SetupWindow, place: &Place) -> Option<Step> {
    let scale = f64::from(window.window().scale_factor());
    let (step, work) = window.window().with_winit_window(|winit| {
        let work = work_area(&winit.current_monitor()?);
        let target = fit::centered(work, scale);
        let here = winit.outer_position().ok().map(|position| Area {
            x: position.x,
            y: position.y,
            ..target
        });
        let held = crate::windows::is_mouse_held();
        let step = fit::next(place.get(), (work, scale), here, held);
        if let Step::Fit(center) = step {
            place.set(Some((work, scale)));
            if center {
                let position =
                    slint::winit_030::winit::dpi::PhysicalPosition::new(target.x, target.y);
                winit.set_outer_position(position);
            }
        }
        Some((step, work))
    })??;
    if matches!(step, Step::Fit(_)) {
        set_zoom(window, fit::zoom(work, scale));
    }
    Some(step)
}

#[allow(clippy::cast_possible_truncation, reason = "a number from 0.4 to 1")]
fn set_zoom(window: &SetupWindow, zoom: f64) {
    window.set_zoom(zoom as f32);
}

/// The part of a screen that is free for windows.
fn work_area(monitor: &slint::winit_030::winit::monitor::MonitorHandle) -> Area {
    #[cfg(windows)]
    {
        use slint::winit_030::winit::platform::windows::MonitorHandleExtWindows as _;
        if let Some(area) = crate::windows::work_area(monitor.hmonitor()) {
            return area;
        }
    }
    let (origin, size) = (monitor.position(), monitor.size());
    Area {
        x: origin.x,
        y: origin.y,
        width: size.width,
        height: size.height,
    }
}

fn connect(app: &Rc<RefCell<App>>, window: &SetupWindow) {
    let (shown, weak) = (Rc::clone(app), window.as_weak());
    window.on_primary(move || {
        if let Some(window) = weak.upgrade() {
            primary(&mut shown.borrow_mut(), &window);
        }
    });
    let (shown, weak) = (Rc::clone(app), window.as_weak());
    window.on_secondary(move || {
        if let Some(window) = weak.upgrade() {
            secondary(&mut shown.borrow_mut(), &window);
        }
    });
    let shown = Rc::clone(app);
    window.on_details(move || engine::open_details(&shown.borrow().logs));
    let weak = window.as_weak();
    window.on_minimize(move || {
        if let Some(window) = weak.upgrade() {
            window.window().set_minimized(true);
        }
    });
    let weak = window.as_weak();
    window.on_drag(move || {
        if let Some(window) = weak.upgrade() {
            // Without it the window only stays in its place.
            window
                .window()
                .with_winit_window(slint::winit_030::winit::window::Window::drag_window);
        }
    });
    let (shown, weak) = (Rc::clone(app), window.as_weak());
    window.on_close_window(move || {
        if let Some(window) = weak.upgrade() {
            close(&mut shown.borrow_mut(), &window);
        }
    });
    let (shown, weak) = (Rc::clone(app), window.as_weak());
    window.window().on_close_requested(move || {
        if let Some(window) = weak.upgrade() {
            close(&mut shown.borrow_mut(), &window);
        }
        slint::CloseRequestResponse::HideWindow
    });
}

/// Closes the window. An install that runs goes on to its end: half an install would be worse.
fn close(app: &mut App, window: &SetupWindow) {
    if app.worker.is_none() {
        // The event loop always runs here.
        let _ = slint::quit_event_loop();
        return;
    }
    app.hidden = true;
    let _ = window.hide();
}

fn primary(app: &mut App, window: &SetupWindow) {
    match app.model.phase {
        Phase::Language => {
            app.language = Language::French;
            app.model.phase = app.after_language;
        }
        Phase::Start if !app.model.agents.iter().any(crate::model::Agent::is_here) => {
            app.model.set_found(&engine::found());
        }
        Phase::Start | Phase::Failed(_) => start_install(app),
        Phase::UninstallAsk | Phase::UninstallFailed(_) => {
            start_uninstall(app, window.get_checked());
        }
        Phase::Done | Phase::Uninstalled | Phase::Refused => close(app, window),
        Phase::Running | Phase::Uninstalling => {}
    }
    show(app, window);
}

fn secondary(app: &mut App, window: &SetupWindow) {
    match app.model.phase {
        Phase::Language => {
            app.language = Language::English;
            app.model.phase = app.after_language;
        }
        Phase::Start if app.installed.is_some() && app.model.installed => {
            for agent in &mut app.model.agents {
                if agent.is_here() {
                    agent.plug = Plug::Ready;
                }
            }
            app.model.phase = Phase::UninstallAsk;
        }
        _ => close(app, window),
    }
    show(app, window);
}

fn start_install(app: &mut App) {
    app.model.start();
    app.last_step = Instant::now();
    // What the last try still says is not about this one.
    app.queue.clear();
    if app.worker.is_some() {
        app.again = true;
        return;
    }
    app.again = false;
    #[cfg(feature = "preview")]
    if let Some(film) = crate::preview::film() {
        app.worker = Some(film);
        return;
    }
    app.worker = Some(engine::install(
        app.language,
        app.installed.clone(),
        &app.logs,
    ));
}

fn start_uninstall(app: &mut App, purge: bool) {
    let Some(installed) = app.installed.clone().filter(|_| app.worker.is_none()) else {
        return;
    };
    app.model.unplug();
    app.last_step = Instant::now();
    app.worker = Some(engine::uninstall(&installed, purge, &app.logs));
}

/// Takes what the worker sent. After "Try again", the rest of the last try goes away.
fn receive(app: &mut App) {
    let Some(worker) = &app.worker else {
        return;
    };
    loop {
        match worker.try_recv() {
            Ok(message) if !app.again => app.queue.push_back(message),
            Ok(_) => {}
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                app.worker = None;
                return;
            }
        }
    }
}

/// Takes what the worker sent, and shows one step of it at a time.
fn tick(app: &mut App, window: &SetupWindow) {
    receive(app);
    if app.worker.is_none() && app.again {
        start_install(app);
    }
    if app.hidden {
        if app.worker.is_none() {
            let _ = slint::quit_event_loop();
        }
        return;
    }
    if app.last_step.elapsed() < STEP {
        return;
    }
    let Some(message) = app.queue.pop_front() else {
        return;
    };
    app.last_step = Instant::now();
    match message {
        Message::Event(event) => app.model.event(&event),
        Message::Ended(code) if app.model.phase == Phase::Uninstalling => {
            app.model.uninstalled(code);
        }
        Message::Ended(code) => app.model.ended(code),
    }
    show(app, window);
}

fn plug(plug: Plug) -> ui::Plug {
    use ui::Plug as Shown;
    match plug {
        Plug::Absent => Shown::Absent,
        // Off: nothing of it is wrong, and nothing is connected.
        Plug::Rest | Plug::Off => Shown::Rest,
        Plug::Working => Shown::Working,
        Plug::Ready => Shown::Ready,
        Plug::Confirm => Shown::Confirm,
        Plug::Failed => Shown::Failed,
    }
}

/// Where the cords meet: for each agent the place of its first cord, and of its second.
fn meetings(model: &Model) -> [[(f32, f32); 2]; 3] {
    let mut places = [[(0.0, 0.0); 2]; 3];
    let mut count = [0; 3];
    for (index, (left, right)) in model.links().into_iter().enumerate() {
        let low = if right - left > 1 {
            LONG
        } else {
            LOW[index.min(1)]
        };
        let meet = (f32::midpoint(SOCKETS[left], SOCKETS[right]), low);
        for agent in [left, right] {
            places[agent][count[agent]] = meet;
            count[agent] += 1;
        }
    }
    places
}

/// Shows the model.
fn show(app: &App, window: &SetupWindow) {
    let (model, language) = (&app.model, app.language);
    let text = texts::texts(language, model);
    let meetings = meetings(model);
    let agents: Vec<ui::Agent> = model
        .agents
        .iter()
        .zip(meetings)
        .map(|(agent, [first, second])| ui::Agent {
            name: agent.name.into(),
            plug: plug(agent.plug),
            label: texts::label(language, model.phase, agent).into(),
            hint: texts::hint(language).into(),
            meet_x: first.0,
            meet_y: first.1,
            other_x: second.0,
            other_y: second.1,
        })
        .collect();
    let rows: Vec<Row> = text
        .rows
        .iter()
        .map(|(title, text)| Row {
            title: title.into(),
            text: text.into(),
        })
        .collect();
    set_model(window, agents);
    window.set_rows(ModelRc::new(VecModel::from(rows)));
    window.set_open(model.is_open());
    window.set_running(matches!(model.phase, Phase::Running | Phase::Uninstalling));
    window.set_won(model.has_won());
    let links = model.links();
    window.set_link_1_on(!links.is_empty() && model.phase == Phase::Done);
    window.set_link_2_on(links.len() > 1 && model.phase == Phase::Done);
    if let Some((left, right)) = links.first() {
        window.set_one_left(SOCKETS[*left]);
        window.set_one_right(SOCKETS[*right]);
        window.set_one_y(if right - left > 1 { LONG } else { LOW[0] });
    }
    window.set_two_y(LOW[1]);
    let (minimize, close) = texts::window_buttons(language);
    let set = |text: String| SharedString::from(text);
    window.set_minimize_text(set(minimize));
    window.set_close_text(set(close));
    window.set_title_text(set(text.title));
    window.set_body_text(set(text.body));
    window.set_primary_text(set(text.primary));
    window.set_secondary_text(set(text.secondary));
    window.set_check_text(set(text.check));
    window.set_details_text(set(text.details));
}

/// Changes the rows of the model in place: a new model would start the plugs at their end.
fn set_model(window: &SetupWindow, agents: Vec<ui::Agent>) {
    use slint::Model as _;
    let current = window.get_agents();
    if current.row_count() == agents.len() {
        for (index, agent) in agents.into_iter().enumerate() {
            current.set_row_data(index, agent);
        }
    } else {
        window.set_agents(ModelRc::new(VecModel::from(agents)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "Try again" while the last try still ends: its end is not the end of the new one.
    #[test]
    fn the_end_of_the_last_try_does_not_end_the_next() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut app = App {
            model: Model::new(true),
            language: Language::English,
            installed: None,
            logs: Logs::new(),
            worker: Some(receiver),
            queue: VecDeque::from([Message::Ended(Some(1))]),
            last_step: Instant::now(),
            after_language: Phase::Start,
            again: false,
            hidden: false,
        };
        start_install(&mut app);
        assert_eq!(app.model.phase, Phase::Running);
        assert!(app.again && app.queue.is_empty());
        sender.send(Message::Ended(Some(1))).unwrap();
        receive(&mut app);
        assert!(app.worker.is_some() && app.queue.is_empty());
        drop(sender);
        receive(&mut app);
        // Now the next try can start.
        assert!(app.worker.is_none() && app.again && app.queue.is_empty());
        assert_eq!(app.model.phase, Phase::Running);
    }
}
