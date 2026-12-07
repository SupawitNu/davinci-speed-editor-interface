mod audio_input;
mod dial_motion;
mod lightcraft;
mod live;
mod overlay;
mod profiles;
mod soundboard;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use anyhow::Result;
use gpui::{
    App, Application, Bounds, Context, Div, ElementId, FocusHandle, FontWeight, KeyDownEvent,
    MouseButton, Pixels, SharedString, Stateful, TitlebarOptions, Window, WindowBounds,
    WindowOptions, canvas, div, prelude::*, px, relative, rgb, size,
};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};

use crate::filmcraft::FilmCraftCommand;
use crate::shortcuts::validate_chord;
use crate::speed_editor::button_names;
use audio_input::InputSelection;
use lightcraft::menu_key;
use live::{FilmCraftSession, LightCraftSession, Mode, Runtime, Status, Target};
use overlay::Overlay;
use profiles::{Binding, Bindings, Output, Profile, SENSITIVITY_RANGE, Settings, Template};
use soundboard::{STOP_BUTTON, Soundboard, send_test_tone};

const BACKGROUND: u32 = 0x14181c;
const SIDEBAR: u32 = 0x191e23;
const PANEL: u32 = 0x1d2329;
const LINE: u32 = 0x323c44;
const FIELD: u32 = 0x232b32;
const TEXT: u32 = 0xe7edee;
const MUTED: u32 = 0xa0adb5;
const ACCENT: u32 = 0x88ebc5;
const ACCENT_BG: u32 = 0x23433b;
const WARN: u32 = 0xf0bc91;
const VB_CABLE_PAGE: &str = "https://vb-audio.com/Cable/";

pub fn run() -> Result<()> {
    let file = profiles::settings_file()?;
    let startup_error = Rc::new(RefCell::new(None));
    let error = Rc::clone(&startup_error);
    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1140.), px(748.)), cx);
        let opened = cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Speed Editor Bridge".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(960.), px(615.))),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| Dashboard::new(file, cx)),
        );
        match opened {
            Ok(window) => {
                let main = window.window_id();
                cx.on_window_closed(move |cx| {
                    if !cx.windows().iter().any(|window| window.window_id() == main) {
                        cx.quit();
                    }
                })
                .detach();
                cx.activate(true);
            }
            Err(reason) => {
                *error.borrow_mut() = Some(reason);
                cx.quit();
            }
        }
    });
    startup_error.borrow_mut().take().map_or(Ok(()), Err)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    Device { row: Option<usize>, after: u64 },
    Keyboard(ShortcutField),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShortcutField {
    Row(usize),
    Forward,
    Backward,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Button(Option<usize>),
    Command(usize),
    AudioInput,
}

struct DialogParent<'a>(&'a Window);

impl HasWindowHandle for DialogParent<'_> {
    fn window_handle(&self) -> std::result::Result<WindowHandle<'_>, HandleError> {
        HasWindowHandle::window_handle(self.0)
    }
}

impl HasDisplayHandle for DialogParent<'_> {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        // GPUI 0.2.2 does not implement display_handle on Windows.
        Ok(DisplayHandle::windows())
    }
}

struct Dashboard {
    settings: Settings,
    saved: Settings,
    file: PathBuf,
    runtime: Runtime,
    status: Status,
    filmcraft: FilmCraftSession,
    lightcraft: LightCraftSession,
    overlay: Overlay,
    capture: Option<Capture>,
    picker: Option<Picker>,
    audio_inputs: Option<Result<Vec<InputSelection>, String>>,
    audio_scan: Option<gpui::Task<()>>,
    testing_input: bool,
    message: Option<(String, bool)>,
    focus: FocusHandle,
    slider_bounds: Rc<Cell<Bounds<Pixels>>>,
    dragging_slider: bool,
}

