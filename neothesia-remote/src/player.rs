//! Song playback without any input or output, so it can be tested on its own

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    time::{Duration, Instant},
};

use midi_file::{
    MidiEvent, MidiFile, PlaybackState,
    midly::{
        MidiMessage,
        num::{u4, u7},
    },
};

use crate::protocol::{MeasureLoop, Part, PartMode};

const LEAD_IN: Duration = Duration::from_secs(3);
/// A key pressed this long before its note still counts
const EARLY_PRESS: Duration = Duration::from_millis(500);
const DRUM_CHANNEL: u8 = 9;
/// Seeking stops this much before the target, so notes that start right on it are played
const SEEK_MARGIN: Duration = Duration::from_millis(1);

const SUSTAIN_PEDAL: u8 = 64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sound {
    Midi(u4, MidiMessage),
    StopAll,
}

pub struct Player {
    file: MidiFile,
    playback: PlaybackState,
    parts: Vec<Part>,
    speed: f32,
    measure_loop: Option<MeasureLoop>,
    keys: std::ops::RangeInclusive<u8>,

    /// Channels that have at least one track in `Listen` mode
    audible_channels: BTreeSet<u8>,
    /// Start times of the notes that the user has to play
    targets: Vec<Duration>,
    waiting_for: HashSet<u8>,
    pressed_early: HashMap<u8, Instant>,
    /// Notes the user has to play that have started and not ended yet
    running_targets: HashSet<u8>,
}

impl Player {
    pub fn new(file: MidiFile, keys: std::ops::RangeInclusive<u8>, sound: &mut Vec<Sound>) -> Self {
        let parts = default_parts(&file);
        let mut playback = PlaybackState::new(LEAD_IN, file.tracks.clone());
        playback.pause();

        let mut player = Self {
            file,
            playback,
            parts,
            speed: 1.0,
            measure_loop: None,
            keys,
            audible_channels: Default::default(),
            targets: Vec::new(),
            waiting_for: Default::default(),
            pressed_early: Default::default(),
            running_targets: Default::default(),
        };
        player.parts_changed(sound);
        player
    }

    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn measure_loop(&self) -> Option<MeasureLoop> {
        self.measure_loop
    }

    pub fn is_playing(&self) -> bool {
        !self.playback.is_paused()
    }

    pub fn length(&self) -> f64 {
        self.playback.last_note_end().as_secs_f64()
    }

    /// Song position in seconds, negative during the lead-in
    pub fn time(&self) -> f64 {
        self.playback.time().as_secs_f64() - LEAD_IN.as_secs_f64()
    }

    /// The next moment at which the song has to wait for the user
    pub fn hold_at(&self) -> Option<f64> {
        if !self.waiting_for.is_empty() {
            return Some(self.time());
        }
        let now = self.playback.time();
        let next = self.targets.partition_point(|t| *t + LEAD_IN <= now);
        self.targets.get(next).map(Duration::as_secs_f64)
    }

    /// Advance the song. Returns true when clients need to hear about it.
    pub fn tick(&mut self, delta: Duration, now: Instant, sound: &mut Vec<Sound>) -> bool {
        self.pressed_early
            .retain(|_, pressed| now.duration_since(*pressed) <= EARLY_PRESS);

        if !self.is_playing() || !self.waiting_for.is_empty() {
            return false;
        }

        let mut step = delta.mul_f32(self.speed);
        let mut jump_to = None;
        if let Some(measures) = self.measure_loop {
            // Stop short of the end, or the next measure's first note would slip in
            let end = (self.loop_end(measures) + LEAD_IN).min(self.playback.length());
            let left = (end - SEEK_MARGIN).saturating_sub(self.playback.time());
            if step >= left {
                step = left;
                jump_to = Some(self.measure_start(measures.first));
            }
        }

        let mut changed = false;
        let events: Vec<MidiEvent> = self.playback.update(step).into_iter().cloned().collect();
        for event in &events {
            changed |= self.song_event(event, sound);
        }

        if !self.waiting_for.is_empty() {
            return true;
        }

        if let Some(start) = jump_to {
            self.seek(start, sound);
            return true;
        }

        if self.playback.is_finished() {
            self.pause(sound);
            return true;
        }

        changed
    }

