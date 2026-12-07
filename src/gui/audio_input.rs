use anyhow::{Context, Result};
use rodio::cpal::{
    self, Device, DeviceDirection, DeviceId,
    traits::{DeviceTrait, HostTrait},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct InputSelection {
    pub(super) id: String,
    pub(super) name: String,
}

impl InputSelection {
    pub(super) fn list() -> Result<Vec<Self>> {
        let mut inputs: Vec<_> = routes()?.into_iter().map(|(input, _)| input).collect();
        inputs.sort_by(|first, second| first.name.cmp(&second.name));
        Ok(inputs)
    }

    pub(super) fn playback(&self) -> Result<Device> {
        routes()?
            .into_iter()
            .find(|(input, _)| input.id == self.id)
            .map(|(_, playback)| playback)
            .with_context(|| {
                format!(
                    "{} is unavailable. Reconnect it or choose another input device.",
                    self.name
                )
            })
    }
}

struct Endpoint {
    device: Device,
    id: DeviceId,
    name: String,
    direction: DeviceDirection,
    cable: &'static str,
}

fn routes() -> Result<Vec<(InputSelection, Device)>> {
    let host = cpal::default_host();
    let endpoints: Vec<_> = host
        .devices()
        .context("Read Windows audio devices")?
        .filter_map(|device| {
            let description = device.description().ok()?;
            let direction = description.direction();
            let name = description.name().to_owned();
            Some(Endpoint {
                cable: cable_name(&name, direction)?,
                id: device.id().ok()?,
                device,
                name,
                direction,
            })
        })
        .collect();
    let mut routes = Vec::new();
    for input in endpoints
        .iter()
        .filter(|endpoint| endpoint.direction == DeviceDirection::Input)
    {
        let mut playbacks = endpoints.iter().filter(|endpoint| {
            endpoint.direction == DeviceDirection::Output && endpoint.cable == input.cable
        });
        if let Some(playback) = playbacks.next()
            && playbacks.next().is_none()
        {
            routes.push((
                InputSelection {
                    id: input.id.to_string(),
                    name: input.name.clone(),
                },
                playback.device.clone(),
            ));
        }
    }
    Ok(routes)
}

fn cable_name(name: &str, direction: DeviceDirection) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    let (label, adapter) = name.rsplit_once(" (")?;
    let adapter = adapter.strip_suffix(')')?;
    let adapter = adapter
        .split_once("- ")
        .filter(|(prefix, _)| {
            !prefix.is_empty() && prefix.bytes().all(|byte| byte.is_ascii_digit())
        })
        .map_or(adapter, |(_, adapter)| adapter);
    let suffix = match direction {
        DeviceDirection::Input => " output",
        DeviceDirection::Output => " input",
        _ => return None,
    };
    let label = label.strip_suffix(suffix)?;
    match (label, adapter) {
        ("cable", "vb-audio virtual cable") => Some("cable"),
        ("cable-a", "vb-audio cable a") => Some("cable-a"),
        ("cable-b", "vb-audio cable b") => Some("cable-b"),
        ("cable-c", "vb-audio cable c") => Some("cable-c"),
        ("cable-d", "vb-audio cable d") => Some("cable-d"),
        ("hi-fi cable", "vb-audio hi-fi cable") => Some("hi-fi cable"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_matching_cable_endpoints_by_direction_and_adapter() {
        use DeviceDirection::{Input, Output};

        for (name, adapter, key) in [
            ("CABLE", "VB-Audio Virtual Cable", "cable"),
            ("CABLE-A", "VB-Audio Cable A", "cable-a"),
            ("CABLE-B", "VB-Audio Cable B", "cable-b"),
            ("CABLE-C", "VB-Audio Cable C", "cable-c"),
            ("CABLE-D", "VB-Audio Cable D", "cable-d"),
            ("Hi-Fi Cable", "VB-Audio Hi-Fi Cable", "hi-fi cable"),
        ] {
            assert_eq!(
                cable_name(&format!("{name} Output ({adapter})"), Input),
                Some(key)
            );
            assert_eq!(
                cable_name(&format!("{name} Input (2- {adapter})"), Output),
                Some(key)
            );
            assert_eq!(
                cable_name(&format!("{name} Output ({adapter})"), Output),
                None
            );
        }
        assert_eq!(cable_name("CABLE Output (Yeti GX)", Input), None);
        assert_eq!(cable_name("CABLE-A Output (VB-Audio Cable B)", Input), None);
        assert_eq!(cable_name("Microphone (Yeti GX)", Input), None);
    }
}
