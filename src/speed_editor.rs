use std::fmt;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use hidapi::{BusType, DeviceInfo, HidApi, HidDevice};

const VENDOR_ID: u16 = 0x1edb;
const PRODUCT_ID: u16 = 0xda0e;
const VENDOR_USAGE_PAGE: u16 = 0xff00;
const AUTH_REPORT_ID: u8 = 0x06;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Button(u16);

const BUTTONS: &[(u16, &str)] = &[
    (0x01, "SMART_INSRT"),
    (0x02, "APPND"),
    (0x03, "RIPL_OWR"),
    (0x04, "CLOSE_UP"),
    (0x05, "PLACE_ON_TOP"),
    (0x06, "SRC_OWR"),
    (0x07, "IN"),
    (0x08, "OUT"),
    (0x09, "TRIM_IN"),
    (0x0a, "TRIM_OUT"),
    (0x0b, "ROLL"),
    (0x0c, "SLIP_SRC"),
    (0x0d, "SLIP_DEST"),
    (0x0e, "TRANS_DUR"),
    (0x0f, "CUT"),
    (0x10, "DIS"),
    (0x11, "SMTH_CUT"),
    (0x1a, "SOURCE"),
    (0x1b, "TIMELINE"),
    (0x1c, "SHTL"),
    (0x1d, "JOG"),
    (0x1e, "SCRL"),
    (0x1f, "SYNC_BIN"),
    (0x22, "TRANS"),
    (0x25, "VIDEO_ONLY"),
    (0x26, "AUDIO_ONLY"),
    (0x2b, "RIPL_DEL"),
    (0x2c, "AUDIO_LEVEL"),
    (0x2d, "FULL_VIEW"),
    (0x2e, "SNAP"),
    (0x2f, "SPLIT"),
    (0x30, "LIVE_OWR"),
    (0x31, "ESC"),
    (0x33, "CAM1"),
    (0x34, "CAM2"),
    (0x35, "CAM3"),
    (0x36, "CAM4"),
    (0x37, "CAM5"),
    (0x38, "CAM6"),
    (0x39, "CAM7"),
    (0x3a, "CAM8"),
    (0x3b, "CAM9"),
    (0x3c, "STOP_PLAY"),
];

#[cfg(windows)]
pub(crate) fn button_names() -> impl Iterator<Item = &'static str> {
    BUTTONS.iter().map(|(_, label)| *label)
}

impl Button {
    pub(crate) fn named(name: &str) -> Option<Self> {
        BUTTONS
            .iter()
            .find(|(_, label)| label.eq_ignore_ascii_case(name))
            .map(|(code, _)| Self(*code))
    }

    pub(crate) fn name(self) -> Option<&'static str> {
        BUTTONS
            .iter()
            .find(|(code, _)| *code == self.0)
            .map(|(_, name)| *name)
    }
}

impl fmt::Display for Button {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "0x{:04x}", self.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Report {
    Jog { mode: u8, counts: i32 },
    Keys([Option<Button>; 6]),
    Battery { charging: bool, percent: u8 },
}

pub(crate) fn usb_devices(api: &HidApi) -> impl Iterator<Item = &DeviceInfo> {
    api.device_list().filter(|info| {
        info.vendor_id() == VENDOR_ID
            && info.product_id() == PRODUCT_ID
            && matches!(info.bus_type(), BusType::Usb)
            && info.usage_page() == VENDOR_USAGE_PAGE
    })
}

pub(crate) struct SpeedEditor {
    hid: HidDevice,
    renew_at: Instant,
    buffer: [u8; 64],
}

impl SpeedEditor {
    pub(crate) fn open(api: &HidApi, relative_jog: bool) -> Result<Self> {
        let mut devices = usb_devices(api);
        let info = devices
            .next()
            .context("Speed Editor USB HID interface not found")?;
        ensure!(
            devices.next().is_none(),
            "more than one Speed Editor is connected"
        );
        let hid = info.open_device(api).context("open Speed Editor HID")?;
        let renew_at = authenticate(&hid).context("Speed Editor handshake")?;
        if relative_jog {
            // Search dial mode 0 reports signed movement relative to the last report.
            hid.write(&[0x03, 0, 0, 0, 0, 0, 0xff])
                .context("set relative jog mode")?;
        }
        Ok(Self {
            hid,
            renew_at,
            buffer: [0; 64],
        })
    }

