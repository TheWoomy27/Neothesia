//! Finds the piano and the sound output, and reconnects when they come and go

use midi_file::midly::{MidiMessage, live::LiveEvent, num::u4};
use neothesia_core::config::Config;
use sound_output::{OutputConnection, OutputDescriptor, OutputManager};

use crate::protocol::OutputEntry;

const SYNTH: &str = "synth";

/// Software ports that show up on every Linux desktop
const VIRTUAL_PORTS: [&str; 4] = ["Midi Through", "PipeWire", "RtMidi", "MidiIo"];

/// ALSA ends port names with an address such as " 44:0", which changes on every plug-in
fn stable_name(port: &str) -> &str {
    match port.rsplit_once(' ') {
        Some((name, address))
            if address.contains(':') && address.chars().all(|c| c.is_ascii_digit() || c == ':') =>
        {
            name
        }
        _ => port,
    }
}

fn is_virtual(port: &str) -> bool {
    VIRTUAL_PORTS.iter().any(|name| port.starts_with(name))
}

/// "Portable Grand:Portable Grand MIDI 1" -> "Portable Grand MIDI 1"
fn short_name(port: &str) -> String {
    let name = stable_name(port);
    name.split_once(':').map_or(name, |(_, port)| port).into()
}

pub struct PianoEvent {
    pub channel: u8,
    pub note: u8,
    pub on: bool,
}

fn parse_note(data: &[u8]) -> Option<PianoEvent> {
    let LiveEvent::Midi { channel, message } = LiveEvent::parse(data).ok()? else {
        return None;
    };
    let (note, on) = match message {
        // Some keyboards send NoteOn with velocity 0 instead of NoteOff
        MidiMessage::NoteOn { key, vel } => (key, vel > 0),
        MidiMessage::NoteOff { key, .. } => (key, false),
        _ => return None,
    };
    Some(PianoEvent {
        channel: channel.as_int(),
        note: note.as_int(),
        on,
    })
}

pub struct Piano {
    manager: Option<midi_io::MidiInputManager>,
    wanted: Option<String>,
    connection: Option<(midi_io::MidiInputPort, midi_io::MidiInputConnection)>,
}

impl Piano {
    /// `wanted` is a port name, or None for the first piano that shows up
    pub fn new(wanted: Option<&str>) -> Self {
        Self {
            manager: midi_io::MidiInputManager::new()
                .inspect_err(|err| log::error!("{err}"))
                .ok(),
            wanted: wanted.map(|name| stable_name(name).to_string()),
            connection: None,
        }
    }

    pub fn name(&self) -> Option<String> {
        let (port, _) = self.connection.as_ref()?;
        Some(short_name(&port.to_string()))
    }

    /// Returns true when the piano was plugged in or unplugged
    pub fn poll(&mut self, on_note: impl Fn(PianoEvent) + Send + 'static) -> bool {
        let Some(manager) = &self.manager else {
            return false;
        };
        let ports = manager.inputs();

        let was_connected = self.connection.is_some();
        if let Some((port, _)) = &self.connection
            && !ports.contains(port)
        {
            log::info!("Piano disconnected: {port}");
            self.connection = None;
        }

        if self.connection.is_none()
            && let Some(port) = self.pick(&ports)
        {
            self.connection = midi_io::MidiInputManager::connect_input(port, move |data| {
                if let Some(event) = parse_note(data) {
                    on_note(event);
                }
            });
            if let Some((port, _)) = &self.connection {
                log::info!("Piano connected: {port}");
            }
            // Also covers a quick unplug and plug between two polls
            return true;
        }

        was_connected != self.connection.is_some()
    }

    fn pick(&self, ports: &[midi_io::MidiInputPort]) -> Option<midi_io::MidiInputPort> {
        let wanted = ports
            .iter()
            .find(|port| Some(stable_name(&port.to_string())) == self.wanted.as_deref());
        wanted
            .or_else(|| ports.iter().find(|port| !is_virtual(&port.to_string())))
            .cloned()
    }
}