    /// Returns true when the note was a target for the user
    fn song_event(&mut self, event: &MidiEvent, sound: &mut Vec<Sound>) -> bool {
        let channel = u4::new(event.channel);
        match self.parts[event.track_id].mode {
            PartMode::Listen => {
                sound.push(Sound::Midi(channel, event.message));
                false
            }
            PartMode::Play => match event.message {
                MidiMessage::NoteOn { key, .. } => self.target_started(event.channel, key.as_int()),
                MidiMessage::NoteOff { key, .. } => {
                    self.running_targets.remove(&key.as_int());
                    false
                }
                // Pedals and such may shape another track on the same channel. When nothing
                // else uses the channel, stay away from the sound the user is playing with.
                message => {
                    if self.audible_channels.contains(&event.channel) {
                        sound.push(Sound::Midi(channel, message));
                    }
                    false
                }
            },
            PartMode::Mute => false,
        }
    }

    fn target_started(&mut self, channel: u8, note: u8) -> bool {
        if !is_target(&self.keys, channel, note) {
            return false;
        }

        let overlaps = !self.running_targets.insert(note);
        if self.pressed_early.remove(&note).is_none() && !overlaps {
            self.waiting_for.insert(note);
        }
        true
    }

    /// Returns true when the song can go on because of this key
    pub fn user_note_on(&mut self, note: u8, now: Instant) -> bool {
        if self.waiting_for.remove(&note) {
            return self.waiting_for.is_empty();
        }
        self.pressed_early.insert(note, now);
        false
    }

    pub fn play(&mut self, sound: &mut Vec<Sound>) {
        if self.playback.is_finished() {
            match self.measure_loop {
                Some(measures) => self.seek(self.measure_start(measures.first), sound),
                None => self.seek_to_lead_in(sound),
            }
        }
        self.playback.resume();
    }

    pub fn pause(&mut self, sound: &mut Vec<Sound>) {
        self.playback.pause();
        self.silence(sound);
    }

    pub fn seek_seconds(&mut self, time: f64, sound: &mut Vec<Sound>) {
        if time < 0.0 {
            self.seek_to_lead_in(sound);
        } else {
            let time = Duration::try_from_secs_f64(time).unwrap_or_default();
            self.seek(time, sound);
        }
    }

    fn seek_to_lead_in(&mut self, sound: &mut Vec<Sound>) {
        self.set_playback_time(Duration::ZERO, sound);
    }

    fn seek(&mut self, time: Duration, sound: &mut Vec<Sound>) {
        let time = time.min(*self.playback.last_note_end());
        self.set_playback_time(time + LEAD_IN - SEEK_MARGIN, sound);
    }

    fn set_playback_time(&mut self, time: Duration, sound: &mut Vec<Sound>) {
        self.playback.set_time(time);
        // Discard everything before the new position
        self.playback.update(Duration::ZERO);

        self.waiting_for.clear();
        self.pressed_early.clear();
        self.running_targets.clear();
        self.silence(sound);
        self.send_programs(sound);
    }

    /// Back goes to the start of the current measure first, then to the one before,
    /// like the previous button of a music player
    pub fn step_measure(&mut self, forward: bool, sound: &mut Vec<Sound>) {
        let time = self.playback.time().saturating_sub(LEAD_IN) + SEEK_MARGIN * 2;
        let current = self
            .file
            .measures
            .partition_point(|start| *start <= time)
            .saturating_sub(1);

        if forward {
            let is_lead_in = self.playback.time() + SEEK_MARGIN < LEAD_IN;
            let next = if is_lead_in { 0 } else { current + 1 };
            // The last entry marks the end of the song
            if next + 1 < self.file.measures.len() {
                self.seek(self.measure_start(next), sound);
            }
            return;
        }

        let start = self.measure_start(current);
        let grace = Duration::from_secs_f32(0.8 * self.speed)
            .min((self.measure_start(current + 1) - start) / 2);
        let is_past_start = time - start > grace;

        match (is_past_start, current) {
            (true, _) => self.seek(start, sound),
            (false, 0) => self.seek_to_lead_in(sound),
            (false, _) => self.seek(self.measure_start(current - 1), sound),
        }
    }

