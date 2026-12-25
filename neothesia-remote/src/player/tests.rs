use midi_file::midly::{
    Format, Header, MetaMessage, Smf, Timing, TrackEvent, TrackEventKind,
    num::{u15, u28},
};

use super::*;

const STEP: Duration = Duration::from_millis(2);
const TICKS: u32 = 100;

/// Default tempo is 120 bpm, so a quarter note takes 0.5s and a measure 2s
fn song(tracks: &[&[(u8, u32, u8)]]) -> MidiFile {
    let mut smf = Smf::new(Header::new(
        Format::Parallel,
        Timing::Metrical(u15::new(TICKS as u16)),
    ));
    for (channel, notes) in tracks.iter().enumerate() {
        let mut events: Vec<(u32, MidiMessage)> = Vec::new();
        for (note, quarter, length) in *notes {
            let (key, vel) = (u7::new(*note), u7::new(80));
            let start = quarter * TICKS;
            events.push((start, MidiMessage::NoteOn { key, vel }));
            let end = start + *length as u32 * TICKS - 10;
            events.push((end, MidiMessage::NoteOff { key, vel }));
        }
        events.sort_by_key(|(at, _)| *at);

        let mut last = 0;
        let mut track = Vec::new();
        for (at, message) in events {
            track.push(TrackEvent {
                delta: u28::new(at - last),
                kind: TrackEventKind::Midi {
                    channel: u4::new(channel as u8),
                    message,
                },
            });
            last = at;
        }
        track.push(TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
        });
        smf.tracks.push(track);
    }
    MidiFile::from_smf("test", &smf).unwrap()
}

struct Rig {
    player: Player,
    now: Instant,
    sound: Vec<Sound>,
}

impl Rig {
    fn new(tracks: &[&[(u8, u32, u8)]]) -> Self {
        let mut sound = Vec::new();
        let player = Player::new(song(tracks), 21..=108, &mut sound);
        Self {
            player,
            now: Instant::now(),
            sound: Vec::new(),
        }
    }

    fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds / STEP.as_secs_f32()).round() as u32 {
            self.now += STEP;
            self.player.tick(STEP, self.now, &mut self.sound);
        }
    }

    fn mode(&mut self, track: usize, mode: PartMode) {
        let part = Part {
            mode,
            visible: true,
        };
        self.player.set_part(track, part, &mut self.sound);
        self.sound.clear();
    }

    fn play_from(&mut self, time: f64) {
        self.player.seek_seconds(time, &mut self.sound);
        self.player.play(&mut self.sound);
        self.sound.clear();
    }

    fn press(&mut self, note: u8) {
        self.player.user_note_on(note, self.now);
    }

    fn step(&mut self, forward: bool) {
        self.player.step_measure(forward, &mut self.sound);
    }

    fn notes_heard(&self) -> Vec<u8> {
        self.sound
            .iter()
            .filter_map(|sound| match sound {
                Sound::Midi(_, MidiMessage::NoteOn { key, .. }) => Some(key.as_int()),
                _ => None,
            })
            .collect()
    }

    #[track_caller]
    fn assert_time(&self, expected: f64) {
        let time = self.player.time();
        assert!(
            (time - expected).abs() < 0.01,
            "time is {time}, expected {expected}"
        );
    }
}

/// One note at the start of each of 4 measures
const MELODY: &[(u8, u32, u8)] = &[(60, 0, 4), (62, 4, 4), (64, 8, 4), (65, 12, 4)];
const BASS: &[(u8, u32, u8)] = &[(40, 0, 1), (41, 1, 1), (42, 2, 1), (43, 3, 1)];

#[test]
fn listen_plays_the_song_after_the_lead_in() {
    let mut rig = Rig::new(&[MELODY]);
    rig.assert_time(-3.0);
    rig.player.play(&mut rig.sound);
    rig.run(2.9);
    assert!(rig.notes_heard().is_empty());
    rig.run(2.2);
    assert_eq!(rig.notes_heard(), [60, 62]);
}

#[test]
fn waits_until_the_right_key_is_pressed() {
    let mut rig = Rig::new(&[MELODY, BASS]);
    rig.mode(0, PartMode::Play);
    rig.play_from(1.0);

    rig.run(3.0);
    rig.assert_time(2.0);
    rig.press(61);
    rig.run(0.1);
    rig.assert_time(2.0);
    rig.press(62);
    rig.run(0.5);
    rig.assert_time(2.5);
    // The user's own part is never sent to the synth
    assert_eq!(rig.notes_heard(), [42, 43]);
}

#[test]
fn waits_for_every_note_of_a_chord() {
    let mut rig = Rig::new(&[&[(60, 1, 1), (64, 1, 1), (67, 1, 1)]]);
    rig.mode(0, PartMode::Play);
    rig.play_from(0.0);
    rig.run(1.0);
    rig.press(60);
    rig.press(67);
    rig.run(0.2);
    rig.assert_time(0.5);
    rig.press(64);
    rig.run(0.2);
    rig.assert_time(0.7);
}