/// Open only while somebody is connected, so the PC is not kept busy all day
#[derive(Default)]
pub struct Output {
    manager: Option<OutputManager>,
    /// Full name of the connected port
    connected: Option<String>,
}

impl Output {
    pub fn is_ready(&self) -> bool {
        self.connected.is_some()
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn default_id(config: &Config) -> String {
        match config.output() {
            Some(name) if !name.contains("Synth") && name != "No Output" => {
                stable_name(name).to_string()
            }
            _ => SYNTH.to_string(),
        }
    }

    pub fn entries(&self) -> Vec<OutputEntry> {
        let Some(manager) = &self.manager else {
            return Vec::new();
        };
        manager
            .outputs()
            .iter()
            .filter_map(|output| {
                let name = output.to_string();
                match output {
                    OutputDescriptor::Synth(_) => Some(OutputEntry {
                        id: SYNTH.into(),
                        name: "PC synth".into(),
                    }),
                    OutputDescriptor::MidiOut(_) if !is_virtual(&name) => Some(OutputEntry {
                        id: stable_name(&name).into(),
                        name: short_name(&name),
                    }),
                    _ => None,
                }
            })
            .collect()
    }

    /// Connect to `id` if needed, and notice when the device is gone.
    /// Returns true when the output changed.
    pub fn poll(&mut self, id: &str, config: &Config) -> bool {
        let find = |manager: &OutputManager| {
            manager.outputs().into_iter().find(|output| match output {
                OutputDescriptor::Synth(_) => id == SYNTH,
                OutputDescriptor::MidiOut(_) => stable_name(&output.to_string()) == id,
                OutputDescriptor::DummyOutput => false,
            })
        };

        let manager = self.manager.get_or_insert_default();
        let mut found = find(manager);
        if found.is_none() && id == SYNTH {
            // There was no sound card when the manager was made, look again
            *manager = OutputManager::new();
            found = find(manager);
        }

        let name = found.as_ref().map(ToString::to_string);
        if name == self.connected {
            return false;
        }

        manager.connection().stop_all();
        // Start from nothing, as reconnecting to an equal descriptor does nothing
        manager.connect(OutputDescriptor::DummyOutput);
        if let Some(output) = found {
            manager.connect(match output {
                OutputDescriptor::Synth(_) => OutputDescriptor::Synth(config.soundfont_path()),
                output => output,
            });
            manager.connection().set_gain(config.audio_gain());
        }

        let is_connected = !matches!(manager.connection(), OutputConnection::DummyOutput);
        let connected = name.filter(|_| is_connected);
        let changed = connected != self.connected;
        if changed {
            log::info!("Sound output: {}", connected.as_deref().unwrap_or("none"));
        }
        self.connected = connected;
        changed
    }

    pub fn midi_event(&self, channel: u4, message: MidiMessage) {
        if let Some(manager) = &self.manager {
            manager.connection().midi_event(channel, message);
        }
    }

    pub fn stop_all(&self) {
        if let Some(manager) = &self.manager {
            manager.connection().stop_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_names_ignore_the_alsa_address() {
        let port = "Portable Grand:Portable Grand MIDI 1 44:0";
        assert_eq!(stable_name(port), "Portable Grand:Portable Grand MIDI 1");
        assert_eq!(short_name(port), "Portable Grand MIDI 1");
        assert_eq!(stable_name("Some Piano"), "Some Piano");
        assert_eq!(short_name("Some Piano"), "Some Piano");
    }

    #[test]
    fn parses_only_notes() {
        let on = parse_note(&[0x92, 60, 80]).unwrap();
        assert_eq!((on.channel, on.note, on.on), (2, 60, true));
        assert!(!parse_note(&[0x90, 60, 0]).unwrap().on);
        assert!(!parse_note(&[0x80, 60, 64]).unwrap().on);
        // Active sensing, clock, pedal, system exclusive and garbage
        for data in [
            &[0xFE][..],
            &[0xF8],
            &[0xB0, 64, 127],
            &[0xF0, 0x43, 0xF7],
            &[],
            &[0x90],
        ] {
            assert!(parse_note(data).is_none(), "{data:?}");
        }
    }
}