    pub fn set_speed(&mut self, speed: f32) {
        if speed.is_finite() {
            self.speed = speed.clamp(0.1, 2.0);
        }
    }

    pub fn set_loop(&mut self, range: Option<MeasureLoop>, sound: &mut Vec<Sound>) {
        let last_measure = self.file.measures.len().saturating_sub(2);
        self.measure_loop = range.map(|range| {
            let first = range.first.min(last_measure);
            MeasureLoop {
                first,
                last: range.last.clamp(first, last_measure),
            }
        });

        if let Some(measures) = self.measure_loop {
            let start = self.measure_start(measures.first) + LEAD_IN;
            let end = self.loop_end(measures) + LEAD_IN;
            let time = self.playback.time() + SEEK_MARGIN;
            if time < start || time >= end {
                self.seek(self.measure_start(measures.first), sound);
            }
        }
    }

    pub fn set_part(&mut self, track: usize, part: Part, sound: &mut Vec<Sound>) {
        let Some(current) = self.parts.get_mut(track) else {
            return;
        };
        let old_mode = std::mem::replace(current, part).mode;
        if old_mode != part.mode {
            self.parts_changed(sound);
        }
    }

    /// Ignored when the file has changed and the parts no longer match
    pub fn set_parts(&mut self, parts: Vec<Part>, sound: &mut Vec<Sound>) {
        if parts.len() == self.parts.len() {
            self.parts = parts;
            self.parts_changed(sound);
        }
    }

    fn parts_changed(&mut self, sound: &mut Vec<Sound>) {
        let tracks_in = |mode: PartMode| {
            let parts = &self.parts;
            self.file
                .tracks
                .iter()
                .filter(move |track| parts[track.track_id].mode == mode)
        };

        self.audible_channels = tracks_in(PartMode::Listen)
            .flat_map(|track| track.events.iter())
            .map(|event| event.channel)
            .collect();

        self.targets = tracks_in(PartMode::Play)
            .flat_map(|track| track.notes.iter())
            .filter(|note| is_target(&self.keys, note.channel, note.note))
            .map(|note| note.start)
            .collect();
        self.targets.sort_unstable();
        self.targets.dedup();

        self.waiting_for.clear();
        self.running_targets.clear();
        self.silence(sound);
        self.send_programs(sound);
    }

    fn silence(&self, sound: &mut Vec<Sound>) {
        sound.push(Sound::StopAll);
        for channel in &self.audible_channels {
            sound.push(Sound::Midi(
                u4::new(*channel),
                MidiMessage::Controller {
                    controller: u7::new(SUSTAIN_PEDAL),
                    value: u7::new(0),
                },
            ));
        }
    }

    fn send_programs(&self, sound: &mut Vec<Sound>) {
        let time = self.playback.time().saturating_sub(LEAD_IN) + SEEK_MARGIN;
        let programs = self.file.program_track.program_for_timestamp(&time);
        for channel in &self.audible_channels {
            let program = u7::new(programs.get(channel).copied().unwrap_or(0));
            sound.push(Sound::Midi(
                u4::new(*channel),
                MidiMessage::ProgramChange { program },
            ));
        }
    }

    fn measure_start(&self, measure: usize) -> Duration {
        let measures = &self.file.measures;
        let id = measure.min(measures.len().saturating_sub(1));
        measures.get(id).copied().unwrap_or_default()
    }

    fn loop_end(&self, measures: MeasureLoop) -> Duration {
        self.measure_start(measures.last + 1)
    }
}

/// Drums are not shown, so never wait for them
fn is_target(keys: &std::ops::RangeInclusive<u8>, channel: u8, note: u8) -> bool {
    channel != DRUM_CHANNEL && keys.contains(&note)
}

fn default_parts(file: &MidiFile) -> Vec<Part> {
    file.tracks
        .iter()
        .map(|track| Part {
            mode: PartMode::Listen,
            visible: !track.has_drums || track.has_other_than_drums,
        })
        .collect()
}

#[cfg(test)]
mod tests;
