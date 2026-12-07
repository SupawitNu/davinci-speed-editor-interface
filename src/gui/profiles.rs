use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{ErrorKind, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::audio_input::InputSelection;
use super::lightcraft::{Profiles, Workflow, menu_key};
use super::soundboard::{STOP_BUTTON, Sounds};
use crate::filmcraft::{DEFAULT_BINDINGS, FilmCraftCommand};
use crate::shortcuts::{self, JogBindings, Shortcuts};
use crate::speed_editor::{Button, button_names};

pub(super) const SENSITIVITY_RANGE: std::ops::RangeInclusive<u32> = 10..=400;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Template {
    #[serde(rename = "film_craft")]
    Film,
    #[serde(rename = "light_craft")]
    Light,
    #[serde(rename = "light_craft_develop")]
    LightDevelop,
    #[serde(rename = "photo_craft")]
    Photo,
    Soundboard,
}

impl Template {
    const ALL: [Self; 5] = [
        Self::Film,
        Self::Light,
        Self::LightDevelop,
        Self::Photo,
        Self::Soundboard,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Film => "FilmCraft",
            Self::Light | Self::LightDevelop => "LightCraft",
            Self::Photo => "PhotoCraft",
            Self::Soundboard => "Soundboard",
        }
    }

    pub(super) fn profile(self) -> Profile {
        let name = self.name();
        let executable = format!("{}.exe", name.to_ascii_lowercase());
        let roots: Vec<_> = [
            env::var_os("ProgramFiles").map(PathBuf::from),
            env::var_os("ProgramFiles").map(|root| PathBuf::from(root).join("ArtCraft")),
            env::var_os("LOCALAPPDATA").map(|root| PathBuf::from(root).join("Programs")),
        ]
        .into_iter()
        .flatten()
        .collect();
        let default_path = roots
            .first()
            .map(|root| root.join(name).join(&executable))
            .unwrap_or_else(|| PathBuf::from(&executable));
        let path = if self == Self::Soundboard {
            PathBuf::new()
        } else {
            roots
                .iter()
                .map(|root| root.join(name).join(&executable))
                .find(|path| path.is_file())
                .unwrap_or(default_path)
        };
        let (sensitivity, output) = match self {
            Self::Film => (
                100,
                Output::FilmCraft {
                    bindings: DEFAULT_BINDINGS
                        .into_iter()
                        .map(|(button, command)| Binding::new(button, Some(command)))
                        .collect(),
                },
            ),
            Self::Light => (
                25,
                Output::Shortcuts {
                    bindings: LIGHTCRAFT_KEYS
                        .iter()
                        .map(|(button, keys, _)| Binding::new(button, keys.to_string()))
                        .collect(),
                    jog_forward: "Right".into(),
                    jog_backward: "Left".into(),
                },
            ),
            Self::LightDevelop => (
                35,
                Output::Shortcuts {
                    bindings: DEVELOP_KEYS
                        .iter()
                        .map(|(button, keys, _)| Binding::new(button, keys.to_string()))
                        .collect(),
                    jog_forward: String::new(),
                    jog_backward: String::new(),
                },
            ),
            Self::Photo => (
                20,
                Output::Shortcuts {
                    bindings: PHOTOCRAFT_KEYS
                        .iter()
                        .map(|(button, keys, _)| Binding::new(button, keys.to_string()))
                        .collect(),
                    jog_forward: "Ctrl+Equals".into(),
                    jog_backward: "Ctrl+Minus".into(),
                },
            ),
            Self::Soundboard => (
                100,
                Output::Soundboard {
                    bindings: (1..=9)
                        .map(|number| Binding::new(&format!("CAM{number}"), None))
                        .collect(),
                    volume: 50,
                    input: None,
                },
            ),
        };
        Profile {
            template: Some(self),
            label: None,
            path,
            sensitivity,
            invert: false,
            acceleration: default_acceleration(),
            dial_tool: 0,
            output,
        }
    }

    pub(super) fn describe_key(self, keys: &str) -> Option<&'static str> {
        let known = match self {
            Self::Film | Self::Soundboard => return None,
            Self::Light => LIGHTCRAFT_KEYS,
            Self::LightDevelop => DEVELOP_KEYS,
            Self::Photo => PHOTOCRAFT_KEYS,
        };
        known
            .iter()
            .find(|(_, binding, _)| binding.eq_ignore_ascii_case(keys))
            .map(|(_, _, description)| *description)
    }
}

