//! The songs folder, and what is remembered about each song

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::protocol::{MeasureLoop, Part, SongEntry};

/// Deep enough for any real library, and stops symlinks that point at a parent folder
const MAX_DEPTH: usize = 6;

pub struct Library {
    root: PathBuf,
    songs: Vec<SongEntry>,
}

impl Library {
    pub fn new(root: PathBuf) -> Self {
        let mut library = Self {
            root,
            songs: Vec::new(),
        };
        library.refresh();
        library
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn songs(&self) -> &[SongEntry] {
        &self.songs
    }

    /// Returns true when songs were added or removed
    pub fn refresh(&mut self) -> bool {
        let mut songs = Vec::new();
        scan(&self.root, "", MAX_DEPTH, &mut songs);
        songs.sort_by_cached_key(|song| (song.folder.to_lowercase(), song.name.to_lowercase()));

        let changed = songs != self.songs;
        self.songs = songs;
        changed
    }

    /// Only opens files that are listed, so a client can't reach anything else on the PC
    pub fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        if !self.songs.iter().any(|song| song.path == path) {
            return Err(io::ErrorKind::NotFound.into());
        }
        fs::read(self.root.join(path))
    }
}

fn scan(dir: &Path, folder: &str, depth: usize, songs: &mut Vec<SongEntry>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str().filter(|name| !name.starts_with('.')) else {
            continue;
        };
        let path = entry.path();
        let relative = if folder.is_empty() {
            file_name.to_string()
        } else {
            format!("{folder}/{file_name}")
        };

        if path.is_dir() {
            if depth > 0 {
                scan(&path, &relative, depth - 1, songs);
            }
        } else if let Some(name) = song_name(&path) {
            songs.push(SongEntry {
                path: relative,
                name,
                folder: folder.to_string(),
            });
        }
    }
}

fn song_name(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    let is_midi = ext.eq_ignore_ascii_case("mid") || ext.eq_ignore_ascii_case("midi");
    is_midi.then(|| path.file_stem()?.to_str().map(String::from))?
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SongSettings {
    pub parts: Vec<Part>,
    pub speed: f32,
    #[serde(rename = "loop")]
    pub measure_loop: Option<MeasureLoop>,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub output: Option<String>,
    pub songs: BTreeMap<String, SongSettings>,
}

impl Memory {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_else(|err| {
            // Keep the unreadable file around instead of saving over it
            log::error!("{}: {err}", path.display());
            fs::rename(path, path.with_extension("json.bad")).ok();
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Write next to the old file first, so a crash can't leave half of it
        let temp = path.with_extension("json.new");
        fs::write(&temp, serde_json::to_string_pretty(self)?)?;
        fs::rename(temp, path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::PartMode;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("neothesia-{name}-{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn lists_midi_files_in_subfolders() {
        let dir = TempDir::new("list");
        fs::create_dir_all(dir.0.join("C418/.trash")).unwrap();
        for file in [
            "b.mid",
            "A.MIDI",
            "notes.txt",
            "C418/Sweden.mid",
            "C418/.trash/x.mid",
        ] {
            fs::write(dir.0.join(file), "x").unwrap();
        }

        let mut library = Library::new(dir.0.clone());
        let paths: Vec<_> = library.songs().iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, ["A.MIDI", "b.mid", "C418/Sweden.mid"]);
        assert_eq!(library.songs()[2].folder, "C418");
        assert_eq!(library.songs()[2].name, "Sweden");

        assert!(!library.refresh());
        fs::write(dir.0.join("new.mid"), "x").unwrap();
        assert!(library.refresh());
    }

    #[test]
    fn reads_only_listed_songs() {
        let dir = TempDir::new("read");
        fs::create_dir_all(dir.0.join("songs")).unwrap();
        fs::write(dir.0.join("secret.mid"), "x").unwrap();
        fs::write(dir.0.join("songs/a.mid"), "x").unwrap();

        let library = Library::new(dir.0.join("songs"));
        assert!(library.read("a.mid").is_ok());
        assert!(library.read("../secret.mid").is_err());
        assert!(
            library
                .read(dir.0.join("secret.mid").to_str().unwrap())
                .is_err()
        );
    }

    #[test]
    fn memory_survives_a_restart_and_a_broken_file() {
        let dir = TempDir::new("memory");
        let path = dir.0.join("sub/remote.json");

        let mut memory = Memory::load(&path);
        memory.songs.insert(
            "a.mid".into(),
            SongSettings {
                parts: vec![Part {
                    mode: PartMode::Play,
                    visible: true,
                }],
                speed: 0.7,
                measure_loop: Some(MeasureLoop { first: 1, last: 2 }),
            },
        );
        memory.save(&path).unwrap();
        assert_eq!(Memory::load(&path), memory);

        fs::write(&path, "{ broken").unwrap();
        assert_eq!(Memory::load(&path), Memory::default());
        assert!(path.with_extension("json.bad").exists());
    }
}
