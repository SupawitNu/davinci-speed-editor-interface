use std::collections::BTreeMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source, cpal, source::SineWave};

use super::audio_input::InputSelection;
use crate::{Outcome, routing::Action, speed_editor::Button};

pub(super) const STOP_BUTTON: &str = "STOP_PLAY";

pub(super) struct Sounds {
    pub(super) clips: BTreeMap<Button, PathBuf>,
    pub(super) volume: u8,
    pub(super) input: InputSelection,
}

pub(super) struct Soundboard {
    sounds: Sounds,
    playing: BTreeMap<Button, Player>,
    output: Option<AudioOutput>,
}

struct AudioOutput {
    stream: MixerDeviceSink,
    errors: mpsc::Receiver<cpal::Error>,
}

impl AudioOutput {
    fn open(device: cpal::Device) -> Result<Self> {
        let (send, errors) = mpsc::sync_channel(1);
        let mut stream = DeviceSinkBuilder::from_device(device)?
            .with_error_callback(move |error| {
                let _ = send.try_send(error);
            })
            .open_sink_or_fallback()?;
        stream.log_on_drop(false);
        Ok(Self { stream, errors })
    }
}

pub(super) fn send_test_tone(input: &InputSelection) -> Result<()> {
    let output = AudioOutput::open(input.playback()?)
        .with_context(|| format!("Open the audio route to {}", input.name))?;
    let player = Player::connect_new(output.stream.mixer());
    let duration = Duration::from_millis(600);
    player.append(SineWave::new(660.).amplify(0.08).take_duration(duration));
    let deadline = Instant::now() + Duration::from_secs(2);
    while !player.empty() && Instant::now() < deadline {
        if let Ok(error) = output.errors.try_recv() {
            return Err(error).context("Send test tone");
        }
        thread::sleep(Duration::from_millis(20));
    }
    ensure!(
        player.empty(),
        "The playback device did not finish the test tone."
    );
    Ok(())
}

impl Soundboard {
    pub(super) fn new(sounds: Sounds) -> Self {
        Self {
            sounds,
            playing: BTreeMap::new(),
            output: None,
        }
    }

    pub(super) fn check_ready(&mut self) -> Result<()> {
        let device = self.sounds.input.playback()?;
        self.output = Some(
            AudioOutput::open(device)
                .with_context(|| format!("Open the audio route to {}", self.sounds.input.name))?,
        );
        Ok(())
    }

    pub(super) fn stream_error(&self) -> Option<String> {
        let error = self.output.as_ref()?.errors.try_recv().ok()?;
        Some(format!(
            "Audio to {} stopped. {error}",
            self.sounds.input.name
        ))
    }

    pub(super) fn volume(&self) -> u8 {
        self.sounds.volume
    }

    pub(super) fn dispatch(&mut self, action: Action) -> Result<Outcome> {
        match action {
            Action::Press(button) if button.name() == Some(STOP_BUTTON) => {
                self.playing.clear();
            }
            Action::Press(button) => {
                let Some(path) = self.sounds.clips.get(&button) else {
                    return Ok(Outcome::Skipped);
                };
                let file = File::open(path)
                    .with_context(|| format!("Open audio clip {}", path.display()))?;
                let audio = Decoder::try_from(file)
                    .with_context(|| format!("Decode audio clip {}", path.display()))?;
                self.playing
                    .retain(|key, sink| *key != button && !sink.empty());
                let output = self.output.as_ref().context("Soundboard is paused")?;
                let player = Player::connect_new(output.stream.mixer());
                player.set_volume(f32::from(self.volume()) / 100.);
                player.append(audio);
                self.playing.insert(button, player);
            }
            Action::StepFrames(steps) => {
                self.sounds.volume =
                    (i64::from(self.volume()) + steps.clamp(-50, 50) * 2).clamp(0, 100) as u8;
                for sink in self.playing.values() {
                    sink.set_volume(f32::from(self.volume()) / 100.);
                }
            }
        }
        Ok(Outcome::Applied)
    }
}

#[cfg(test)]
mod tests {
    use rodio::cpal::traits::{DeviceTrait, HostTrait};
    use std::fs;

    use super::*;

    #[test]
    fn test_tone_requires_the_selected_virtual_input() {
        let missing = InputSelection {
            id: "missing-test-device".into(),
            name: "Unavailable test input".into(),
        };
        let error = send_test_tone(&missing).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Unavailable test input is unavailable")
        );
    }

    #[test]
    #[ignore = "requires a Windows default audio output"]
    fn plays_audio_and_stops_all_clips() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("cue.wav");
        let sample_rate = 8000u32;
        let data_len = sample_rate * 2 * 2;
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + data_len).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes()); // PCM
        wav.extend(1u16.to_le_bytes()); // Mono
        wav.extend(sample_rate.to_le_bytes());
        wav.extend((sample_rate * 2).to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(data_len.to_le_bytes());
        wav.resize(wav.len() + data_len as usize, 0);
        fs::write(&path, wav)?;

        let first = Button::named("CAM1").unwrap();
        let second = Button::named("CAM2").unwrap();
        let mut board = Soundboard::new(Sounds {
            clips: BTreeMap::from([(first, path.clone()), (second, path)]),
            volume: 50,
            input: InputSelection {
                id: "missing-test-device".into(),
                name: "Test input".into(),
            },
        });
        assert!(board.check_ready().is_err());
        let host = cpal::default_host();
        let id = host
            .default_output_device()
            .context("Default audio output")?
            .id()?;
        let playback = host.device_by_id(&id).context("Selected playback device")?;
        board.output = Some(AudioOutput::open(playback)?);
        board.dispatch(Action::Press(first))?;
        board.dispatch(Action::Press(second))?;
        let deadline = Instant::now() + Duration::from_secs(1);
        while board
            .playing
            .values()
            .any(|sink| sink.get_pos() < Duration::from_millis(100))
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(board.playing[&first].get_pos() > Duration::ZERO);
        assert!(board.playing[&second].get_pos() > Duration::ZERO);

        let previous_position = board.playing[&first].get_pos();
        board.dispatch(Action::Press(first))?;
        assert!(board.playing[&first].get_pos() < previous_position);
        assert_eq!(board.playing.len(), 2);
        board.dispatch(Action::StepFrames(3))?;
        assert_eq!(board.volume(), 56);
        assert!(board.playing.values().all(|sink| sink.volume() == 0.56));
        board.dispatch(Action::StepFrames(i64::MIN))?;
        assert_eq!(board.volume(), 0);
        board.dispatch(Action::StepFrames(i64::MAX))?;
        assert_eq!(board.volume(), 100);
        board.dispatch(Action::Press(Button::named(STOP_BUTTON).unwrap()))?;
        assert!(board.playing.is_empty());
        Ok(())
    }
}