const DEVELOP_KEYS: &[(&str, &str, &str)] = &[
    ("IN", "Ctrl+Z", "Undo"),
    ("CAM1", "Ctrl+Shift+Z", "Redo"),
    ("FULL_VIEW", "D", "Detail view"),
];

const LIGHTCRAFT_KEYS: &[(&str, &str, &str)] = &[
    ("IN", "P", "Flag as pick"),
    ("RIPL_DEL", "X", "Flag as rejected"),
    ("ESC", "U", "Clear flag"),
    ("CAM1", "1", "One star"),
    ("CAM2", "2", "Two stars"),
    ("CAM3", "3", "Three stars"),
    ("CAM4", "4", "Four stars"),
    ("CAM5", "5", "Five stars"),
    ("FULL_VIEW", "D", "Detail view"),
    ("TIMELINE", "G", "Photo grid"),
];

const PHOTOCRAFT_KEYS: &[(&str, &str, &str)] = &[
    ("STOP_PLAY", "Ctrl+0", "Fit on screen"),
    ("ESC", "Ctrl+Z", "Undo"),
    ("CAM1", "V", "Move tool"),
    ("CAM2", "B", "Brush tool"),
    ("CAM3", "C", "Crop tool"),
    ("CAM4", "Z", "Zoom tool"),
];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Binding<T> {
    pub(super) button: String,
    pub(super) command: T,
}

