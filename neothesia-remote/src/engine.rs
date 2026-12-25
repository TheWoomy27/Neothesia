//! The one session that every client shares. It runs on its own thread and owns
//! the song, the piano and the sound output.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use midi_file::{
    MidiFile,
    midly::{MetaMessage, Smf, TrackEventKind},
};
use neothesia_core::config::Config;
use tokio::sync::{broadcast, oneshot};

use crate::{
    devices::{Output, Piano, PianoEvent},
    library::{Library, Memory, SongSettings},
    player::{Player, Sound},
    protocol::{ClientMessage, ServerMessage, Track},
};

/// Short enough that notes don't sound uneven
const PLAYING_TICK: Duration = Duration::from_millis(2);
const IDLE_TICK: Duration = Duration::from_millis(250);
const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Keep the sound output for a while, so a phone that drops off Wi-Fi doesn't wait for it
const OUTPUT_LINGER: Duration = Duration::from_secs(30);

pub enum Command {
    /// Answers with everything a new client has to know
    Join(oneshot::Sender<Vec<String>>),
    Leave,
    /// Like `Join`, for a client that is already counted but missed messages
    Snapshot(oneshot::Sender<Vec<String>>),
    Client(ClientMessage),
    Piano(PianoEvent),
    Quit,
}

/// Id and bytes of the open song, read by the web server
pub type SharedSong = Arc<Mutex<Option<(u64, Vec<u8>)>>>;

#[derive(Clone)]
pub struct Handle {
    pub commands: mpsc::Sender<Command>,
    pub messages: broadcast::Sender<String>,
    pub song: SharedSong,
}

pub fn spawn(songs: PathBuf, memory_path: PathBuf) -> (Handle, std::thread::JoinHandle<()>) {
    let (commands, receiver) = mpsc::channel();
    let handle = Handle {
        commands,
        messages: broadcast::channel(1024).0,
        song: Default::default(),
    };

    let thread = std::thread::Builder::new()
        .name("engine".into())
        .spawn({
            let handle = handle.clone();
            // Sound outputs can't move between threads, so create everything in here
            move || Engine::new(handle, songs, memory_path).run(receiver)
        })
        .expect("Failed to start the engine thread");

    (handle, thread)
}

struct OpenSong {
    id: u64,
    path: String,
    name: String,
    file: MidiFile,
    tracks: Vec<Track>,
    player: Player,
}

/// One bit for each channel that holds the key. Layered voices send every key twice.
struct HeldKeys([u16; 128]);

impl HeldKeys {
    /// Returns true when the key went from up to down, or the other way around
    fn update(&mut self, event: &PianoEvent) -> bool {
        let channels = &mut self.0[event.note as usize];
        let was_held = *channels != 0;
        if event.on {
            *channels |= 1 << event.channel;
        } else {
            *channels &= !(1 << event.channel);
        }
        was_held != (*channels != 0)
    }

    fn notes(&self) -> Vec<u8> {
        (0..128).filter(|n| self.0[*n as usize] != 0).collect()
    }
}

struct Engine {
    handle: Handle,
    config: Config,
    library: Library,
    memory: Memory,
    memory_path: PathBuf,

    song: Option<OpenSong>,
    last_song_id: u64,

    piano: Piano,
    held_keys: HeldKeys,
    output: Output,
    output_id: String,

    clients: usize,
    last_leave: Instant,
    /// Reused between ticks
    sound: Vec<Sound>,
}

impl Engine {
    fn new(handle: Handle, songs: PathBuf, memory_path: PathBuf) -> Self {
        let config = Config::new();
        let memory = Memory::load(&memory_path);

        Self {
            piano: Piano::new(config.input()),
            output_id: memory
                .output
                .clone()
                .unwrap_or_else(|| Output::default_id(&config)),
            library: Library::new(songs),
            handle,
            config,
            memory,
            memory_path,
            song: None,
            last_song_id: 0,
            held_keys: HeldKeys([0; 128]),
            output: Output::default(),
            clients: 0,
            last_leave: Instant::now(),
            sound: Vec::new(),
        }
    }

