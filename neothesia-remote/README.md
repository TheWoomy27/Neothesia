# Neothesia Remote

Learn songs with neothesia on a phone, tablet or browser, while the piano stays connected to
your PC. The PC reads the piano, runs the song and makes the sound. The device in front of you
only gets notes and the song position, and draws the rest itself.

## Install on the PC (Linux)

You need Rust, and once:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

The version has to match `wasm-bindgen` in `Cargo.lock`.

```sh
make install-remote
```

This starts `neothesia-remote` now and at every login. If the PC has a firewall, open TCP port
8700 for your home network, for example with ufw:

```sh
sudo ufw allow from 192.168.0.0/16 to any port 8700 proto tcp
```

There is no password, so don't make the port reachable from the internet.

Put MIDI files in `~/Music/Neothesia`. Subfolders become headings in the song list.

## Connect

- **Browser:** open `http://<address of the PC>:8700`.
- **Android app:** build it with `make build-android`, run `make install-remote` again, and open
  `http://<address of the PC>:8700/neothesia-remote.apk` on the phone to install it. Unlike a
  browser, the app keeps the screen on.

All devices show the same session. The song pauses when the last one leaves.

## Playing

Each part of a song is in one of three modes:

| Mode | Sound | The song waits for you |
|---|---|---|
| Play | You make it | Yes |
| Listen | Synth or MIDI device | No |
| Mute | None | No |

- Parts, speed and loop are remembered for each song.
- Back one measure goes to the start of the current measure first, then to the one before.
- Measures assume 4/4, as in the desktop app.

## Settings

Colors, piano range, soundfont, volume and piano input come from the desktop app's settings.
Restart after changing them: `systemctl --user restart neothesia-remote`.

`neothesia-remote --help` lists the options for the songs folder and port. To use them with the
service, run `systemctl --user edit neothesia-remote`. The log is in
`journalctl --user -u neothesia-remote`.

## How it fits together

| Folder | Purpose |
|---|---|
| `neothesia-remote` | The host. `player.rs` is the song logic, `engine.rs` connects it to devices and clients. |
| `neothesia-web` | The renderer from `neothesia-core` as WebAssembly, and the controls in `www`. |
| `neothesia-android` | A full screen WebView around the web client. |
| `sound-output` | Synth and MIDI output, shared with the desktop app. |

The messages between host and client are in `neothesia-remote/src/protocol.rs`.