impl<T> Binding<T> {
    pub(super) fn new(button: &str, command: T) -> Self {
        Self {
            button: button.into(),
            command,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Output {
    FilmCraft {
        bindings: Vec<Binding<Option<FilmCraftCommand>>>,
    },
    Shortcuts {
        bindings: Vec<Binding<String>>,
        jog_forward: String,
        jog_backward: String,
    },
    Soundboard {
        bindings: Vec<Binding<Option<PathBuf>>>,
        volume: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<InputSelection>,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Profile {
    pub(super) template: Option<Template>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) label: Option<String>,
    pub(super) path: PathBuf,
    pub(super) sensitivity: u32,
    pub(super) invert: bool,
    #[serde(default = "default_acceleration")]
    pub(super) acceleration: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) dial_tool: usize,
    pub(super) output: Output,
}

pub(super) enum Bindings {
    Native(BTreeMap<Button, FilmCraftCommand>),
    Light {
        workflow: Workflow,
        keys: Option<Box<Shortcuts>>,
    },
    Shortcuts(Box<Shortcuts>),
    Sounds(Sounds),
}

impl Profile {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            template: None,
            label: None,
            path,
            sensitivity: 100,
            invert: false,
            acceleration: default_acceleration(),
            dial_tool: 0,
            output: Output::Shortcuts {
                bindings: Vec::new(),
                jog_forward: "Right".into(),
                jog_backward: "Left".into(),
            },
        }
    }

    pub(super) fn name(&self) -> &str {
        if let Some(name) = &self.label {
            return name;
        }
        match self.template {
            Some(Template::Light) => "Cull",
            Some(Template::LightDevelop) => "Develop",
            _ => self.program_name(),
        }
    }

    pub(super) fn program_name(&self) -> &str {
        if let Some(template) = self.template {
            return template.name();
        }
        self.path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Program")
    }

    pub(super) fn light_workflow(&self) -> Option<Workflow> {
        match self.template {
            Some(Template::Light) => Some(Workflow::Cull),
            Some(Template::LightDevelop) => Some(Workflow::Develop),
            _ => None,
        }
    }

    pub(super) fn counts_per_step(&self) -> NonZeroU32 {
        let sensitivity = self
            .sensitivity
            .clamp(*SENSITIVITY_RANGE.start(), *SENSITIVITY_RANGE.end());
        NonZeroU32::new(1_200_000 / sensitivity).unwrap()
    }

    pub(super) fn compile(&self) -> Result<Bindings> {
        ensure!(
            matches!(self.output, Output::Soundboard { .. }) || self.path.is_file(),
            "Choose the installed program's .exe file first."
        );
        match &self.output {
            Output::FilmCraft { bindings } => {
                unique_buttons(bindings)?;
                let commands = bindings
                    .iter()
                    .filter_map(|binding| Some((Button::named(&binding.button)?, binding.command?)))
                    .collect();
                Ok(Bindings::Native(commands))
            }
            Output::Soundboard {
                bindings,
                volume,
                input,
            } => {
                unique_buttons(bindings)?;
                ensure!(
                    bindings
                        .iter()
                        .all(|binding| !binding.button.eq_ignore_ascii_case(STOP_BUTTON)),
                    "STOP/PLAY is reserved for stopping all clips."
                );
                let clips = bindings
                    .iter()
                    .filter_map(|binding| {
                        Some((Button::named(&binding.button)?, binding.command.clone()?))
                    })
                    .collect();
                Ok(Bindings::Sounds(Sounds {
                    clips,
                    volume: (*volume).min(100),
                    input: input
                        .clone()
                        .context("Choose a virtual Input device for Soundboard.")?,
                }))
            }
            Output::Shortcuts {
                bindings,
                jog_forward,
                jog_backward,
            } => {
                unique_buttons(bindings)?;
                let workflow = self.light_workflow();
                ensure!(
                    workflow.is_none() || bindings.iter().all(|binding| !menu_key(&binding.button)),
                    "JOG and STOP/PLAY are reserved for LightCraft menus. Move their old bindings to free buttons."
                );
                let buttons: BTreeMap<_, _> = bindings
                    .iter()
                    .filter(|binding| !binding.command.trim().is_empty())
                    .map(|binding| (binding.button.clone(), binding.command.clone()))
                    .collect();
                let jog = (workflow.is_none()
                    && !(jog_forward.trim().is_empty() && jog_backward.trim().is_empty()))
                .then(|| JogBindings {
                    forward: jog_forward.clone(),
                    backward: jog_backward.clone(),
                });
                let executable = self
                    .path
                    .file_name()
                    .and_then(|file| file.to_str())
                    .context("Choose a Windows executable")?
                    .to_owned();
                if let Some(workflow) = workflow
                    && buttons.is_empty()
                {
                    return Ok(Bindings::Light {
                        workflow,
                        keys: None,
                    });
                }
                let shortcuts = Shortcuts::from_profile(
                    shortcuts::Profile {
                        executable,
                        buttons,
                        jog,
                    },
                    Some(&self.path),
                )?;
                if let Some(workflow) = workflow {
                    Ok(Bindings::Light {
                        workflow,
                        keys: Some(Box::new(shortcuts)),
                    })
                } else {
                    Ok(Bindings::Shortcuts(Box::new(shortcuts)))
                }
            }
        }
    }
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn default_acceleration() -> bool {
    true
}

fn unique_buttons<T>(bindings: &[Binding<T>]) -> Result<()> {
    let mut unique = BTreeSet::new();
    for binding in bindings {
        let button = Button::named(&binding.button)
            .with_context(|| format!("Unknown button {}", binding.button))?;
        ensure!(
            unique.insert(button),
            "{button} is assigned twice. Choose a different button."
        );
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Settings {
    pub(super) profiles: Vec<Profile>,
    pub(super) selected: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            profiles: Template::ALL.map(Template::profile).into(),
            selected: 0,
        }
    }
}

pub(super) fn settings_file() -> Result<PathBuf> {
    let appdata =
        env::var_os("LOCALAPPDATA").context("Windows local app data folder is unavailable")?;
    Ok(PathBuf::from(appdata)
        .join("Speed Editor Bridge")
        .join("profiles.json"))
}

impl Settings {
    pub(super) fn light_profiles(&self) -> Profiles {
        let current = &self.profiles[self.selected];
        let entries = self
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, profile)| {
                profile.light_workflow().is_some()
                    && profile
                        .path
                        .as_os_str()
                        .eq_ignore_ascii_case(current.path.as_os_str())
            })
            .map(|(index, profile)| (index, profile.name().to_owned()))
            .collect();
        Profiles {
            entries,
            active: self.selected,
            dial_tool: current.dial_tool,
            acceleration: current.acceleration,
        }
    }