    fn run(mut self, commands: mpsc::Receiver<Command>) {
        self.poll();
        let mut last_poll = Instant::now();
        let mut last_tick = Instant::now();

        loop {
            let timeout = if self.is_playing() {
                PLAYING_TICK
            } else {
                IDLE_TICK
            };
            let command = commands.recv_timeout(timeout);

            // Bring the song up to date before the command, so it acts on the current position
            let now = Instant::now();
            self.tick(now - last_tick, now);
            last_tick = now;

            match command {
                Ok(Command::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(command) => self.command(command, now),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.play_sound();

            if last_poll.elapsed() >= POLL_INTERVAL {
                self.poll();
                last_poll = Instant::now();
            }
        }

        self.pause();
        self.play_sound();
        self.output.stop_all();
    }

    fn is_playing(&self) -> bool {
        self.song.as_ref().is_some_and(|s| s.player.is_playing())
    }

    fn tick(&mut self, delta: Duration, now: Instant) {
        if let Some(song) = &mut self.song
            && song.player.tick(delta, now, &mut self.sound)
        {
            self.send_state();
        }
    }

    fn play_sound(&mut self) {
        for sound in self.sound.drain(..) {
            match sound {
                Sound::Midi(channel, message) => self.output.midi_event(channel, message),
                Sound::StopAll => self.output.stop_all(),
            }
        }
    }

    fn pause(&mut self) {
        if let Some(song) = &mut self.song
            && song.player.is_playing()
        {
            song.player.pause(&mut self.sound);
            self.send_state();
        }
    }

    /// Notice devices and files that come and go
    fn poll(&mut self) {
        let commands = self.handle.commands.clone();
        let mut changed = self.piano.poll(move |event| {
            commands.send(Command::Piano(event)).ok();
        });
        if changed {
            self.held_keys = HeldKeys([0; 128]);
            self.send(&ServerMessage::HeldNotes { notes: Vec::new() });
        }

        if self.clients > 0 {
            let outputs = self.output.entries();
            changed |= self.output.poll(&self.output_id, &self.config);
            changed |= outputs != self.output.entries();

            if self.library.refresh() {
                self.send(&self.songs_message());
            }
        } else if self.last_leave.elapsed() > OUTPUT_LINGER {
            self.output.close();
        }

        if changed {
            self.send(&self.devices_message());
        }
    }

    fn command(&mut self, command: Command, now: Instant) {
        match command {
            Command::Join(reply) => {
                self.clients += 1;
                if self.clients == 1 {
                    self.library.refresh();
                    self.output.poll(&self.output_id, &self.config);
                }
                reply.send(self.snapshot()).ok();
            }
            Command::Snapshot(reply) => {
                reply.send(self.snapshot()).ok();
            }
            Command::Leave => {
                self.clients = self.clients.saturating_sub(1);
                if self.clients == 0 {
                    self.last_leave = now;
                    self.pause();
                }
            }
            Command::Piano(event) => self.piano_event(event, now),
            Command::Client(message) => self.client_message(message),
            Command::Quit => {}
        }
    }

    fn piano_event(&mut self, event: PianoEvent, now: Instant) {
        if !self.held_keys.update(&event) {
            return;
        }
        self.send(&ServerMessage::Note {
            note: event.note,
            on: event.on,
        });

        if event.on
            && let Some(song) = &mut self.song
            && song.player.user_note_on(event.note, now)
        {
            self.send_state();
        }
    }

    fn client_message(&mut self, message: ClientMessage) {
        match message {
            ClientMessage::Open { path } => {
                if let Err(err) = self.open(&path) {
                    log::error!("{path}: {err}");
                    let message = format!("Can't open {path}: {err}");
                    self.send(&ServerMessage::Error { message });
                }
                return;
            }
            ClientMessage::Close => {
                self.close();
                return;
            }
            ClientMessage::Output { id } => {
                self.output_id = id;
                self.output.poll(&self.output_id, &self.config);
                // Tell the new output which instruments the song uses
                if let Some(song) = &mut self.song {
                    let time = song.player.time();
                    song.player.seek_seconds(time, &mut self.sound);
                    self.send_state();
                }
                self.memory.output = Some(self.output_id.clone());
                self.save_memory();
                self.send(&self.devices_message());
                return;
            }
            _ => {}
        }

        let Some(song) = &mut self.song else {
            return;
        };
        let (player, sound) = (&mut song.player, &mut self.sound);
        match message {
            ClientMessage::Play => player.play(sound),
            ClientMessage::Pause => player.pause(sound),
            ClientMessage::Seek { time } => player.seek_seconds(time, sound),
            ClientMessage::StepMeasure { forward } => player.step_measure(forward, sound),
            ClientMessage::Speed { value } => {
                player.set_speed(value);
                self.remember_song();
            }
            ClientMessage::Loop { range } => {
                player.set_loop(range, sound);
                self.remember_song();
            }
            ClientMessage::Part { track, part } => {
                player.set_part(track, part, sound);
                let parts = player.parts().to_vec();
                self.send(&ServerMessage::Parts { parts });
                self.remember_song();
            }
            ClientMessage::Open { .. } | ClientMessage::Close | ClientMessage::Output { .. } => {}
        }
        self.send_state();
    }

    fn open(&mut self, path: &str) -> anyhow::Result<()> {
        let bytes = self.library.read(path)?;
        let smf = Smf::parse(&bytes)?;
        let file = MidiFile::from_smf(path, &smf).map_err(anyhow::Error::msg)?;
        let tracks = describe_tracks(&file, &smf);

        self.close();

        let mut player = Player::new(file.clone(), self.config.piano_range(), &mut self.sound);
        if let Some(settings) = self.memory.songs.get(path) {
            player.set_parts(settings.parts.clone(), &mut self.sound);
            player.set_speed(settings.speed);
            player.set_loop(settings.measure_loop, &mut self.sound);
        }

        let name = self.library.songs().iter().find(|s| s.path == path);
        let name = name.map_or_else(|| path.to_string(), |song| song.name.clone());

        self.last_song_id += 1;
        *self.handle.song.lock().unwrap() = Some((self.last_song_id, bytes));
        let song = OpenSong {
            id: self.last_song_id,
            path: path.to_string(),
            name,
            file,
            tracks,
            player,
        };
        self.send(&song_message(&song));
        self.song = Some(song);
        self.send_state();
        Ok(())
    }

    fn close(&mut self) {
        self.pause();
        if self.song.take().is_some() {
            *self.handle.song.lock().unwrap() = None;
            self.send(&ServerMessage::SongClosed);
        }
    }

    fn remember_song(&mut self) {
        let Some(song) = &self.song else {
            return;
        };
        self.memory.songs.insert(
            song.path.clone(),
            SongSettings {
                parts: song.player.parts().to_vec(),
                speed: song.player.speed(),
                measure_loop: song.player.measure_loop(),
            },
        );
        self.save_memory();
    }

    fn save_memory(&self) {
        if let Err(err) = self.memory.save(&self.memory_path) {
            log::error!("{}: {err}", self.memory_path.display());
        }
    }

    fn send(&self, message: &ServerMessage) {
        // Fails only when nobody is connected
        self.handle.messages.send(to_json(message)).ok();
    }

    fn send_state(&self) {
        if let Some(song) = &self.song {
            self.send(&state_message(&song.player));
        }
    }

    fn snapshot(&self) -> Vec<String> {
        let mut messages = vec![
            self.appearance_message(),
            self.songs_message(),
            self.devices_message(),
            ServerMessage::HeldNotes {
                notes: self.held_keys.notes(),
            },
        ];
        match &self.song {
            Some(song) => {
                messages.push(song_message(song));
                messages.push(state_message(&song.player));
            }
            None => messages.push(ServerMessage::SongClosed),
        }
        messages.iter().map(to_json).collect()
    }

    fn appearance_message(&self) -> ServerMessage {
        let range = self.config.piano_range();
        ServerMessage::Appearance {
            animation_speed: self.config.animation_speed(),
            first_key: *range.start(),
            last_key: *range.end(),
            colors: self
                .config
                .color_schema()
                .iter()
                .map(|c| [c.base.0, c.base.1, c.base.2, c.dark.0, c.dark.1, c.dark.2])
                .collect(),
        }
    }

    fn songs_message(&self) -> ServerMessage {
        ServerMessage::Songs {
            folder: self.library.root().display().to_string(),
            songs: self.library.songs().to_vec(),
        }
    }

    fn devices_message(&self) -> ServerMessage {
        ServerMessage::Devices {
            piano: self.piano.name(),
            output: self.output_id.clone(),
            output_ready: self.output.is_ready(),
            outputs: self.output.entries(),
        }
    }
}

fn to_json(message: &ServerMessage) -> String {
    serde_json::to_string(message).expect("Messages are always valid JSON")
}

fn song_message(song: &OpenSong) -> ServerMessage {
    ServerMessage::Song {
        id: song.id,
        path: song.path.clone(),
        name: song.name.clone(),
        length: song.player.length(),
        measures: song
            .file
            .measures
            .iter()
            .map(Duration::as_secs_f64)
            .collect(),
        tracks: song.tracks.clone(),
        parts: song.player.parts().to_vec(),
    }
}

fn state_message(player: &Player) -> ServerMessage {
    ServerMessage::State {
        time: player.time(),
        playing: player.is_playing(),
        speed: player.speed(),
        hold_at: player.hold_at(),
        measure_loop: player.measure_loop(),
    }
}

/// Tracks without notes only hold things like the tempo, so clients don't list them
fn describe_tracks(file: &MidiFile, smf: &Smf) -> Vec<Track> {
    file.tracks
        .iter()
        .zip(&smf.tracks)
        .filter(|(track, _)| !track.notes.is_empty())
        .map(|(track, events)| {
            let given_name = events.iter().find_map(|event| match event.kind {
                TrackEventKind::Meta(MetaMessage::TrackName(name)) => {
                    let name = String::from_utf8_lossy(name).trim().to_string();
                    (!name.is_empty()).then_some(name)
                }
                _ => None,
            });
            let instrument = if track.has_drums && !track.has_other_than_drums {
                "Drums"
            } else {
                let program = track.programs.first().map_or(0, |p| p.program);
                midi_file::INSTRUMENT_NAMES[program as usize]
            };

            Track {
                id: track.track_id,
                color_id: track.track_color_id,
                name: given_name.unwrap_or_else(|| instrument.to_string()),
                notes: track.notes.len(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_held_until_every_channel_lets_go() {
        let mut keys = HeldKeys([0; 128]);
        let event = |channel, on| PianoEvent {
            channel,
            note: 60,
            on,
        };
        assert!(keys.update(&event(0, true)));
        assert!(!keys.update(&event(1, true)));
        assert_eq!(keys.notes(), [60]);
        assert!(!keys.update(&event(0, false)));
        assert!(keys.update(&event(1, false)));
        assert!(keys.notes().is_empty());
        assert!(!keys.update(&event(1, false)));
    }
}
