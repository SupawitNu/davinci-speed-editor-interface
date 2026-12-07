use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::mem::size_of;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use windows_sys::Win32::Foundation::{CloseHandle, HWND};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::speed_editor::Button;
use crate::{Action, Outcome};

const MAX_REPEATS: u64 = 24;
const MODIFIERS: [u16; 5] = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub(crate) executable: String,
    #[serde(default)]
    pub(crate) buttons: BTreeMap<String, String>,
    pub(crate) jog: Option<JogBindings>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JogBindings {
    pub(crate) forward: String,
    pub(crate) backward: String,
}

pub(crate) struct Shortcuts {
    executable: String,
    path: Option<PathBuf>,
    buttons: BTreeMap<Button, Chord>,
    jog: Option<(Chord, Chord)>,
}

struct Chord {
    modifiers: Vec<u16>,
    key: u16,
}

impl Shortcuts {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let profile: Profile = serde_json::from_slice(
            &fs::read(path).with_context(|| format!("read shortcut profile {}", path.display()))?,
        )
        .with_context(|| format!("parse shortcut profile {}", path.display()))?;
        Self::from_profile(profile, None)
    }

    pub(crate) fn from_profile(profile: Profile, path: Option<&Path>) -> Result<Self> {
        ensure!(
            !profile.executable.contains(['\\', '/', ':'])
                && profile.executable.to_ascii_lowercase().ends_with(".exe")
                && profile.executable.len() > 4,
            "profile executable must be a filename such as editor.exe"
        );
        let mut buttons = BTreeMap::new();
        for (label, binding) in profile.buttons {
            let button = Button::named(&label)
                .with_context(|| format!("unknown Speed Editor button {label}"))?;
            let chord = Chord::parse(&binding).with_context(|| format!("binding for {label}"))?;
            ensure!(
                buttons.insert(button, chord).is_none(),
                "duplicate binding for {label}"
            );
        }
        let jog = profile
            .jog
            .map(|bindings| -> Result<_> {
                Ok((
                    Chord::parse(&bindings.forward).context("jog forward binding")?,
                    Chord::parse(&bindings.backward).context("jog backward binding")?,
                ))
            })
            .transpose()?;
        ensure!(
            !buttons.is_empty() || jog.is_some(),
            "profile has no bindings"
        );
        Ok(Self {
            executable: profile.executable,
            path: path
                .map(fs::canonicalize)
                .transpose()
                .context("resolve program path")?,
            buttons,
            jog,
        })
    }

    pub(crate) fn executable(&self) -> &str {
        &self.executable
    }

    pub(crate) fn dispatch(&self, action: Action) -> Result<Outcome> {
        let (binding, repeats) = match action {
            Action::StepFrames(frames) => {
                let Some((forward, backward)) = &self.jog else {
                    return Ok(Outcome::Skipped);
                };
                (
                    if frames > 0 { forward } else { backward },
                    frames.unsigned_abs().min(MAX_REPEATS),
                )
            }
            Action::Press(button) => {
                let Some(binding) = self.buttons.get(&button) else {
                    return Ok(Outcome::Skipped);
                };
                (binding, 1)
            }
        };
        let window = unsafe { GetForegroundWindow() };
        if !foreground_matches(window, &self.executable, self.path.as_deref())
            || MODIFIERS.into_iter().chain([binding.key]).any(key_is_down)
        {
            return Ok(Outcome::Skipped);
        }
        let mut input = Vec::new();
        for _ in 0..repeats {
            input.extend(
                binding
                    .modifiers
                    .iter()
                    .copied()
                    .map(|key| keystroke(key, false)),
            );
            input.push(keystroke(binding.key, false));
            input.push(keystroke(binding.key, true));
            input.extend(
                binding
                    .modifiers
                    .iter()
                    .rev()
                    .copied()
                    .map(|key| keystroke(key, true)),
            );
        }
        if unsafe { GetForegroundWindow() } != window {
            return Ok(Outcome::Skipped);
        }
        let written = send(&input);
        if written != input.len() {
            if written > 0 {
                // A partial injection may end with a modifier or key held down.
                let mut down = Vec::new();
                for event in &input[..written] {
                    let key = unsafe { event.Anonymous.ki };
                    if key.dwFlags & KEYEVENTF_KEYUP == 0 {
                        down.push(key.wVk);
                    } else {
                        down.retain(|code| *code != key.wVk);
                    }
                }
                let release: Vec<_> = down
                    .into_iter()
                    .rev()
                    .map(|code| keystroke(code, true))
                    .collect();
                if !release.is_empty() {
                    send(&release);
                }
            }
            bail!(
                "SendInput delivered {written} of {} keyboard events",
                input.len()
            );
        }
        Ok(Outcome::Applied)
    }
}