    pub(crate) fn read(&mut self, timeout_ms: i32) -> Result<Option<Report>> {
        if Instant::now() >= self.renew_at {
            self.renew_at = authenticate(&self.hid).context("renew Speed Editor handshake")?;
        }
        let length = self
            .hid
            .read_timeout(&mut self.buffer, timeout_ms)
            .context("read Speed Editor input")?;
        Ok(decode(&self.buffer[..length]))
    }
}

fn decode(bytes: &[u8]) -> Option<Report> {
    // Windows may pad smaller reports to the length of the largest input report.
    match bytes {
        [0x03, mode, a, b, c, d, _, ..] => Some(Report::Jog {
            mode: *mode,
            counts: i32::from_le_bytes([*a, *b, *c, *d]),
        }),
        [0x04, data @ ..] if data.len() >= 12 => {
            let mut keys = [None; 6];
            let (pairs, _) = data.as_chunks::<2>();
            for (slot, bytes) in keys.iter_mut().zip(pairs) {
                let code = u16::from_le_bytes(*bytes);
                *slot = (code != 0).then_some(Button(code));
            }
            Some(Report::Keys(keys))
        }
        [0x07, charging, percent, ..] if *charging <= 1 && *percent <= 100 => {
            Some(Report::Battery {
                charging: *charging != 0,
                percent: *percent,
            })
        }
        _ => None,
    }
}

fn authenticate(hid: &HidDevice) -> Result<Instant> {
    let challenge = exchange(hid, 0, 0, 0)?;
    // The peripheral returns a reply to the host challenge before it accepts
    // our response. This exchange only checks that the reply has the right stage.
    exchange(hid, 1, 0, 2)?;
    let status = exchange(hid, 3, challenge_response(challenge), 4)?;
    let seconds = status & 0xffff;
    if seconds == 0 {
        bail!("device reported a zero authentication interval");
    }
    let renew_in = seconds - (seconds / 10).min(10);
    Ok(Instant::now() + Duration::from_secs(renew_in))
}

fn exchange(hid: &HidDevice, request: u8, value: u64, expected: u8) -> Result<u64> {
    let mut report = [0; 10];
    report[0] = AUTH_REPORT_ID;
    report[1] = request;
    report[2..].copy_from_slice(&value.to_le_bytes());
    hid.send_feature_report(&report)?;

    report.fill(0);
    report[0] = AUTH_REPORT_ID;
    let length = hid.get_feature_report(&mut report)?;
    ensure!(
        length == report.len() && report[..2] == [AUTH_REPORT_ID, expected],
        "unexpected HID authentication reply at stage {request}"
    );
    let mut data = [0; 8];
    data.copy_from_slice(&report[2..]);
    Ok(u64::from_le_bytes(data))
}

// Challenge-response algorithm adapted from bmd.py.
// Copyright (C) 2021 Sylvain Munaut <tnt@246tNt.com>
// Original code is licensed under Apache-2.0. See LICENSE-APACHE-2.0.
fn challenge_response(challenge: u64) -> u64 {
    const EVEN: [u64; 8] = [
        0x3ae1206f97c10bc8,
        0x2a9ab32bebf244c6,
        0x20a6f8b8df9adf0a,
        0xaf80ece52cfc1719,
        0xec2ee2f7414fd151,
        0xb055adfd73344a15,
        0xa63d2e3059001187,
        0x751bf623f42e0dde,
    ];
    const ODD: [u64; 8] = [
        0x3e22b34f502e7fde,
        0x24656b981875ab1c,
        0xa17f3456df7bf8c3,
        0x6df72e1941aef698,
        0x72226f011e66ab94,
        0x3831a3c606296b42,
        0xfd7ff81881332c89,
        0x61a3f6474ff236c6,
    ];
    let index = (challenge & 7) as usize;
    let mut word = challenge.rotate_right(index as u32 * 8);
    let key = if word & 1 == (0x78 >> index) & 1 {
        EVEN[index]
    } else {
        word ^= word.rotate_right(8);
        ODD[index]
    };
    word ^ (word.rotate_right(8) & 0xa79a63f585d37bf0) ^ key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_signed_jog_with_windows_padding() {
        let mut bytes = [0; 13];
        bytes[0] = 3;
        bytes[2..6].copy_from_slice(&(-14_403_i32).to_le_bytes());
        assert_eq!(
            decode(&bytes),
            Some(Report::Jog {
                mode: 0,
                counts: -14_403
            })
        );
        assert_eq!(decode(&bytes[..6]), None);
    }

    #[test]
    fn decodes_all_six_keys() {
        let data = [4, 7, 0, 8, 0, 0x2f, 0, 0x33, 0, 0x34, 0, 0x3c, 0];
        let expected = ["IN", "OUT", "SPLIT", "CAM1", "CAM2", "STOP_PLAY"].map(Button::named);
        assert_eq!(decode(&data), Some(Report::Keys(expected)));
    }
}
