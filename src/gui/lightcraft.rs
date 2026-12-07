use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::{Value, json};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::dial_motion::{DialMotion, WheelSample};
use crate::Outcome;
use crate::control::Control;
use crate::routing::Action;
use crate::shortcuts::Shortcuts;

const ADJUST_IDLE: Duration = Duration::from_millis(320);
const HUD_LIFETIME: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Workflow {
    Cull,
    Develop,
}

impl Workflow {
    fn tools(self) -> &'static [Tool] {
        match self {
            Self::Cull => &[Tool::Photos, Tool::Zoom],
            Self::Develop => &[
                Tool::Exposure,
                Tool::Contrast,
                Tool::Shadows,
                Tool::Temperature,
                Tool::Zoom,
            ],
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Cull => "Cull",
            Self::Develop => "Develop",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Photos,
    Zoom,
    Exposure,
    Contrast,
    Shadows,
    Temperature,
}

#[derive(Clone, Copy)]
struct Parameter {
    id: &'static str,
    pointer: &'static str,
    increment: f64,
}

impl Tool {
    fn max_gain(self) -> f64 {
        match self {
            Self::Photos => 3.6,
            Self::Zoom => 2.0,
            _ => 2.8,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Photos => "Browse photos",
            Self::Zoom => "Zoom",
            Self::Exposure => "Exposure",
            Self::Contrast => "Contrast",
            Self::Shadows => "Shadows",
            Self::Temperature => "Temperature",
        }
    }

    fn parameter(self) -> Option<Parameter> {
        let (id, pointer, increment) = match self {
            Self::Exposure => ("light.exposure", "/develop/light/exposure", 0.05),
            Self::Contrast => ("light.contrast", "/develop/light/contrast", 1.0),
            Self::Shadows => ("light.shadows", "/develop/light/shadows", 1.0),
            Self::Temperature => ("wb.temp", "/develop/wb/temp", 50.0),
            _ => return None,
        };
        Some(Parameter {
            id,
            pointer,
            increment,
        })
    }