fn foreground_matches(window: HWND, executable: &str, expected_path: Option<&Path>) -> bool {
    if window.is_null() {
        return false;
    }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    if pid == 0 {
        return false;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut path = [0; 32_768];
    let mut length = path.len() as u32;
    let read = unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut length) };
    unsafe { CloseHandle(handle) };
    if read == 0 {
        return false;
    }
    let path = String::from_utf16_lossy(&path[..length as usize]);
    if let Some(expected) = expected_path {
        let actual = Path::new(&path);
        // canonicalize() uses a verbatim Windows path. QueryFullProcessImageNameW
        // normally returns a drive path, so resolve it to the same form when needed.
        return fs::canonicalize(actual).is_ok_and(|actual| {
            actual
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&expected.as_os_str().to_string_lossy())
        });
    }
    Path::new(&path)
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(executable))
}

fn key_is_down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

fn send(input: &[INPUT]) -> usize {
    unsafe {
        SendInput(
            input.len() as u32,
            input.as_ptr(),
            size_of::<INPUT>() as i32,
        ) as usize
    }
}

fn keystroke(key: u16, up: bool) -> INPUT {
    let extended = matches!(
        key,
        VK_LEFT
            | VK_RIGHT
            | VK_UP
            | VK_DOWN
            | VK_INSERT
            | VK_DELETE
            | VK_HOME
            | VK_END
            | VK_PRIOR
            | VK_NEXT
            | VK_LWIN
            | VK_RWIN
    );
    let mut flags = 0;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

impl Chord {
    fn parse(binding: &str) -> Result<Self> {
        let mut parts = binding
            .split('+')
            .map(|part| part.trim().to_ascii_uppercase());
        let key = parts.next_back().unwrap_or_default();
        let key = key_code(&key).with_context(|| format!("unknown key {key:?}"))?;
        let mut modifiers = Vec::new();
        let mut unique = BTreeSet::new();
        for modifier in parts {
            let code = match modifier.as_str() {
                "CTRL" | "CONTROL" => VK_CONTROL,
                "ALT" => VK_MENU,
                "SHIFT" => VK_SHIFT,
                "WIN" => VK_LWIN,
                _ => bail!("unknown modifier {modifier:?}"),
            };
            ensure!(unique.insert(code), "repeated modifier {modifier}");
            modifiers.push(code);
        }
        Ok(Self { modifiers, key })
    }
}

pub(crate) fn validate_chord(binding: &str) -> Result<()> {
    Chord::parse(binding).map(|_| ())
}

fn key_code(name: &str) -> Option<u16> {
    match name.as_bytes() {
        [key] if key.is_ascii_uppercase() || key.is_ascii_digit() => return Some(u16::from(*key)),
        _ => {}
    }
    if let Some(number) = name
        .strip_prefix('F')
        .and_then(|tail| tail.parse::<u16>().ok())
        && (1..=24).contains(&number)
    {
        return Some(VK_F1 + number - 1);
    }
    Some(match name {
        "SPACE" => VK_SPACE,
        "ENTER" => VK_RETURN,
        "ESC" | "ESCAPE" => VK_ESCAPE,
        "TAB" => VK_TAB,
        "BACKSPACE" => VK_BACK,
        "DELETE" => VK_DELETE,
        "INSERT" => VK_INSERT,
        "LEFT" => VK_LEFT,
        "RIGHT" => VK_RIGHT,
        "UP" => VK_UP,
        "DOWN" => VK_DOWN,
        "HOME" => VK_HOME,
        "END" => VK_END,
        "PAGEUP" => VK_PRIOR,
        "PAGEDOWN" => VK_NEXT,
        "COMMA" => VK_OEM_COMMA,
        "PERIOD" => VK_OEM_PERIOD,
        "MINUS" => VK_OEM_MINUS,
        "EQUALS" => VK_OEM_PLUS,
        "LEFTBRACKET" => VK_OEM_4,
        "RIGHTBRACKET" => VK_OEM_6,
        "SEMICOLON" => VK_OEM_1,
        "SLASH" => VK_OEM_2,
        "BACKSLASH" => VK_OEM_5,
        "APOSTROPHE" => VK_OEM_7,
        "GRAVE" => VK_OEM_3,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_parser_keeps_modifiers_and_rejects_ambiguous_sequences() {
        let chord = Chord::parse("Ctrl+Shift+Right").unwrap();
        assert_eq!(chord.modifiers, [VK_CONTROL, VK_SHIFT]);
        assert_eq!(chord.key, VK_RIGHT);
        assert!(Chord::parse("Ctrl+Ctrl+K").is_err());
        assert!(Chord::parse("Ctrl+K+S").is_err());
    }
}
