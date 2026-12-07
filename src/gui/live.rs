use std::collections::BTreeMap;
use std::net::{Ipv4Addr, TcpListener};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

use super::dial_motion::WheelSample;
use super::lightcraft::{Feedback, LightCraft, Profiles, Workflow};
use super::soundboard::Soundboard;
use crate::Outcome;
use crate::device_loop::{self, DeviceStatus};
use crate::filmcraft::{FilmCraft, FilmCraftCommand};
use crate::routing::{Action, Batch, MAX_BATCH_AGE, Router};
use crate::shortcuts::Shortcuts;
use crate::speed_editor::{Button, Report};

pub(super) enum Target {
    FilmCraft {
        client: FilmCraft,
        commands: BTreeMap<Button, FilmCraftCommand>,
    },
    LightCraft(Box<LightCraft>),
    Shortcuts(Box<Shortcuts>),
    Soundboard(Box<Soundboard>),
}

impl Target {
    fn dispatch(&mut self, action: Action, sample: WheelSample) -> Result<Outcome> {
        match self {
            Self::LightCraft(lightcraft) => lightcraft.dispatch(action, sample),
            Self::Shortcuts(shortcuts) => shortcuts.dispatch(action),
            Self::Soundboard(soundboard) => soundboard.dispatch(action),
            Self::FilmCraft { client, commands } => {
                match action {
                    Action::StepFrames(frames) => client.step(frames)?,
                    Action::Press(button) => {
                        let Some(command) = commands.get(&button) else {
                            return Ok(Outcome::Skipped);
                        };
                        client.apply(*command)?;
                    }
                }
                Ok(Outcome::Applied)
            }
        }
    }