impl Dashboard {
    fn new(file: PathBuf, cx: &mut Context<Self>) -> Self {
        let (settings, message) = match Settings::load(&file) {
            Ok(settings) => (settings, None),
            Err(error) => (Settings::default(), Some((format!("{error:#}"), true))),
        };
        let timer = cx.background_executor().clone();
        cx.spawn(async move |dashboard, cx| {
            loop {
                timer.timer(Duration::from_millis(65)).await;
                if dashboard
                    .update(cx, |this, cx| {
                        this.refresh_live();
                        if let Err(error) = this.overlay.sync(this.status.dial.as_ref(), cx) {
                            this.message = Some((format!("Dial display: {error:#}"), true));
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let mut dashboard = Self {
            saved: settings.clone(),
            settings,
            file,
            runtime: Runtime::new(),
            status: Status::default(),
            filmcraft: FilmCraftSession::default(),
            lightcraft: LightCraftSession::default(),
            overlay: Overlay::default(),
            capture: None,
            picker: None,
            audio_inputs: None,
            audio_scan: None,
            testing_input: false,
            message,
            focus: cx.focus_handle(),
            slider_bounds: Rc::new(Cell::new(Bounds::default())),
            dragging_slider: false,
        };
        dashboard.scan_audio_inputs(cx);
        dashboard
    }

    fn selected(&self) -> &Profile {
        &self.settings.profiles[self.settings.selected]
    }

    fn selected_mut(&mut self) -> &mut Profile {
        &mut self.settings.profiles[self.settings.selected]
    }

    fn is_dirty(&self) -> bool {
        self.settings != self.saved
    }

    fn pause(&mut self) {
        let volume = self.runtime.pause();
        self.sync_soundboard_volume(volume);
        self.status = self.runtime.status();
    }

    fn sync_soundboard_volume(&mut self, current: Option<u8>) {
        if let Some(current) = current
            && let Output::Soundboard { volume, .. } = &mut self.selected_mut().output
        {
            *volume = current;
        }
    }

    fn edited(&mut self) {
        self.pause();
        self.message = None;
    }

    fn activate(&mut self) -> Result<()> {
        let selected = self.selected();
        let bindings = selected.compile()?;
        let (counts, invert, path) = (
            selected.counts_per_step(),
            selected.invert,
            selected.path.clone(),
        );
        let target = match bindings {
            Bindings::Native(commands) => Target::FilmCraft {
                client: self.filmcraft.connect(&path)?,
                commands,
            },
            Bindings::Shortcuts(shortcuts) => Target::Shortcuts(shortcuts),
            Bindings::Sounds(sounds) => Target::Soundboard(Box::new(Soundboard::new(sounds))),
            Bindings::Light { workflow, keys } => {
                let profiles = self.settings.light_profiles();
                Target::LightCraft(Box::new(
                    self.lightcraft.connect(&path, workflow, keys, profiles)?,
                ))
            }
        };
        self.runtime.start(target, counts, invert)?;
        self.status = self.runtime.status();
        Ok(())
    }

    fn select_audio_input(&mut self, input: InputSelection) {
        self.picker = None;
        if let Output::Soundboard {
            input: selected, ..
        } = &mut self.selected_mut().output
            && selected.as_ref() != Some(&input)
        {
            *selected = Some(input);
            self.edited();
        }
    }

    fn scan_audio_inputs(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.selected().output, Output::Soundboard { .. }) {
            return;
        }
        self.audio_inputs = None;
        let scan = cx
            .background_executor()
            .spawn(async { InputSelection::list().map_err(|error| format!("{error:#}")) });
        self.audio_scan = Some(cx.spawn(async move |dashboard, cx| {
            let result = scan.await;
            let _ = dashboard.update(cx, |this, cx| {
                this.audio_inputs = Some(result);
                cx.notify();
            });
        }));
    }

    fn test_audio_input(&mut self, input: InputSelection, cx: &mut Context<Self>) {
        if self.testing_input {
            return;
        }
        self.testing_input = true;
        self.message = None;
        let test_input = input.clone();
        let probe = cx.background_executor().spawn(async move {
            send_test_tone(&test_input).map_err(|error| format!("{error:#}"))
        });
        cx.spawn(async move |dashboard, cx| {
            let result = probe.await;
            let _ = dashboard.update(cx, |this, cx| {
                this.testing_input = false;
                if let Output::Soundboard {
                    input: Some(active),
                    ..
                } = &this.selected().output
                    && active.id == input.id
                {
                    this.message = Some(match result {
                        Ok(()) => (
                            "Test tone sent. Check the input meter in the receiving app.".into(),
                            false,
                        ),
                        Err(error) => (error, true),
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self) -> Result<()> {
        self.sync_soundboard_volume(self.runtime.status().soundboard_volume);
        self.settings.save(&self.file)?;
        self.saved = self.settings.clone();
        self.message = Some(("Profiles saved".into(), false));
        Ok(())
    }

    fn choose_program(&self, add: bool, window: &Window, cx: &Context<Self>) {
        let selected = self.settings.selected;
        let current = &self.selected().path;
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(if add {
                "Add a program"
            } else {
                "Locate program"
            })
            .add_filter("Windows application", &["exe"]);
        if let Some(directory) = current.parent().filter(|path| path.is_dir()) {
            dialog = dialog.set_directory(directory);
        }
        Self::pick_file(dialog, window, cx, move |this, path| {
            if add || this.settings.selected == selected {
                this.set_program(add, path);
            }
        });
    }

    fn set_program(&mut self, add: bool, path: PathBuf) {
        self.capture = None;
        self.picker = None;
        self.edited();
        if add {
            if let Some(index) = self
                .settings
                .profiles
                .iter()
                .position(|profile| profile.path == path)
            {
                self.settings.selected = index;
            } else {
                self.settings.profiles.push(Profile::new(path));
                self.settings.selected = self.settings.profiles.len() - 1;
            }
        } else {
            self.selected_mut().path = path;
        }
    }

    fn refresh_live(&mut self) {
        let (status, profile_request) = self.runtime.poll();
        self.sync_soundboard_volume(status.soundboard_volume);
        self.status = status;
        if let Some(tool) = self.status.dial_tool {
            self.selected_mut().dial_tool = tool;
        }
        if let Some(profile) = profile_request {
            let previous = self.settings.selected;
            self.settings.selected = profile;
            self.capture = None;
            self.picker = None;
            self.message = None;
            if let Err(error) = self.activate() {
                self.settings.selected = previous;
                let resume = self.activate();
                let mut message = format!("Switch profile: {error:#}");
                if let Err(error) = resume {
                    message.push_str(&format!("\nResume previous profile: {error:#}"));
                }
                self.message = Some((message, true));
            }
        }
        let Some(Capture::Device { row, after }) = self.capture else {
            return;
        };
        let Some((counter, button)) = self
            .status
            .last_button
            .filter(|(counter, _)| *counter > after)
        else {
            return;
        };
        self.capture = Some(Capture::Device {
            row,
            after: counter,
        });
        if let Some(name) = button.name() {
            self.assign_button(row, name);
        }
    }

    fn reserved_button(&self, button: &str) -> bool {
        if matches!(self.selected().output, Output::Soundboard { .. }) {
            button == STOP_BUTTON
        } else {
            self.selected().light_workflow().is_some() && menu_key(button)
        }
    }

    fn assign_button(&mut self, row: Option<usize>, button: &str) {
        if self.reserved_button(button) {
            self.message = Some((
                if matches!(self.selected().output, Output::Soundboard { .. }) {
                    "STOP/PLAY stops all clips."
                } else {
                    "JOG selects profiles. STOP/PLAY selects dial tools."
                }
                .into(),
                true,
            ));
            return;
        }
        if mapping_buttons(&self.selected().output)
            .iter()
            .enumerate()
            .any(|(index, current)| Some(index) != row && *current == button)
        {
            self.message = Some((
                format!("{button} is already mapped. Choose another button."),
                true,
            ));
            return;
        }
        self.capture = None;
        self.picker = match (&mut self.selected_mut().output, row) {
            (Output::FilmCraft { bindings }, row) => {
                assign_binding(bindings, row, button, None);
                row.is_none().then_some(Picker::Command(0))
            }
            (Output::Shortcuts { bindings, .. }, row) => {
                assign_binding(bindings, row, button, String::new());
                None
            }
            (Output::Soundboard { bindings, .. }, row) => {
                assign_binding(bindings, row, button, None);
                None
            }
        };
        self.edited();
    }

    fn add_mapping(&mut self) {
        if self.picker == Some(Picker::Button(None)) {
            self.picker = None;
            self.capture = None;
            self.message = None;
            return;
        }
        let assigned = mapping_buttons(&self.selected().output);
        if !button_names()
            .any(|button| !self.reserved_button(button) && !assigned.contains(&button))
        {
            return;
        }
        self.edited();
        self.capture = Some(Capture::Device {
            row: None,
            after: self.status.last_button.map_or(0, |(id, _)| id),
        });
        self.picker = Some(Picker::Button(None));
    }

    fn remove_mapping(&mut self, row: usize) {
        match &mut self.selected_mut().output {
            Output::FilmCraft { bindings } => {
                bindings.remove(row);
            }
            Output::Shortcuts { bindings, .. } => {
                bindings.remove(row);
            }
            Output::Soundboard { bindings, .. } => {
                bindings.remove(row);
            }
        }
        self.capture = None;
        self.picker = None;
        self.edited();
    }

    fn choose_sound(&self, row: usize, window: &Window, cx: &Context<Self>) {
        let selected = self.settings.selected;
        let Output::Soundboard { bindings, .. } = &self.selected().output else {
            return;
        };
        let clip = bindings[row].command.as_deref();
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title("Choose an audio clip")
            .add_filter("Audio clips", &["wav", "mp3", "flac", "ogg"]);
        if let Some(directory) = clip.and_then(std::path::Path::parent) {
            dialog = dialog.set_directory(directory);
        }
        Self::pick_file(dialog, window, cx, move |this, path| {
            if this.settings.selected == selected
                && let Output::Soundboard { bindings, .. } = &mut this.selected_mut().output
                && let Some(binding) = bindings.get_mut(row)
                && binding.command.as_ref() != Some(&path)
            {
                binding.command = Some(path);
                this.capture = None;
                this.picker = None;
                this.edited();
            }
        });
    }

    fn pick_file(
        dialog: rfd::AsyncFileDialog,
        window: &Window,
        cx: &Context<Self>,
        on_pick: impl FnOnce(&mut Self, PathBuf) + 'static,
    ) {
        let dialog = dialog.set_parent(&DialogParent(window));
        cx.spawn(async move |dashboard, cx| {
            if let Some(file) = dialog.pick_file().await {
                let path = file.path().to_owned();
                let _ = dashboard.update(cx, |this, cx| {
                    on_pick(this, path);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn record_key(&mut self, event: &KeyDownEvent) {
        let Some(Capture::Keyboard(field)) = self.capture else {
            return;
        };
        let key = event.keystroke.key.as_str();
        let name = match key {
            "ctrl" | "control" | "shift" | "alt" | "win" | "meta" => return,
            "page_up" => "PageUp".to_owned(),
            "page_down" => "PageDown".to_owned(),
            "=" | "+" => "Equals".to_owned(),
            "-" => "Minus".to_owned(),
            "," => "Comma".to_owned(),
            "." => "Period".to_owned(),
            "[" => "LeftBracket".to_owned(),
            "]" => "RightBracket".to_owned(),
            ";" => "Semicolon".to_owned(),
            "/" => "Slash".to_owned(),
            "\\" => "Backslash".to_owned(),
            "'" => "Apostrophe".to_owned(),
            "`" => "Grave".to_owned(),
            other => other.to_ascii_uppercase(),
        };
        let modifiers = event.keystroke.modifiers;
        let mut parts = Vec::new();
        for (held, label) in [
            (modifiers.control, "Ctrl"),
            (modifiers.alt, "Alt"),
            (modifiers.shift, "Shift"),
            (modifiers.platform, "Win"),
        ] {
            if held {
                parts.push(label);
            }
        }
        parts.push(&name);
        let chord = parts.join("+");
        if let Err(error) = validate_chord(&chord) {
            self.message = Some((format!("Try another shortcut. {error:#}"), true));
            return;
        }
        self.set_shortcut(field, chord);
    }

    fn set_shortcut(&mut self, field: ShortcutField, chord: String) {
        if let Output::Shortcuts {
            bindings,
            jog_forward,
            jog_backward,
        } = &mut self.selected_mut().output
        {
            *match field {
                ShortcutField::Row(row) => &mut bindings[row].command,
                ShortcutField::Forward => jog_forward,
                ShortcutField::Backward => jog_backward,
            } = chord;
            self.capture = None;
            self.edited();
        }
    }

    fn adjust_sensitivity(&mut self, value: u32) {
        let value = value.clamp(*SENSITIVITY_RANGE.start(), *SENSITIVITY_RANGE.end());
        if value != self.selected().sensitivity {
            self.selected_mut().sensitivity = value;
            self.edited();
        }
    }

    fn sensitivity_at(&mut self, x: Pixels) {
        let bounds = self.slider_bounds.get();
        if bounds.size.width <= px(0.) {
            return;
        }
        let position = ((x - bounds.origin.x) / bounds.size.width).clamp(0., 1.);
        self.adjust_sensitivity((10. + position * 390.).round() as u32);
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let program_items = self
            .settings
            .profiles
            .iter()
            .enumerate()
            .map(|(index, profile)| {
                let active = index == self.settings.selected;
                let detail = match profile.template {
                    Some(Template::Film) => "Timeline editing",
                    Some(Template::Light | Template::LightDevelop) => "LightCraft",
                    Some(Template::Photo) => "Canvas editing",
                    Some(Template::Soundboard) => "Audio clips",
                    None => "Windows shortcuts",
                };
                div()
                    .id(("program", index))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if active { 0x386357 } else { SIDEBAR }))
                    .bg(rgb(if active { ACCENT_BG } else { SIDEBAR }))
                    .hover(|item| item.bg(rgb(if active { ACCENT_BG } else { FIELD })))
                    .cursor_pointer()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(profile.name().to_owned()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if active { ACCENT } else { MUTED }))
                            .child(
                                if profile.label.is_some() {
                                    profile.program_name()
                                } else {
                                    detail
                                }
                                .to_owned(),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.settings.selected != index {
                            this.pause();
                            this.settings.selected = index;
                            this.capture = None;
                            this.picker = None;
                            this.message = None;
                            this.scan_audio_inputs(cx);
                            cx.notify();
                        }
                    }))
            })
            .collect::<Vec<_>>();
        col()
            .w(px(206.))
            .min_w(px(206.))
            .min_h_0()
            .border_r_1()
            .border_color(rgb(LINE))
            .bg(rgb(SIDEBAR))
            .p_4()
            .gap_4()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Programs & profiles"),
            )
            .child(
                col()
                    .gap_1()
                    .min_h_0()
                    .id("programs")
                    .overflow_y_scroll()
                    .children(program_items),
            )
            .child(button("add-program", "+ Add program").on_click(cx.listener(
                |this, _, window, cx| {
                    this.choose_program(true, window, cx);
                },
            )))
            .child(
                button("duplicate-profile", "Duplicate profile").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.capture = None;
                        this.picker = None;
                        this.edited();
                        this.settings.duplicate_selected();
                        cx.notify();
                    },
                )),
            )
    }

    fn header(&self) -> impl IntoElement {
        let (device, color) = if self.status.connected {
            ("USB connected", ACCENT)
        } else {
            ("Waiting for USB", WARN)
        };
        row()
            .h(px(64.))
            .px_5()
            .justify_between()
            .bg(rgb(SIDEBAR))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child("Speed Editor Bridge"),
            )
            .child(
                row()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .text_sm()
                    .child(div().size(px(8.)).rounded_full().bg(rgb(color)))
                    .child(div().text_color(rgb(color)).child(device)),
            )
    }

    fn profile_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let profile = self.selected();
        let light = profile.light_workflow().is_some();
        let native = matches!(profile.output, Output::FilmCraft { .. });
        let soundboard = matches!(profile.output, Output::Soundboard { .. });
        let active = self.status.mode != Mode::Paused;
        let status = match self.status.mode {
            Mode::Paused => "Paused",
            Mode::Starting if soundboard => "Connecting to input",
            Mode::Starting => "Connecting to editor",
            Mode::Active if soundboard => "Soundboard active",
            Mode::Active if light || native => "Control active",
            Mode::Active => "Control armed",
        };
        let start = if active {
            "Pause control"
        } else {
            "Start control"
        };
        row()
            .justify_between()
            .gap_4()
            .items_start()
            .child(
                col()
                    .min_w_0()
                    .flex_1()
                    .gap_1()
                    .child(
                        row()
                            .gap_3()
                            .child(div().text_2xl().font_weight(FontWeight::BOLD).child(
                                if profile.program_name() == profile.name() {
                                    profile.name().to_owned()
                                } else {
                                    format!("{} · {}", profile.program_name(), profile.name())
                                },
                            ))
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .bg(rgb(ACCENT_BG))
                                    .text_xs()
                                    .text_color(rgb(ACCENT))
                                    .child(if light {
                                        "LightCraft API"
                                    } else if native {
                                        "FilmCraft API"
                                    } else if soundboard {
                                        "Virtual mic"
                                    } else {
                                        "Keyboard shortcuts"
                                    }),
                            ),
                    )
                    .when_some(
                        match &profile.output {
                            Output::Soundboard { input, .. } => Some(input.as_ref()),
                            _ => None,
                        },
                        |header, input| header.child(self.virtual_mic_setup(input, cx)),
                    )
                    .when(!soundboard, |header| {
                        header.child(
                            row()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(if profile.path.is_file() {
                                            MUTED
                                        } else {
                                            WARN
                                        }))
                                        .min_w_0()
                                        .truncate()
                                        .child(profile.path.to_string_lossy().into_owned()),
                                )
                                .child(button("locate", "Browse").on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.choose_program(false, window, cx);
                                    },
                                ))),
                        )
                    }),
            )
            .child(
                col()
                    .items_end()
                    .gap_1()
                    .child(
                        button("start-control", start)
                            .bg(rgb(if active { FIELD } else { ACCENT }))
                            .text_color(rgb(if active { TEXT } else { 0x132b24 }))
                            .hover(move |button| {
                                button.bg(rgb(if active { 0x333f48 } else { 0xadf5da }))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.capture = None;
                                this.picker = None;
                                if active {
                                    this.pause();
                                } else {
                                    this.message = None;
                                    if let Err(error) = this.activate() {
                                        this.message = Some((format!("{error:#}"), true));
                                    }
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if active { ACCENT } else { MUTED }))
                            .child(status),
                    ),
            )
    }

    fn virtual_mic_setup(&self, selected: Option<&InputSelection>, cx: &mut Context<Self>) -> Div {
        let open = self.picker == Some(Picker::AudioInput);
        let label = selected.map_or("Choose virtual input", |input| input.name.as_str());
        let ready = selected.filter(|selection| {
            matches!(&self.audio_inputs, Some(Ok(inputs)) if inputs.iter().any(|input| input.id == selection.id))
        });
        let (status, color) = match &self.audio_inputs {
            None => ("Checking Windows audio devices…", MUTED),
            Some(Err(error)) => (error.as_str(), WARN),
            Some(Ok(inputs)) if inputs.is_empty() => (
                "VB-CABLE not detected. Install it, restart Windows, then refresh.",
                WARN,
            ),
            Some(Ok(_)) if ready.is_some() => {
                ("Ready · Select this mic in the receiving app", ACCENT)
            }
            Some(Ok(_)) if selected.is_some() => (
                "Saved input is unavailable. Select an available input.",
                WARN,
            ),
            Some(Ok(_)) => (
                "Virtual input detected. Choose a device to continue.",
                MUTED,
            ),
        };
        col()
            .gap_2()
            .child(
                row()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Input device"))
                    .child(
                        button("audio-input", label.to_owned())
                            .min_w_0()
                            .truncate()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.capture = None;
                                this.picker = (!open).then_some(Picker::AudioInput);
                                cx.notify();
                            })),
                    )
                    .child(button("refresh-audio", "Refresh").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.scan_audio_inputs(cx);
                            cx.notify();
                        },
                    ))),
            )
            .when(open, |picker| match &self.audio_inputs {
                Some(Ok(inputs)) if !inputs.is_empty() => picker.child(wrap_choices(
                    inputs
                        .iter()
                        .enumerate()
                        .map(|(index, input)| {
                            let input = input.clone();
                            button(("input-device", index), input.name.clone()).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.select_audio_input(input.clone());
                                    cx.notify();
                                }),
                            )
                        })
                        .collect(),
                )),
                _ => picker,
            })
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(color))
                    .child(status.to_owned()),
            )
            .child(wrap_choices({
                let mut actions = vec![
                    button("download-vb-cable", "Download VB-CABLE")
                        .on_click(cx.listener(|_, _, _, cx| cx.open_url(VB_CABLE_PAGE))),
                    button("windows-sound-settings", "Windows sound settings")
                        .on_click(cx.listener(|_, _, _, cx| cx.open_url("ms-settings:sound"))),
                ];
                if let Some(input) = ready.cloned() {
                    actions.push(
                        button(
                            "test-virtual-mic",
                            if self.testing_input {
                                "Sending…"
                            } else {
                                "Send test tone"
                            },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.test_audio_input(input.clone(), cx);
                            cx.notify();
                        })),
                    );
                }
                actions
            }))
    }

    fn binding_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let output = &self.selected().output;
        let names = mapping_buttons(output);
        let template = self.selected().template;
        let adding = self.picker == Some(Picker::Button(None));
        let mut entries = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let learning = matches!(self.capture, Some(Capture::Device { row: Some(row), .. }) if row == index);
            let physical = button(("device-button", index), (*name).to_owned())
                .w(px(118.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.capture = None;
                    this.picker = if this.picker == Some(Picker::Button(Some(index))) {
                        None
                    } else {
                        Some(Picker::Button(Some(index)))
                    };
                    cx.notify();
                }));
            let learn = button(("learn", index), if learning { "Cancel" } else { "Learn" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let after = this.runtime.status().last_button.map_or(0, |(id, _)| id);
                    this.pause();
                    this.capture = (!learning).then_some(Capture::Device {
                        row: Some(index),
                        after,
                    });
                    this.picker = None;
                    cx.notify();
                }));
            let action = match output {
                Output::FilmCraft { bindings } => {
                    let label = bindings[index]
                        .command
                        .map_or("Choose action", FilmCraftCommand::label);
                    button(("action", index), label)
                        .flex_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.picker = if this.picker == Some(Picker::Command(index)) {
                                None
                            } else {
                                Some(Picker::Command(index))
                            };
                            cx.notify();
                        }))
                        .into_any_element()
                }
                Output::Shortcuts { bindings, .. } => {
                    let chord = &bindings[index].command;
                    let note = template.and_then(|template| template.describe_key(chord));
                    row()
                        .flex_1()
                        .min_w_0()
                        .gap_2()
                        .child(self.shortcut_control(
                            ("shortcut", index),
                            ShortcutField::Row(index),
                            chord,
                            cx,
                        ))
                        .when_some(note, |row, note| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .truncate()
                                    .child(note),
                            )
                        })
                        .into_any_element()
                }
                Output::Soundboard { bindings, .. } => {
                    let label = bindings[index]
                        .command
                        .as_ref()
                        .and_then(|path| path.file_name())
                        .map_or_else(
                            || "Choose audio file".into(),
                            |name| name.to_string_lossy().into_owned(),
                        );
                    button(("audio-clip", index), label)
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose_sound(index, window, cx);
                        }))
                        .into_any_element()
                }
            };
            entries.push(
                row()
                    .min_h(px(40.))
                    .gap_2()
                    .child(physical)
                    .child(learn)
                    .child(div().text_color(rgb(MUTED)).child("→"))
                    .child(action)
                    .child(button(("remove-mapping", index), "×").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.remove_mapping(index);
                            cx.notify();
                        },
                    )))
                    .into_any_element(),
            );
            if learning {
                entries.push(
                    div()
                        .text_xs()
                        .text_color(rgb(ACCENT))
                        .child("Press a button on the Speed Editor.")
                        .into_any_element(),
                );
            }
            if let Some(picker) = self.picker {
                match picker {
                    Picker::Button(Some(row)) if row == index => {
                        entries.push(
                            self.button_options(&names, Some(index), cx)
                                .into_any_element(),
                        );
                    }
                    Picker::Command(row) if row == index => {
                        let options = std::iter::once(None)
                            .chain(FilmCraftCommand::ALL.into_iter().map(Some))
                            .enumerate()
                            .map(|(i, command)| {
                                button(
                                    ("choice-command", i),
                                    command.map_or("Unassigned", FilmCraftCommand::label),
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Output::FilmCraft { bindings } =
                                            &mut this.selected_mut().output
                                        {
                                            bindings[index].command = command;
                                        }
                                        this.picker = None;
                                        this.capture = None;
                                        this.edited();
                                        cx.notify();
                                    },
                                ))
                            })
                            .collect::<Vec<_>>();
                        entries.push(wrap_choices(options).into_any_element());
                    }
                    _ => {}
                }
            }
        }
        panel()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                row()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Button mappings"),
                    )
                    .child(
                        button(
                            "add-mapping",
                            if adding { "Cancel" } else { "+ Add mapping" },
                        )
                        .when(
                            !button_names().any(|button| {
                                !self.reserved_button(button) && !names.contains(&button)
                            }),
                            |element| element.opacity(0.5),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.add_mapping();
                            cx.notify();
                        })),
                    ),
            )
            .when(adding, |panel| {
                panel.child(
                    col()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(ACCENT))
                                .child("Press a button on the Speed Editor or choose one below."),
                        )
                        .child(self.button_options(&names, None, cx)),
                )
            })
            .child(
                row()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .gap_3()
                    .child(div().w(px(194.)).child("Speed Editor button"))
                    .child(match output {
                        Output::FilmCraft { .. } => "FilmCraft action",
                        Output::Shortcuts { .. } => "Keyboard shortcut",
                        Output::Soundboard { .. } => "Audio clip",
                    }),
            )
            .child(
                col()
                    .id("mapping-scroll")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .when(entries.is_empty(), |panel| {
                        panel.child(
                            div()
                                .text_sm()
                                .text_color(rgb(MUTED))
                                .child("Add a mapping to assign a button."),
                        )
                    })
                    .children(entries),
            )
    }

    fn button_options(&self, names: &[&str], row: Option<usize>, cx: &mut Context<Self>) -> Div {
        let current = row.map(|index| names[index]);
        let options = button_names()
            .filter(|name| !self.reserved_button(name))
            .filter(|name| Some(*name) == current || !names.contains(name))
            .map(|name| {
                button(SharedString::from(format!("choice-{name}")), name).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.assign_button(row, name);
                        cx.notify();
                    },
                ))
            })
            .collect::<Vec<_>>();
        wrap_choices(options)
    }

    fn shortcut_control(
        &self,
        id: impl Into<ElementId>,
        field: ShortcutField,
        chord: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let capturing = self.capture == Some(Capture::Keyboard(field));
        let label = if capturing {
            "Press keys…"
        } else if chord.is_empty() {
            "Record shortcut"
        } else {
            chord
        };
        button(id, label.to_owned())
            .min_w(px(100.))
            .when(capturing, |element| {
                element.border_color(rgb(ACCENT)).text_color(rgb(ACCENT))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pause();
                this.picker = None;
                this.capture = (!capturing).then_some(Capture::Keyboard(field));
                this.focus.focus(window);
                cx.notify();
            }))
    }

    fn wheel_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let profile = self.selected();
        let value = profile.sensitivity.clamp(10, 400);
        let paint_bounds = Rc::clone(&self.slider_bounds);
        let fraction = (value - 10) as f32 / 390.;
        let slider = div()
            .id("sensitivity-slider")
            .relative()
            .flex_1()
            .h(px(28.))
            .cursor_pointer()
            .flex()
            .items_center()
            .child(
                canvas(
                    move |bounds, _, _| paint_bounds.set(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(5.))
                    .rounded_full()
                    .bg(rgb(LINE))
                    .child(
                        div()
                            .h_full()
                            .w(relative(fraction))
                            .rounded_full()
                            .bg(rgb(ACCENT)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-4.))
                            .left(relative(fraction))
                            .ml(px(-6.))
                            .size(px(13.))
                            .rounded_full()
                            .bg(rgb(ACCENT)),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    this.dragging_slider = true;
                    this.sensitivity_at(event.position.x);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.dragging_slider && event.dragging() {
                    this.sensitivity_at(event.position.x);
                    cx.notify();
                } else {
                    this.dragging_slider = false;
                }
            }));
        let moving = self
            .status
            .wheel
            .filter(|(_, at)| at.elapsed() < Duration::from_millis(650));
        let live_wheel = moving.map_or("Wheel idle".into(), |(counts, _)| {
            format!(
                "{}  {:+}",
                if counts > 0 { "Forward" } else { "Backward" },
                counts
            )
        });
        let wheel_target = match &profile.template {
            Some(Template::Film) => "Timeline frame step",
            Some(Template::Light) => "Previous / next photo",
            Some(Template::LightDevelop) => "Photo adjustments",
            Some(Template::Photo) => "Canvas zoom",
            Some(Template::Soundboard) => "Soundboard",
            None => "Directional shortcuts",
        };
        let mut card = panel()
            .w(px(290.))
            .min_w(px(290.))
            .child(
                col()
                    .gap_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Jog wheel"))
                    .when(
                        !matches!(profile.output, Output::Soundboard { .. }),
                        |header| {
                            header.child(div().text_sm().text_color(rgb(MUTED)).child(wheel_target))
                        },
                    ),
            )
            .child(
                col()
                    .gap_2()
                    .child(
                        row()
                            .justify_between()
                            .child(div().text_sm().child("Sensitivity"))
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(ACCENT))
                                    .child(format!("{value}%")),
                            ),
                    )
                    .child(
                        row()
                            .gap_2()
                            .child(
                                button("slower", "−").on_click(cx.listener(|this, _, _, cx| {
                                    this.adjust_sensitivity(
                                        this.selected().sensitivity.saturating_sub(5),
                                    );
                                    cx.notify();
                                })),
                            )
                            .child(slider)
                            .child(button("faster", "+").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.adjust_sensitivity(
                                        this.selected().sensitivity.saturating_add(5),
                                    );
                                    cx.notify();
                                },
                            ))),
                    ),
            )
            .child(
                button(
                    "reverse-wheel",
                    if profile.invert {
                        "Reverse direction  ·  On"
                    } else {
                        "Reverse direction  ·  Off"
                    },
                )
                .when(profile.invert, |button| {
                    button.border_color(rgb(ACCENT)).text_color(rgb(ACCENT))
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected_mut().invert ^= true;
                    this.edited();
                    cx.notify();
                })),
            );
        if profile.light_workflow().is_some() {
            card = card.child(
                button(
                    "dial-acceleration",
                    if profile.acceleration {
                        "Acceleration  ·  On"
                    } else {
                        "Acceleration  ·  Off"
                    },
                )
                .when(profile.acceleration, |button| {
                    button.border_color(rgb(ACCENT)).text_color(rgb(ACCENT))
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected_mut().acceleration ^= true;
                    this.edited();
                    cx.notify();
                })),
            );
            card =
                card.child(
                    col()
                        .gap_1()
                        .pt_2()
                        .border_t_1()
                        .border_color(rgb(LINE))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("LightCraft dial"),
                        )
                        .child(div().text_xs().text_color(rgb(MUTED)).child(
                            "JOG opens profiles. STOP/PLAY opens dial tools. Turn to highlight, then press the same button to confirm.",
                        )),
                );
        } else if let Output::Soundboard { volume, .. } = &profile.output {
            card = card.child(
                col()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(
                        row()
                            .justify_between()
                            .child(div().text_sm().child("Master volume"))
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(ACCENT))
                                    .child(format!("{volume}%")),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Press STOP/PLAY to stop all clips."),
                    ),
            );
        } else if let Output::Shortcuts {
            jog_forward,
            jog_backward,
            ..
        } = &profile.output
        {
            for (id, label, field, value) in [
                ("forward", "Forward", ShortcutField::Forward, jog_forward),
                (
                    "backward",
                    "Backward",
                    ShortcutField::Backward,
                    jog_backward,
                ),
            ] {
                card = card.child(
                    row()
                        .gap_2()
                        .child(div().flex_1().text_sm().text_color(rgb(MUTED)).child(label))
                        .child(self.shortcut_control(id, field, value, cx))
                        .child(
                            button(SharedString::from(format!("clear-{id}")), "×").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.set_shortcut(field, String::new());
                                    cx.notify();
                                }),
                            ),
                        ),
                );
            }
        }
        card.child(
            col()
                .w_full()
                .border_t_1()
                .border_color(rgb(LINE))
                .pt_3()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Live input"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(if moving.is_some() { ACCENT } else { MUTED }))
                        .child(live_wheel),
                )
                .child(
                    div().text_xs().text_color(rgb(MUTED)).child(
                        self.status
                            .last_button
                            .map_or("No button pressed".into(), |(_, button)| {
                                format!("Last button  {button}")
                            }),
                    ),
                ),
        )
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dirty = self.is_dirty();
        let capturing = matches!(self.capture, Some(Capture::Keyboard(_)));
        let status = if let Some((text, true)) = &self.message {
            (text.clone(), WARN)
        } else if let Some(error) = &self.status.output_error {
            (error.clone(), WARN)
        } else if let Some((text, false)) = &self.message {
            (text.clone(), ACCENT)
        } else if capturing {
            (
                "Press a keyboard shortcut, or click its field again to cancel.".into(),
                ACCENT,
            )
        } else if !self.status.connected && !self.status.device_detail.is_empty() {
            (self.status.device_detail.clone(), MUTED)
        } else if dirty {
            ("Unsaved changes".into(), WARN)
        } else if self.status.mode == Mode::Active
            && matches!(self.selected().output, Output::Shortcuts { .. })
        {
            (
                if self.selected().light_workflow().is_some() {
                    "Bring LightCraft to the front to use the dial.".into()
                } else {
                    "Shortcuts are sent only to the selected app when it is in front.".into()
                },
                MUTED,
            )
        } else {
            (String::new(), MUTED)
        };
        row()
            .gap_3()
            .min_h(px(40.))
            .border_t_1()
            .border_color(rgb(LINE))
            .pt_3()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(status.1))
                    .flex_1()
                    .min_w_0()
                    .child(status.0),
            )
            .child(
                button("restore-defaults", "Restore template")
                    .when(self.selected().template.is_none(), |button| button.hidden())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let Some(template) = this.selected().template else {
                            return;
                        };
                        let mut original = template.profile();
                        original.path = this.selected().path.clone();
                        original.label = this.selected().label.clone();
                        this.capture = None;
                        this.picker = None;
                        this.edited();
                        *this.selected_mut() = original;
                        cx.notify();
                    })),
            )
            .when(self.selected().label.is_some(), |footer| {
                footer.child(
                    button("remove-profile-copy", "Remove copy").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.capture = None;
                            this.picker = None;
                            this.edited();
                            this.settings.profiles.remove(this.settings.selected);
                            this.settings.selected = this.settings.selected.saturating_sub(1);
                            cx.notify();
                        },
                    )),
                )
            })
            .child(
                button("save", "Save profiles")
                    .when(dirty, |button| {
                        button.border_color(rgb(ACCENT)).text_color(rgb(ACCENT))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Err(error) = this.save() {
                            this.message = Some((format!("{error:#}"), true));
                        }
                        cx.notify();
                    })),
            )
    }
}