    pub(super) fn duplicate_selected(&mut self) {
        let mut copy = self.profiles[self.selected].clone();
        let name = copy.name().to_owned();
        let used = |label: &str| {
            self.profiles.iter().any(|profile| {
                profile.program_name() == copy.program_name() && profile.name() == label
            })
        };
        let label = (2..)
            .map(|number| format!("{name} {number}"))
            .find(|candidate| !used(candidate))
            .expect("an available profile name");
        copy.label = Some(label);
        self.profiles.insert(self.selected + 1, copy);
        self.selected += 1;
    }

    pub(super) fn load(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error).context("Read saved profiles"),
        };
        let mut settings: Self = serde_json::from_slice(&bytes).context("Read saved profiles")?;
        for template in Template::ALL {
            if !settings
                .profiles
                .iter()
                .any(|profile| profile.template == Some(template))
            {
                let mut profile = template.profile();
                if template == Template::LightDevelop
                    && let Some(cull) = settings
                        .profiles
                        .iter()
                        .find(|profile| profile.template == Some(Template::Light))
                {
                    profile.path.clone_from(&cull.path);
                }
                settings.profiles.push(profile);
            }
        }
        settings.selected = settings.selected.min(settings.profiles.len() - 1);
        for profile in &mut settings.profiles {
            migrate_light_menu_bindings(profile);
        }
        Ok(settings)
    }

    pub(super) fn save(&self, path: &Path) -> Result<()> {
        let directory = path.parent().context("Find the profile directory")?;
        fs::create_dir_all(directory).context("Create the profile directory")?;
        let mut pending =
            tempfile::NamedTempFile::new_in(directory).context("Create a profile file")?;
        serde_json::to_writer_pretty(pending.as_file_mut(), self).context("Write profiles")?;
        pending.as_file_mut().flush().context("Flush profiles")?;
        pending.persist(path).context("Save profiles")?;
        Ok(())
    }
}

fn migrate_light_menu_bindings(profile: &mut Profile) {
    let Some(workflow) = profile.light_workflow() else {
        return;
    };
    let Output::Shortcuts { bindings, .. } = &mut profile.output else {
        return;
    };
    let default_shortcut = match workflow {
        Workflow::Cull => "P",
        Workflow::Develop => "Ctrl+Z",
    };
    if let Some(previous) = bindings.iter().position(|binding| {
        binding.button.eq_ignore_ascii_case("STOP_PLAY")
            && binding
                .command
                .trim()
                .eq_ignore_ascii_case(default_shortcut)
    }) {
        let occupied = bindings
            .iter()
            .position(|binding| binding.button.eq_ignore_ascii_case("IN"));
        if let Some(occupied) = occupied
            && let Some(free) = free_light_button(bindings)
        {
            bindings[occupied].button = free.into();
            bindings[previous].button = "IN".into();
        } else if occupied.is_none() {
            bindings[previous].button = "IN".into();
        }
    }
    for index in 0..bindings.len() {
        if !menu_key(&bindings[index].button) {
            continue;
        }
        if let Some(button) = free_light_button(bindings) {
            bindings[index].button = button.into();
        }
    }
}

