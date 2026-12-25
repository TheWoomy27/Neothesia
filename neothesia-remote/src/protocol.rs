//! JSON messages exchanged with the clients. `neothesia-web/www/app.js` is the other end.
//! Times are seconds from the start of the song, negative during the lead-in.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartMode {
    /// The user plays it, the song waits for the right keys
    Play,
    /// Played by the synth or MIDI device
    Listen,
    Mute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub mode: PartMode,
    pub visible: bool,
}

/// First and last measure to repeat, counted from 0
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasureLoop {
    pub first: usize,
    pub last: usize,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Open { path: String },
    Close,
    Play,
    Pause,
    Seek { time: f64 },
    StepMeasure { forward: bool },
    Speed { value: f32 },
    Loop { range: Option<MeasureLoop> },
    Part { track: usize, part: Part },
    Output { id: String },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SongEntry {
    /// Relative to the songs folder
    pub path: String,
    pub name: String,
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OutputEntry {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Track {
    pub id: usize,
    pub color_id: usize,
    pub name: String,
    pub notes: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Appearance {
        animation_speed: f32,
        first_key: u8,
        last_key: u8,
        /// Base and dark rgb for each track color
        colors: Vec<[u8; 6]>,
    },
    Songs {
        folder: String,
        songs: Vec<SongEntry>,
    },
    Song {
        /// The MIDI file is served at `/song/{id}`
        id: u64,
        path: String,
        name: String,
        length: f64,
        measures: Vec<f64>,
        tracks: Vec<Track>,
        parts: Vec<Part>,
    },
    SongClosed,
    Parts {
        parts: Vec<Part>,
    },
    State {
        time: f64,
        playing: bool,
        speed: f32,
        /// The song will not go past this point until the user plays the right keys
        hold_at: Option<f64>,
        #[serde(rename = "loop")]
        measure_loop: Option<MeasureLoop>,
    },
    Devices {
        piano: Option<String>,
        output: String,
        output_ready: bool,
        outputs: Vec<OutputEntry>,
    },
    Note {
        note: u8,
        on: bool,
    },
    /// All keys that are down right now
    HeldNotes {
        notes: Vec<u8>,
    },
    Error {
        message: String,
    },
}
