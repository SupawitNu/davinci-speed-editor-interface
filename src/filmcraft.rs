use std::env;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::control::Control;
use crate::{Action, Outcome};

pub(crate) struct FilmCraft(Control);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FilmCraftCommand {
    PlayPause,
    MarkIn,
    MarkOut,
    Split,
    PreviousEdit,
    NextEdit,
}

pub(crate) const DEFAULT_BINDINGS: [(&str, FilmCraftCommand); 4] = [
    ("STOP_PLAY", FilmCraftCommand::PlayPause),
    ("IN", FilmCraftCommand::MarkIn),
    ("OUT", FilmCraftCommand::MarkOut),
    ("SPLIT", FilmCraftCommand::Split),
];

#[cfg(windows)]
impl FilmCraftCommand {
    pub(crate) const ALL: [Self; 6] = [
        Self::PlayPause,
        Self::MarkIn,
        Self::MarkOut,
        Self::Split,
        Self::PreviousEdit,
        Self::NextEdit,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::PlayPause => "Play / Pause",
            Self::MarkIn => "Mark In",
            Self::MarkOut => "Mark Out",
            Self::Split => "Add Edit",
            Self::PreviousEdit => "Previous Edit",
            Self::NextEdit => "Next Edit",
        }
    }
}

impl FilmCraft {
    pub(crate) fn from_env(port: u16) -> Result<Self> {
        let token = env::var("FILMCRAFT_CONTROL_TOKEN")
            .context("set FILMCRAFT_CONTROL_TOKEN to the token used to start FilmCraft")?;
        Self::from_token(port, token)
    }

    pub(crate) fn from_token(port: u16, token: String) -> Result<Self> {
        ensure!(
            token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "FILMCRAFT_CONTROL_TOKEN must contain 64 hexadecimal characters"
        );
        Ok(Self(Control::new("FilmCraft", port, Some(token))))
    }

    pub(crate) fn dispatch(&mut self, action: Action) -> Result<Outcome> {
        match action {
            Action::StepFrames(frames) => self.step(frames)?,
            Action::Press(button) => {
                let Some((_, command)) = DEFAULT_BINDINGS
                    .iter()
                    .find(|(name, _)| Some(*name) == button.name())
                else {
                    return Ok(Outcome::Skipped);
                };
                self.apply(*command)?;
            }
        }
        Ok(Outcome::Applied)
    }

    pub(crate) fn step(&mut self, frames: i64) -> Result<()> {
        self.engine("playhead.step", json!({ "frames": frames }))
    }

    pub(crate) fn apply(&mut self, command: FilmCraftCommand) -> Result<()> {
        match command {
            FilmCraftCommand::PlayPause => {
                self.request("ui.playback", json!({ "action": "toggle" }))
            }
            FilmCraftCommand::MarkIn => {
                self.engine("markers.markIn", json!({ "target": "program" }))
            }
            FilmCraftCommand::MarkOut => {
                self.engine("markers.markOut", json!({ "target": "program" }))
            }
            FilmCraftCommand::Split => self.engine("sequence.addEdit", json!({})),
            FilmCraftCommand::PreviousEdit => self.engine("playhead.prevEdit", json!({})),
            FilmCraftCommand::NextEdit => self.engine("playhead.nextEdit", json!({})),
        }
    }

    #[cfg(windows)]
    pub(crate) fn check_ready(&mut self) -> Result<()> {
        self.request("perf.stats", json!({}))
    }

    fn engine(&mut self, command: &str, params: Value) -> Result<()> {
        self.0.engine(command, params).map(|_| ())
    }

    fn request(&mut self, method: &str, params: Value) -> Result<()> {
        self.0.request(method, params).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::speed_editor::Button;

    #[test]
    fn an_unanswered_edit_is_not_replayed_on_the_next_connection() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut filmcraft =
            FilmCraft::from_token(listener.local_addr().unwrap().port(), "a".repeat(64)).unwrap();
        let server = thread::spawn(move || {
            let (first, _) = listener.accept().unwrap();
            let mut first = BufReader::new(first);
            let split = read_request(&mut first);
            assert_eq!(split["params"]["command"], "sequence.addEdit");
            // Keep this connection open without replying past the client's deadline.
            let (second, _) = listener.accept().unwrap();
            let mut second = BufReader::new(second);
            let step = read_request(&mut second);
            assert_eq!(step["params"]["command"], "playhead.step");
            assert_eq!(step["params"]["params"]["frames"], -2);
            assert_eq!(step["id"], split["id"].as_u64().unwrap() + 1);
            let response = json!({ "id": step["id"], "ok": true });
            writeln!(second.get_mut(), "{response}").unwrap();
        });
        assert!(
            filmcraft
                .dispatch(Action::Press(Button::named("SPLIT").unwrap()))
                .is_err()
        );
        let result = filmcraft.dispatch(Action::StepFrames(-2)).unwrap();
        assert_eq!(result, Outcome::Applied);
        server.join().unwrap();
    }

    fn read_request(wire: &mut BufReader<TcpStream>) -> Value {
        wire.get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut line = String::new();
        wire.read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["token"], "a".repeat(64));
        request
    }
}