impl Render for Dashboard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        col()
            .size_full()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_sm()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if matches!(this.capture, Some(Capture::Keyboard(_))) {
                    this.record_key(event);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(self.header())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(cx))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .p_5()
                            .gap_4()
                            .child(self.profile_header(cx))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .gap_4()
                                    .child(self.binding_panel(cx))
                                    .child(self.wheel_panel(cx)),
                            )
                            .child(self.footer(cx)),
                    ),
            )
    }
}

fn mapping_buttons(output: &Output) -> Vec<&str> {
    fn names<T>(bindings: &[Binding<T>]) -> Vec<&str> {
        bindings
            .iter()
            .map(|binding| binding.button.as_str())
            .collect()
    }
    match output {
        Output::FilmCraft { bindings } => names(bindings),
        Output::Shortcuts { bindings, .. } => names(bindings),
        Output::Soundboard { bindings, .. } => names(bindings),
    }
}

fn assign_binding<T>(bindings: &mut Vec<Binding<T>>, row: Option<usize>, button: &str, command: T) {
    if let Some(row) = row {
        bindings[row].button = button.into();
    } else {
        bindings.insert(0, Binding::new(button, command));
    }
}

fn col() -> Div {
    div().flex().flex_col()
}

fn row() -> Div {
    div().flex().items_center()
}

fn panel() -> Div {
    col()
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(PANEL))
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(FIELD))
        .hover(|button| button.bg(rgb(0x344149)))
        .cursor_pointer()
        .text_sm()
        .whitespace_nowrap()
        .child(label.into())
}

fn wrap_choices(choices: Vec<Stateful<Div>>) -> Div {
    row()
        .flex_wrap()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(LINE))
        .children(choices)
}