    fn check_ready(&mut self) -> Result<()> {
        match self {
            Self::LightCraft(client) => client.check_ready(),
            Self::FilmCraft { client, .. } => client.check_ready(),
            Self::Shortcuts(_) => Ok(()),
            Self::Soundboard(soundboard) => soundboard.check_ready(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Paused,
    Starting,
    Active,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Status {
    pub(super) mode: Mode,
    pub(super) connected: bool,
    pub(super) device_detail: String,
    pub(super) output_error: Option<String>,
    pub(super) last_button: Option<(u64, Button)>,
    pub(super) wheel: Option<(i32, Instant)>,
    pub(super) dial: Option<Feedback>,
    pub(super) dial_tool: Option<usize>,
    pub(super) soundboard_volume: Option<u8>,
}

#[derive(Clone, Copy)]
struct Configuration {
    generation: u64,
    counts: NonZeroU32,
    invert: bool,
}

#[derive(Default)]
struct Shared {
    config: Option<Configuration>,
    status: Status,
    profile_request: Option<usize>,
}

pub(super) struct Runtime {
    shared: Arc<Mutex<Shared>>,
    running: Arc<AtomicBool>,
    targets: mpsc::Sender<(u64, Target)>,
    generation: u64,
    output: Option<thread::JoinHandle<()>>,
}

impl Runtime {
    pub(super) fn new() -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let running = Arc::new(AtomicBool::new(true));
        let (target_tx, target_rx) = mpsc::channel();
        let (action_tx, action_rx) = mpsc::sync_channel(8);
        let device = Arc::clone(&shared);
        let device_running = Arc::clone(&running);
        thread::spawn(move || read_device(&device, &device_running, action_tx));
        let output = Arc::clone(&shared);
        let output_running = Arc::clone(&running);
        let output =
            thread::spawn(move || write_output(&output, &output_running, target_rx, action_rx));
        Self {
            shared,
            running,
            targets: target_tx,
            generation: 0,
            output: Some(output),
        }
    }

    pub(super) fn status(&self) -> Status {
        self.shared.lock().unwrap().status.clone()
    }

    pub(super) fn poll(&self) -> (Status, Option<usize>) {
        let mut state = self.shared.lock().unwrap();
        (state.status.clone(), state.profile_request.take())
    }

    pub(super) fn start(&mut self, target: Target, counts: NonZeroU32, invert: bool) -> Result<()> {
        self.generation += 1;
        let mut state = self.shared.lock().unwrap();
        let mode = if matches!(target, Target::Shortcuts(_)) {
            Mode::Active
        } else {
            Mode::Starting
        };
        let dial_tool = match &target {
            Target::LightCraft(client) => Some(client.selected_tool()),
            _ => None,
        };
        let soundboard_volume = match &target {
            Target::Soundboard(board) => Some(board.volume()),
            _ => None,
        };
        self.targets
            .send((self.generation, target))
            .map_err(|_| anyhow::anyhow!("Start output worker"))?;
        state.config = Some(Configuration {
            generation: self.generation,
            counts,
            invert,
        });
        state.status.mode = mode;
        state.status.output_error = None;
        state.status.dial = None;
        state.status.dial_tool = dial_tool;
        state.status.soundboard_volume = soundboard_volume;
        state.profile_request = None;
        Ok(())
    }

    pub(super) fn pause(&self) -> Option<u8> {
        let mut state = self.shared.lock().unwrap();
        state.config = None;
        state.status.mode = Mode::Paused;
        state.status.output_error = None;
        state.status.dial = None;
        state.status.dial_tool = None;
        state.profile_request = None;
        state.status.soundboard_volume.take()
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(output) = self.output.take() {
            let _ = output.join();
        }
    }
}

fn read_device(
    shared: &Mutex<Shared>,
    running: &AtomicBool,
    actions: mpsc::SyncSender<(u64, Batch)>,
) {
    let result = device_loop::run(
        true,
        running,
        |status| {
            let mut state = shared.lock().unwrap();
            state.status.wheel = None;
            match status {
                DeviceStatus::Connected => {
                    state.status.connected = true;
                    state.status.device_detail.clear();
                }
                DeviceStatus::Waiting(message) | DeviceStatus::Disconnected(message) => {
                    state.status.connected = false;
                    state.status.device_detail = message;
                }
            }
        },
        |editor, running| {
            let default_counts = NonZeroU32::new(12_000).unwrap();
            let mut router = Router::new(default_counts, false);
            let mut generation = None;
            while running.load(Ordering::Relaxed) {
                let report = editor.read(8)?;
                let mut state = shared.lock().unwrap();
                let active = state.config.filter(|_| state.status.mode == Mode::Active);
                let next_generation = active.map(|config| config.generation);
                if generation != next_generation {
                    generation = next_generation;
                    let (counts, invert) = active.map_or((default_counts, false), |config| {
                        (config.counts, config.invert)
                    });
                    router.set_jog(counts, invert);
                }
                let now = Instant::now();
                if let Some(Report::Jog { counts, .. }) = report
                    && counts != 0
                {
                    state.status.wheel = Some((counts, now));
                }
                let Some(batch) = router.accept(now, report) else {
                    continue;
                };
                for action in &batch.actions {
                    if let Action::Press(button) = action {
                        let counter = state
                            .status
                            .last_button
                            .map_or(1, |(counter, _)| counter + 1);
                        state.status.last_button = Some((counter, *button));
                    }
                }
                if let Some(generation) = generation
                    && actions.try_send((generation, batch)).is_err()
                {
                    state.status.output_error =
                        Some("The editor is busy. Some input was dropped.".into());
                }
            }
            Ok(())
        },
    );
    if let Err(error) = result {
        shared.lock().unwrap().status.device_detail = format!("{error:#}");
    }
}

fn write_output(
    shared: &Mutex<Shared>,
    running: &AtomicBool,
    targets: mpsc::Receiver<(u64, Target)>,
    actions: mpsc::Receiver<(u64, Batch)>,
) {
    let mut target = None;
    let mut deadline = Instant::now();
    let mut retry_at = deadline;
    while running.load(Ordering::Relaxed) {
        if let Some(update) = targets.try_iter().last() {
            target = Some(update);
            retry_at = Instant::now();
            deadline = retry_at + Duration::from_secs(15);
        }
        let received = actions.recv_timeout(Duration::from_millis(20)).ok();
        let Some((generation, endpoint)) = target.as_mut() else {
            continue;
        };
        let mode = current_mode(shared, *generation);
        if mode == Mode::Paused {
            target = None;
            continue;
        }
        if mode == Mode::Starting && Instant::now() >= retry_at {
            let result = endpoint.check_ready();
            retry_at = Instant::now() + Duration::from_millis(200);
            let mut state = shared.lock().unwrap();
            if state
                .config
                .is_some_and(|config| config.generation == *generation)
            {
                match result {
                    Ok(()) => state.status.mode = Mode::Active,
                    Err(error) if matches!(endpoint, Target::Soundboard(_)) => {
                        state.status.mode = Mode::Paused;
                        state.status.output_error = Some(format!("{error:#}"));
                        state.config = None;
                    }
                    Err(error) if Instant::now() >= deadline => {
                        state.status.mode = Mode::Paused;
                        state.status.output_error =
                            Some(format!("The editor did not become ready. {error:#}"));
                        state.config = None;
                    }
                    Err(_) => {}
                }
            }
            continue;
        }
        if let Some((queued_generation, batch)) = received
            && queued_generation == *generation
        {
            for action in batch.actions {
                if !running.load(Ordering::Relaxed)
                    || current_mode(shared, *generation) != Mode::Active
                    || batch.created.elapsed() > MAX_BATCH_AGE
                {
                    break;
                }
                let sample = WheelSample {
                    at: batch.created,
                    counts: batch.wheel_counts,
                };
                let result = endpoint.dispatch(action, sample);
                let light = match endpoint {
                    Target::LightCraft(client) => {
                        Some((client.selected_tool(), client.take_profile_request()))
                    }
                    _ => None,
                };
                let mut state = shared.lock().unwrap();
                if state
                    .config
                    .is_some_and(|config| config.generation == *generation)
                {
                    if let Target::Soundboard(board) = endpoint {
                        state.status.soundboard_volume = Some(board.volume());
                    }
                    if let Some((tool, request)) = light {
                        state.status.dial_tool = Some(tool);
                        if let Some(profile) = request {
                            // Stop the old generation before the GUI starts the requested profile.
                            state.status.mode = Mode::Paused;
                            state.status.dial = None;
                            state.config = None;
                            state.profile_request = Some(profile);
                            break;
                        }
                    }
                    match result {
                        Ok(Outcome::Applied) => state.status.output_error = None,
                        Ok(Outcome::Skipped) => {}
                        Err(error) => {
                            state.status.output_error = Some(format!("{action}: {error:#}"));
                            break;
                        }
                    }
                }
            }
        }
        if current_mode(shared, *generation) == Mode::Active
            && let Target::LightCraft(client) = endpoint
        {
            let connected = shared.lock().unwrap().status.connected;
            let feedback = client.tick(connected);
            let mut state = shared.lock().unwrap();
            if state
                .config
                .is_some_and(|config| config.generation == *generation)
            {
                match feedback {
                    Ok(feedback) => state.status.dial = feedback,
                    Err(error) => state.status.output_error = Some(format!("{error:#}")),
                }
            }
        }
        if let Target::Soundboard(board) = endpoint
            && let Some(error) = board.stream_error()
        {
            let mut state = shared.lock().unwrap();
            if state
                .config
                .is_some_and(|config| config.generation == *generation)
            {
                state.status.mode = Mode::Paused;
                state.status.output_error = Some(error);
                state.config = None;
            }
        }
    }
}

fn current_mode(shared: &Mutex<Shared>, generation: u64) -> Mode {
    let state = shared.lock().unwrap();
    if state
        .config
        .is_some_and(|config| config.generation == generation)
    {
        state.status.mode
    } else {
        Mode::Paused
    }
}

#[derive(Default)]
pub(super) struct FilmCraftSession(Option<LaunchedFilmCraft>);

struct LaunchedFilmCraft {
    child: Child,
    path: PathBuf,
    token: String,
    port: u16,
}

impl FilmCraftSession {
    pub(super) fn connect(&mut self, path: &Path) -> Result<FilmCraft> {
        if let Some(session) = &mut self.0
            && session.child.try_wait()?.is_none()
        {
            ensure!(
                session.path == path,
                "Close the current FilmCraft window before changing the executable."
            );
            return FilmCraft::from_token(session.port, session.token.clone());
        }
        let port = reserve_for_launch(path, "FilmCraft")?;
        let mut secret = [0; 32];
        getrandom::fill(&mut secret)
            .map_err(|error| anyhow::anyhow!("Generate FilmCraft session token: {error}"))?;
        let token: String = secret.iter().map(|byte| format!("{byte:02x}")).collect();
        let child = Command::new(path)
            .arg("--control")
            .arg(port.to_string())
            .env("FILMCRAFT_CONTROL_TOKEN", &token)
            .spawn()
            .context("Open FilmCraft")?;
        let client = FilmCraft::from_token(port, token.clone())?;
        self.0 = Some(LaunchedFilmCraft {
            child,
            path: path.to_owned(),
            token,
            port,
        });
        Ok(client)
    }
}

#[derive(Default)]
pub(super) struct LightCraftSession(Option<(Child, PathBuf, u16)>);

impl LightCraftSession {
    pub(super) fn connect(
        &mut self,
        path: &Path,
        workflow: Workflow,
        keys: Option<Box<Shortcuts>>,
        profiles: Profiles,
    ) -> Result<LightCraft> {
        if let Some((child, executable, port)) = &mut self.0
            && child.try_wait()?.is_none()
        {
            ensure!(
                executable
                    .as_os_str()
                    .eq_ignore_ascii_case(path.as_os_str()),
                "Close the current LightCraft window before changing the executable."
            );
            return Ok(LightCraft::new(*port, child.id(), workflow, keys, profiles));
        }
        let port = reserve_for_launch(path, "LightCraft")?;
        let child = Command::new(path)
            .arg("--control")
            .arg(port.to_string())
            .spawn()
            .context("Open LightCraft")?;
        let client = LightCraft::new(port, child.id(), workflow, keys, profiles);
        self.0 = Some((child, path.to_owned(), port));
        Ok(client)
    }
}

fn reserve_for_launch(path: &Path, program: &str) -> Result<u16> {
    let name = path
        .file_name()
        .and_then(|file| file.to_str())
        .context("Find the editor executable")?;
    if process_running(name)? {
        bail!(
            "{program} is already open. Save and close it, then choose Start control to open its control channel."
        );
    }
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

fn process_running(executable: &str) -> Result<bool> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error())
            .context("Check whether the editor is already open");
    }
    let mut process = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = false;
    let mut more = unsafe { Process32FirstW(snapshot, &mut process) } != 0;
    while more {
        let end = process
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(process.szExeFile.len());
        if String::from_utf16_lossy(&process.szExeFile[..end]).eq_ignore_ascii_case(executable) {
            found = true;
            break;
        }
        more = unsafe { Process32NextW(snapshot, &mut process) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    Ok(found)
}
