use std::num::{NonZeroU16, NonZeroU32};
#[cfg(windows)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::Outcome;
use crate::device_loop::{self, DeviceStatus};
use crate::filmcraft;
use crate::routing::{self, Action, Batch, MAX_BATCH_AGE, Router};
#[cfg(windows)]
use crate::shortcuts;
use crate::speed_editor::{Report, SpeedEditor, usb_devices};
use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use hidapi::HidApi;
const LOG_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Parser)]
#[command(
    version,
    about = "Use a USB DaVinci Resolve Speed Editor with FilmCraft and other apps"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List matching USB devices without opening them.
    List,
    /// Show button presses, releases, and raw jog reports without controlling an app.
    Monitor,
    /// Control FilmCraft over its authenticated localhost control channel.
    Filmcraft {
        #[arg(long, default_value_t = NonZeroU16::new(9876).unwrap())]
        port: NonZeroU16,
        #[command(flatten)]
        options: OutputOptions,
    },
    /// Send configured shortcuts only when the selected Windows app has foreground focus.
    #[cfg(windows)]
    Shortcuts {
        profile: PathBuf,
        #[command(flatten)]
        options: OutputOptions,
    },
}

#[derive(Args, Clone, Copy)]
struct OutputOptions {
    /// Raw wheel counts required for one frame or shortcut step.
    #[arg(long, default_value_t = NonZeroU32::new(12_000).unwrap())]
    counts_per_frame: NonZeroU32,
    /// Reverse the wheel direction.
    #[arg(long)]
    invert_jog: bool,
    /// Print actions accepted by the target.
    #[arg(short, long)]
    verbose: bool,
}

pub fn run() -> Result<()> {
    match Cli::parse().command {
        Command::List => {
            let api = HidApi::new().context("initialize HID")?;
            let devices: Vec<_> = usb_devices(&api).collect();
            if devices.is_empty() {
                println!("No Speed Editor USB HID interface found.");
            }
            for device in devices {
                println!(
                    "{:04X}:{:04X}  USB  usage {:04X}:{:04X}  interface {}  {}",
                    device.vendor_id(),
                    device.product_id(),
                    device.usage_page(),
                    device.usage(),
                    device.interface_number(),
                    device
                        .product_string()
                        .unwrap_or("DaVinci Resolve Speed Editor")
                );
            }
            Ok(())
        }
        Command::Monitor => run_device(false, shutdown_signal()?.as_ref(), monitor),
        Command::Filmcraft { port, options } => {
            let mut filmcraft = filmcraft::FilmCraft::from_env(port.get())?;
            eprintln!("FilmCraft control endpoint 127.0.0.1:{port}");
            run_output(options, move |action| filmcraft.dispatch(action))
        }
        #[cfg(windows)]
        Command::Shortcuts { profile, options } => {
            let shortcuts = shortcuts::Shortcuts::load(&profile)?;
            eprintln!("Windows shortcut target: {}", shortcuts.executable());
            run_output(options, move |action| shortcuts.dispatch(action))
        }
    }
}

fn shutdown_signal() -> Result<Arc<AtomicBool>> {
    let running = Arc::new(AtomicBool::new(true));
    let signal = Arc::clone(&running);
    ctrlc::set_handler(move || signal.store(false, Ordering::Relaxed))
        .context("install Ctrl+C handler")?;
    Ok(running)
}

fn run_device(
    relative_jog: bool,
    running: &AtomicBool,
    session: impl FnMut(&mut SpeedEditor, &AtomicBool) -> Result<()>,
) -> Result<()> {
    println!("Waiting for Speed Editor over USB. Press Ctrl+C to stop.");
    device_loop::run(
        relative_jog,
        running,
        |status| match status {
            DeviceStatus::Connected => println!("Speed Editor connected and authenticated."),
            DeviceStatus::Waiting(message) => eprintln!("Waiting for the device: {message}"),
            DeviceStatus::Disconnected(message) => {
                eprintln!("Speed Editor connection lost: {message}")
            }
        },
        session,
    )
}

fn monitor(editor: &mut SpeedEditor, running: &AtomicBool) -> Result<()> {
    let mut previous = [None; 6];
    while running.load(Ordering::Relaxed) {
        match editor.read(100)? {
            Some(Report::Keys(keys)) => {
                for key in routing::new_buttons(keys, previous) {
                    println!("Pressed {key}");
                }
                for key in routing::new_buttons(previous, keys) {
                    println!("Released {key}");
                }
                previous = keys;
            }
            Some(Report::Jog { mode, counts }) if counts != 0 => {
                println!("Jog mode={mode} counts={counts:+}");
            }
            Some(Report::Battery { charging, percent }) => {
                println!("Battery {percent}%  charging={charging}");
            }
            _ => {}
        }
    }
    Ok(())
}

fn run_output(
    options: OutputOptions,
    mut dispatch: impl FnMut(Action) -> Result<Outcome> + Send,
) -> Result<()> {
    let running = shutdown_signal()?;
    thread::scope(|scope| {
        let (sender, receiver) = mpsc::sync_channel::<Batch>(8);
        let worker_running = Arc::clone(&running);
        let worker = scope.spawn(move || {
            let mut last_error = None;
            for batch in receiver {
                for action in batch.actions {
                    if !worker_running.load(Ordering::Relaxed) {
                        return;
                    }
                    if batch.created.elapsed() > MAX_BATCH_AGE {
                        log_limited(&mut last_error, "Dropped expired input from the editor.");
                        break;
                    }
                    match dispatch(action) {
                        Ok(Outcome::Applied) if options.verbose => println!("{action}"),
                        Ok(_) => {}
                        Err(error) => {
                            log_limited(&mut last_error, &format!("{action}: {error:#}"));
                            break;
                        }
                    }
                }
            }
        });
        // Closing the sender lets the worker finish once the device loop stops.
        let result = run_device(true, &running, move |editor, running| {
            let mut router = Router::new(options.counts_per_frame, options.invert_jog);
            let mut last_overflow = None;
            while running.load(Ordering::Relaxed) {
                let report = editor.read(8)?;
                if let Some(batch) = router.accept(Instant::now(), report)
                    && sender.try_send(batch).is_err()
                {
                    log_limited(
                        &mut last_overflow,
                        "Editor is busy. Dropped an input batch.",
                    );
                }
            }
            Ok(())
        });
        worker
            .join()
            .map_err(|_| anyhow::anyhow!("output worker stopped unexpectedly"))?;
        result
    })
}

fn log_limited(last: &mut Option<Instant>, message: &str) {
    let now = Instant::now();
    if last.is_none_or(|last| now.duration_since(last) >= LOG_INTERVAL) {
        eprintln!("{message}");
        *last = Some(now);
    }
}
