use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use hidapi::HidApi;

use crate::speed_editor::SpeedEditor;

pub(crate) enum DeviceStatus {
    Connected,
    Waiting(String),
    Disconnected(String),
}

pub(crate) fn run(
    relative_jog: bool,
    running: &AtomicBool,
    mut report_status: impl FnMut(DeviceStatus),
    mut session: impl FnMut(&mut SpeedEditor, &AtomicBool) -> Result<()>,
) -> Result<()> {
    let mut api = HidApi::new().context("initialize HID")?;
    let mut last_failure = None;
    while running.load(Ordering::Relaxed) {
        let result = api
            .refresh_devices()
            .context("refresh HID devices")
            .and_then(|()| SpeedEditor::open(&api, relative_jog));
        match result {
            Ok(mut editor) => {
                last_failure = None;
                report_status(DeviceStatus::Connected);
                if let Err(error) = session(&mut editor, running) {
                    report_status(DeviceStatus::Disconnected(format!("{error:#}")));
                }
            }
            Err(error) => {
                let message = format!("{error:#}");
                if last_failure.as_ref() != Some(&message) {
                    report_status(DeviceStatus::Waiting(message.clone()));
                    last_failure = Some(message);
                }
            }
        }
        if running.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
}