#[test]
fn slightly_early_presses_count_but_old_ones_do_not() {
    let mut rig = Rig::new(&[MELODY]);
    rig.mode(0, PartMode::Play);

    rig.play_from(1.7);
    rig.press(62);
    rig.run(0.5);
    rig.assert_time(2.2);

    rig.play_from(1.0);
    rig.press(62);
    rig.run(1.5);
    rig.assert_time(2.0);
}

#[test]
fn hold_point_is_the_next_note_to_play() {
    let mut rig = Rig::new(&[MELODY, BASS]);
    assert_eq!(rig.player.hold_at(), None);
    rig.mode(0, PartMode::Play);
    rig.play_from(1.0);
    assert_eq!(rig.player.hold_at(), Some(2.0));
    rig.run(1.5);
    assert_eq!(rig.player.hold_at(), Some(rig.player.time()));
    rig.press(62);
    rig.run(0.1);
    assert_eq!(rig.player.hold_at(), Some(4.0));
}

#[test]
fn never_waits_for_notes_that_are_not_shown() {
    let mut rig = Rig::new(&[&[(10, 1, 1), (120, 1, 1)]]);
    rig.mode(0, PartMode::Play);
    rig.play_from(0.0);
    rig.run(0.8);
    rig.assert_time(0.8);
}

#[test]
fn back_goes_to_this_measure_then_the_one_before() {
    let mut rig = Rig::new(&[MELODY]);
    rig.play_from(5.5);
    rig.step(false);
    rig.assert_time(4.0);
    rig.run(0.3);
    rig.step(false);
    rig.assert_time(2.0);
    rig.step(false);
    rig.assert_time(0.0);
    rig.step(false);
    rig.assert_time(-3.0);
}

#[test]
fn forward_visits_every_measure_and_stops_at_the_last() {
    let mut rig = Rig::new(&[MELODY]);
    for expected in [0.0, 2.0, 4.0, 6.0, 6.0] {
        rig.step(true);
        rig.assert_time(expected);
    }
}

#[test]
fn first_note_of_a_measure_is_played_after_a_jump() {
    let mut rig = Rig::new(&[MELODY]);
    rig.play_from(5.0);
    rig.step(false);
    rig.run(0.1);
    assert_eq!(rig.notes_heard(), [64]);
}

#[test]
fn loop_repeats_its_measures() {
    let mut rig = Rig::new(&[MELODY]);
    let measures = MeasureLoop { first: 1, last: 2 };
    rig.player.set_loop(Some(measures), &mut rig.sound);
    rig.assert_time(2.0);
    rig.play_from(2.0);
    rig.run(8.2);
    assert_eq!(rig.notes_heard(), [62, 64, 62, 64, 62]);
}

#[test]
fn loop_over_the_last_measure_does_not_end_the_song() {
    let mut rig = Rig::new(&[MELODY]);
    let measures = MeasureLoop { first: 3, last: 99 };
    rig.player.set_loop(Some(measures), &mut rig.sound);
    assert_eq!(rig.player.measure_loop().unwrap().last, 3);
    rig.play_from(6.0);
    rig.run(5.0);
    assert!(rig.player.is_playing());
    assert_eq!(rig.notes_heard(), [65, 65, 65]);
}

#[test]
fn stops_at_the_end_and_play_starts_over() {
    let mut rig = Rig::new(&[MELODY]);
    rig.play_from(7.0);
    rig.run(2.0);
    assert!(!rig.player.is_playing());
    rig.player.play(&mut rig.sound);
    rig.assert_time(-3.0);
}

#[test]
fn speed_changes_how_fast_time_passes() {
    let mut rig = Rig::new(&[MELODY]);
    rig.player.set_speed(0.5);
    rig.play_from(0.0);
    rig.run(1.0);
    rig.assert_time(0.5);
    rig.player.set_speed(f32::NAN);
    assert_eq!(rig.player.speed(), 0.5);
}

#[test]
fn switching_a_waiting_part_to_listen_continues_the_song() {
    let mut rig = Rig::new(&[MELODY]);
    rig.mode(0, PartMode::Play);
    rig.play_from(1.0);
    rig.run(2.0);
    rig.assert_time(2.0);
    rig.mode(0, PartMode::Listen);
    rig.run(0.5);
    rig.assert_time(2.5);
}

#[test]
fn only_audible_channels_get_program_changes() {
    let mut rig = Rig::new(&[MELODY, BASS]);
    rig.mode(0, PartMode::Play);
    rig.player.seek_seconds(1.0, &mut rig.sound);
    let channels: Vec<_> = rig
        .sound
        .iter()
        .filter_map(|sound| match sound {
            Sound::Midi(channel, MidiMessage::ProgramChange { .. }) => Some(channel.as_int()),
            _ => None,
        })
        .collect();
    assert_eq!(channels, [1]);
}