fn free_light_button(bindings: &[Binding<String>]) -> Option<&'static str> {
    ["IN", "OUT"]
        .into_iter()
        .chain(button_names())
        .filter(|button| !menu_key(button))
        .find(|button| {
            bindings
                .iter()
                .all(|old| !old.button.eq_ignore_ascii_case(button))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_and_user_edits_round_trip() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("profiles.json");
        let mut settings = Settings::load(&file).unwrap();
        assert_eq!(
            settings
                .profiles
                .iter()
                .map(Profile::name)
                .collect::<Vec<_>>(),
            ["FilmCraft", "Cull", "Develop", "PhotoCraft", "Soundboard"]
        );
        settings.profiles[0].sensitivity = 145;
        settings.profiles[1].invert = true;
        settings.profiles[2].acceleration = false;
        settings.selected = 2;
        settings.duplicate_selected();
        assert_eq!(settings.profiles[3].name(), "Develop 2");
        assert_eq!(settings.profiles[3].program_name(), "LightCraft");
        assert!(!settings.light_profiles().acceleration);
        assert_eq!(
            settings.light_profiles().entries,
            vec![
                (1, "Cull".into()),
                (2, "Develop".into()),
                (3, "Develop 2".into()),
            ]
        );
        settings.save(&file).unwrap();
        assert_eq!(Settings::load(&file).unwrap(), settings);
    }

    #[test]
    fn existing_settings_get_soundboard_and_preserve_clip_profiles() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("profiles.json");
        let mut old = Settings::default();
        old.profiles
            .retain(|profile| profile.template != Some(Template::Soundboard));
        old.selected = 2;
        old.save(&file).unwrap();

        let mut settings = Settings::load(&file).unwrap();
        assert_eq!(settings.selected, 2);
        assert_eq!(settings.profiles[..old.profiles.len()], old.profiles);
        let soundboard = settings.profiles.last_mut().unwrap();
        assert_eq!(soundboard.name(), "Soundboard");
        assert!(soundboard.compile().is_err());
        let Output::Soundboard {
            bindings,
            volume,
            input,
        } = &mut soundboard.output
        else {
            panic!("Expected soundboard bindings");
        };
        let clip = directory.path().join("cue.wav");
        bindings[0].command = Some(clip.clone());
        *volume = 24;
        *input = Some(InputSelection {
            id: "test-input-id".into(),
            name: "CABLE Output".into(),
        });
        let Bindings::Sounds(sounds) = soundboard.compile().unwrap() else {
            panic!("Expected soundboard commands");
        };
        assert_eq!(sounds.volume, 24);
        assert_eq!(sounds.input.id, "test-input-id");
        assert_eq!(
            sounds.clips,
            BTreeMap::from([(Button::named("CAM1").unwrap(), clip)])
        );
        settings.selected = settings.profiles.len() - 1;
        settings.duplicate_selected();
        assert_eq!(settings.profiles[settings.selected].name(), "Soundboard 2");
        settings.save(&file).unwrap();
        assert_eq!(Settings::load(&file).unwrap(), settings);
    }

    #[test]
    fn legacy_lightcraft_menus_keep_their_previous_actions_on_free_buttons() {
        let mut cull = Template::Light.profile();
        let mut develop = Template::LightDevelop.profile();
        for (profile, shortcut) in [(&mut cull, "P"), (&mut develop, "Ctrl+Z")] {
            let Output::Shortcuts { bindings, .. } = &mut profile.output else {
                panic!()
            };
            bindings
                .iter_mut()
                .find(|binding| binding.button == "IN")
                .unwrap()
                .button = "STOP_PLAY".into();
            bindings.push(Binding::new("IN", "F8".into()));
            migrate_light_menu_bindings(profile);
            let Output::Shortcuts { bindings, .. } = &profile.output else {
                panic!()
            };
            assert!(
                bindings
                    .iter()
                    .any(|binding| binding.button == "IN" && binding.command == shortcut)
            );
            assert!(
                bindings
                    .iter()
                    .any(|binding| binding.button == "OUT" && binding.command == "F8")
            );
            assert!(bindings.iter().all(|binding| !menu_key(&binding.button)));
        }
    }
}