    fn display(self, value: f64) -> String {
        match self {
            Self::Exposure => format!("{value:+.2} EV"),
            Self::Temperature => format!("{value:.0}"),
            _ => format!("{value:+.0}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Feedback {
    pub(super) window: isize,
    pub(super) profile: String,
    pub(super) display: Display,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuKind {
    Profiles,
    Dial,
}

pub(super) fn menu_key(label: &str) -> bool {
    label.eq_ignore_ascii_case("JOG") || label.eq_ignore_ascii_case("STOP_PLAY")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Display {
    Menu {
        kind: MenuKind,
        items: Vec<String>,
        index: usize,
        active: usize,
    },
    Value {
        label: &'static str,
        value: String,
    },
}

pub(super) struct Profiles {
    pub(super) entries: Vec<(usize, String)>,
    pub(super) active: usize,
    pub(super) dial_tool: usize,
    pub(super) acceleration: bool,
}

impl Profiles {
    fn position(&self) -> usize {
        self.entries
            .iter()
            .position(|(id, _)| *id == self.active)
            .unwrap_or(0)
    }

    fn name(&self, fallback: &'static str) -> String {
        self.entries
            .get(self.position())
            .map_or_else(|| fallback.into(), |(_, name)| name.clone())
    }
}

#[derive(Clone, Copy)]
struct Selection {
    kind: MenuKind,
    index: usize,
    count: usize,
    remainder: i64,
}

#[derive(Default)]
struct Menu(Option<Selection>);

impl Menu {
    fn press(&mut self, kind: MenuKind, active: usize, count: usize) -> Option<usize> {
        if let Some(selection) = self.0
            && selection.kind == kind
        {
            self.0 = None;
            return Some(selection.index);
        }
        self.0 = (count > 0).then_some(Selection {
            kind,
            index: active,
            count,
            remainder: 0,
        });
        None
    }

    fn rotate(&mut self, frames: i64) -> bool {
        let Some(selection) = &mut self.0 else {
            return false;
        };
        selection.remainder += frames;
        let steps = selection.remainder / 2;
        selection.remainder %= 2;
        selection.index =
            (selection.index as i64 + steps).rem_euclid(selection.count as i64) as usize;
        true
    }
}

struct Gesture {
    photo: u64,
    updated: Instant,
}

pub(super) struct LightCraft {
    control: Control,
    pid: u32,
    workflow: Workflow,
    shortcuts: Option<Box<Shortcuts>>,
    menu: Menu,
    profiles: Profiles,
    selected_tool: usize,
    pending_profile: Option<usize>,
    motion: DialMotion,
    gesture: Option<Gesture>,
    value: Option<(Instant, String)>,
}

impl LightCraft {
    pub(super) fn new(
        port: u16,
        pid: u32,
        workflow: Workflow,
        shortcuts: Option<Box<Shortcuts>>,
        profiles: Profiles,
    ) -> Self {
        Self {
            control: Control::new("LightCraft", port, None).with_timeout(Duration::from_secs(1)),
            pid,
            workflow,
            shortcuts,
            menu: Menu::default(),
            selected_tool: profiles.dial_tool.min(workflow.tools().len() - 1),
            profiles,
            pending_profile: None,
            motion: DialMotion::default(),
            gesture: None,
            value: None,
        }
    }

    pub(super) fn check_ready(&mut self) -> Result<()> {
        self.control.engine("activity.list", json!({})).map(|_| ())
    }

    fn window(&self) -> Option<isize> {
        let hwnd = unsafe { GetForegroundWindow() };
        let mut pid = 0;
        if !hwnd.is_null() {
            unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        }
        (pid == self.pid).then_some(hwnd as isize)
    }

    pub(super) fn tick(&mut self, connected: bool) -> Result<Option<Feedback>> {
        let Some(window) = self.window().filter(|_| connected) else {
            self.menu.0 = None;
            self.value = None;
            self.motion.reset();
            self.finish(false)?;
            return Ok(None);
        };
        let now = Instant::now();
        if self
            .gesture
            .as_ref()
            .is_some_and(|gesture| now.duration_since(gesture.updated) >= ADJUST_IDLE)
        {
            self.finish(false)?;
        }
        let tools = self.workflow.tools();
        let display = if let Some(choice) = self.menu.0 {
            let (items, active) = match choice.kind {
                MenuKind::Profiles => (
                    self.profiles
                        .entries
                        .iter()
                        .map(|(_, name)| name.clone())
                        .collect(),
                    self.profiles.position(),
                ),
                MenuKind::Dial => (
                    tools.iter().map(|tool| tool.label().to_owned()).collect(),
                    self.selected_tool,
                ),
            };
            Display::Menu {
                kind: choice.kind,
                items,
                index: choice.index,
                active,
            }
        } else if let Some((expires, value)) = &self.value
            && now < *expires
        {
            Display::Value {
                label: tools[self.selected_tool].label(),
                value: value.clone(),
            }
        } else {
            return Ok(None);
        };
        Ok(Some(Feedback {
            window,
            profile: self.profiles.name(self.workflow.label()),
            display,
        }))
    }

    pub(super) fn take_profile_request(&mut self) -> Option<usize> {
        self.pending_profile.take()
    }

    pub(super) fn selected_tool(&self) -> usize {
        self.selected_tool
    }

    pub(super) fn dispatch(&mut self, action: Action, sample: WheelSample) -> Result<Outcome> {
        if self.window().is_none() {
            return Ok(Outcome::Skipped);
        }
        self.input(action, sample)
    }

    fn input(&mut self, action: Action, sample: WheelSample) -> Result<Outcome> {
        if matches!(action, Action::Press(_)) {
            self.motion.reset();
        }
        let tools = self.workflow.tools();
        match action {
            Action::Press(button) if button.name() == Some("JOG") => {
                self.finish(false)?;
                self.value = None;
                if let Some(index) = self.menu.press(
                    MenuKind::Profiles,
                    self.profiles.position(),
                    self.profiles.entries.len(),
                ) {
                    let (profile, _) = &self.profiles.entries[index];
                    if *profile != self.profiles.active {
                        self.pending_profile = Some(*profile);
                    }
                }
            }
            Action::Press(button) if button.name() == Some("STOP_PLAY") => {
                self.finish(false)?;
                self.value = None;
                if let Some(index) =
                    self.menu
                        .press(MenuKind::Dial, self.selected_tool, tools.len())
                {
                    self.selected_tool = index;
                    self.read_tool(tools[index])?;
                }
            }
            Action::Press(button) if button.name() == Some("ESC") && self.menu.0.is_some() => {
                self.menu.0 = None;
                self.value = None;
            }
            Action::Press(button) if button.name() == Some("ESC") && self.gesture.is_some() => {
                self.finish(true)?;
                self.read_tool(tools[self.selected_tool])?;
            }
            Action::Press(_) if self.menu.0.is_some() => {}
            Action::Press(_) => {
                self.finish(false)?;
                return self
                    .shortcuts
                    .as_ref()
                    .map_or(Ok(Outcome::Skipped), |keys| keys.dispatch(action));
            }
            Action::StepFrames(frames) => {
                if !self.menu.rotate(frames) {
                    let tool = tools[self.selected_tool];
                    let frames = if self.profiles.acceleration {
                        self.motion.scale(frames, sample, tool.max_gain())
                    } else {
                        frames
                    };
                    self.turn(tool, frames)?;
                }
            }
        }
        Ok(Outcome::Applied)
    }

    fn turn(&mut self, tool: Tool, frames: i64) -> Result<()> {
        if let Some(parameter) = tool.parameter() {
            return self.adjust(tool, parameter, frames);
        }
        self.finish(false)?;
        let count = frames.unsigned_abs().min(6);
        match tool {
            Tool::Photos => {
                let command = if frames > 0 {
                    "library.next"
                } else {
                    "library.previous"
                };
                for _ in 0..count {
                    self.control.engine(command, json!({}))?;
                }
                self.read_tool(tool)?;
            }
            Tool::Zoom => {
                let id = if frames > 0 {
                    "view.zoomIn"
                } else {
                    "view.zoomOut"
                };
                for _ in 0..count.min(3) {
                    self.control.engine(id, json!({}))?;
                }
                self.read_tool(tool)?;
            }
            _ => unreachable!("parameter tools are handled above"),
        }
        Ok(())
    }

    fn adjust(&mut self, tool: Tool, parameter: Parameter, frames: i64) -> Result<()> {
        let before = self.photo()?;
        let photo = photo_id(&before)?;
        if self.gesture.as_ref().is_some_and(|g| g.photo != photo) {
            self.finish(false)?;
            self.read_tool(tool)?;
            return Ok(());
        }
        if self.gesture.is_none() {
            self.control
                .engine("develop.beginInteraction", json!({ "label": tool.label() }))?;
            self.gesture = Some(Gesture {
                photo,
                updated: Instant::now(),
            });
        }
        let delta = frames.clamp(-20, 20) as f64 * parameter.increment;
        self.control.engine(
            "develop.adjust",
            json!({ "control": parameter.id, "delta": delta }),
        )?;
        if let Some(gesture) = &mut self.gesture {
            gesture.updated = Instant::now();
        }
        self.read_tool(tool)
    }

    fn photo(&mut self) -> Result<Value> {
        self.control.engine("photo.inspect", json!({}))
    }

    fn read_tool(&mut self, tool: Tool) -> Result<()> {
        let value = if let Some(parameter) = tool.parameter() {
            let photo = self.photo()?;
            if self
                .gesture
                .as_ref()
                .is_some_and(|g| photo_id(&photo).ok() != Some(g.photo))
            {
                self.finish(false)?;
            }
            let value = photo
                .pointer(parameter.pointer)
                .and_then(Value::as_f64)
                .with_context(|| format!("Read {} from LightCraft", tool.label()))?;
            tool.display(value)
        } else if tool == Tool::Zoom {
            let view = self.control.request("ui.inspect", json!({}))?;
            zoom_label(&view)
        } else {
            let photo = self.photo()?;
            photo
                .get("name")
                .or_else(|| photo.get("filename"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Photo {}", photo_id(&photo).unwrap_or_default()))
        };
        self.value = Some((Instant::now() + HUD_LIFETIME, value));
        Ok(())
    }

    fn finish(&mut self, cancel: bool) -> Result<()> {
        if self.gesture.take().is_some() {
            let command = if cancel {
                "develop.cancelInteraction"
            } else {
                "develop.endInteraction"
            };
            self.control.engine(command, json!({}))?;
        }
        Ok(())
    }
}

impl Drop for LightCraft {
    fn drop(&mut self) {
        let _ = self.finish(false);
    }
}

fn photo_id(photo: &Value) -> Result<u64> {
    photo
        .get("id")
        .and_then(Value::as_u64)
        .context("LightCraft has no active photo")
}

fn zoom_label(view: &Value) -> String {
    let zoom = &view["ui"]["zoom"];
    if zoom.as_str() == Some("fit") {
        "Fit".into()
    } else if let Some(percent) = zoom.get("percent").and_then(Value::as_f64) {
        format!("{percent:.0}%")
    } else {
        "Photo view".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profiles() -> Profiles {
        Profiles {
            entries: vec![
                (1, "Cull".into()),
                (3, "Develop".into()),
                (7, "Develop 2".into()),
            ],
            active: 3,
            dial_tool: 0,
            acceleration: true,
        }
    }

    #[test]
    fn jog_and_stop_play_operate_separate_menus() {
        use crate::speed_editor::Button;
        let press = |label| Action::Press(Button::named(label).unwrap());
        let mut editor = LightCraft::new(1, 1, Workflow::Develop, None, profiles());
        let sample = WheelSample {
            at: Instant::now(),
            counts: 100_000,
        };
        editor.input(press("STOP_PLAY"), sample).unwrap();
        assert_eq!(editor.menu.0.unwrap().kind, MenuKind::Dial);
        editor.input(Action::StepFrames(4), sample).unwrap();
        assert_eq!(editor.menu.0.unwrap().index, 2);
        editor.input(press("JOG"), sample).unwrap();
        assert_eq!(editor.menu.0.unwrap().kind, MenuKind::Profiles);
        assert_eq!(editor.menu.0.unwrap().index, 1);
        editor.input(Action::StepFrames(-2), sample).unwrap();
        editor.input(press("ESC"), sample).unwrap();
        assert!(editor.menu.0.is_none());
        assert_eq!(editor.take_profile_request(), None);
        assert_eq!(editor.selected_tool(), 0);

        editor.input(press("JOG"), sample).unwrap();
        editor.input(Action::StepFrames(2), sample).unwrap();
        editor.input(press("JOG"), sample).unwrap();
        assert_eq!(editor.take_profile_request(), Some(7));
        assert_eq!(editor.take_profile_request(), None);
    }

    #[test]
    #[ignore = "requires the installed LightCraft desktop app and an interactive Windows session"]
    fn desktop_exposure_and_undo() {
        use crate::speed_editor::Button;
        use std::net::{Ipv4Addr, TcpListener};
        use std::process::{Child, Command};
        use std::thread;

        struct Demo(Child);
        impl Drop for Demo {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let exe = std::env::var_os("SPEED_EDITOR_TEST_LIGHTCRAFT_EXE")
            .expect("set the LightCraft .exe path");
        let temp = tempfile::tempdir().unwrap();
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let demo = Demo(
            Command::new(exe)
                .args(["--memory", "--control", &port.to_string()])
                .env("LIGHTCRAFT_CONFIG_DIR", temp.path())
                .spawn()
                .unwrap(),
        );
        let mut lightcraft =
            LightCraft::new(port, demo.0.id(), Workflow::Develop, None, profiles());
        let deadline = Instant::now() + Duration::from_secs(15);
        let exposure_now = |this: &mut LightCraft| {
            this.photo()?
                .pointer("/develop/light/exposure")
                .and_then(Value::as_f64)
                .context("exposure in the demo photo")
        };
        loop {
            match exposure_now(&mut lightcraft) {
                Ok(value) => {
                    assert_eq!(value, 0.);
                    break;
                }
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(100)),
                Err(error) => panic!("{error:#}"),
            }
        }
        lightcraft.turn(Tool::Exposure, 4).unwrap();
        lightcraft.turn(Tool::Exposure, 3).unwrap();
        assert_eq!(lightcraft.value.as_ref().unwrap().1, "+0.35 EV");
        lightcraft.finish(false).unwrap();
        let history = lightcraft
            .control
            .engine("history.list", json!({}))
            .unwrap();
        assert_eq!(history["history"], json!(["Exposure"]));
        lightcraft.control.engine("edit.undo", json!({})).unwrap();
        assert_eq!(exposure_now(&mut lightcraft).unwrap(), 0.);
        let start = Instant::now();
        for i in 0..5 {
            lightcraft
                .input(
                    Action::StepFrames(1),
                    WheelSample {
                        at: start + Duration::from_millis(25 * i),
                        counts: 100_000,
                    },
                )
                .unwrap();
        }
        let accelerated = exposure_now(&mut lightcraft).unwrap();
        assert!(accelerated > 0.25);
        lightcraft.finish(false).unwrap();
        lightcraft.control.engine("edit.undo", json!({})).unwrap();
        assert_eq!(exposure_now(&mut lightcraft).unwrap(), 0.);

        lightcraft.turn(Tool::Temperature, 1).unwrap();
        assert_eq!(lightcraft.value.as_ref().unwrap().1, "6550");
        lightcraft.finish(true).unwrap();
        assert_eq!(lightcraft.photo().unwrap()["develop"]["wb"]["temp"], 6500.);
        lightcraft
            .control
            .request("ui.set", json!({"view": "detail"}))
            .unwrap();
        let press = |label| Action::Press(Button::named(label).unwrap());
        let sample = WheelSample {
            at: Instant::now(),
            counts: 100_000,
        };
        lightcraft.input(press("STOP_PLAY"), sample).unwrap();
        lightcraft.input(Action::StepFrames(-2), sample).unwrap();
        assert_eq!(
            lightcraft.control.request("ui.inspect", json!({})).unwrap()["ui"]["zoom"],
            "fit"
        );
        lightcraft.input(press("STOP_PLAY"), sample).unwrap();
        assert_eq!(lightcraft.selected_tool(), 4);
        lightcraft.input(Action::StepFrames(1), sample).unwrap();
        let view = lightcraft.control.request("ui.inspect", json!({})).unwrap();
        let percent = view["ui"]["zoom"]["percent"].as_f64().unwrap();
        assert_eq!(
            lightcraft.value.as_ref().unwrap().1,
            format!("{percent:.0}%")
        );
    }
}
