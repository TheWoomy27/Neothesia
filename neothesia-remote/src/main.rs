//! Runs neothesia without a window, for phones and browsers on the same network

mod devices;
mod engine;
mod library;
mod player;
mod protocol;
mod server;

use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Arg, Command, value_parser};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info, wgpu_hal=error, oxisynth=error"),
    )
    .init();

    let args = Command::new("neothesia-remote")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Play neothesia from a phone or browser, with the piano on this computer")
        .args([
            Arg::new("songs")
                .long("songs")
                .value_name("FOLDER")
                .value_parser(value_parser!(PathBuf))
                .help("Folder with MIDI files [default: ~/Music/Neothesia]"),
            Arg::new("port")
                .long("port")
                .value_parser(value_parser!(u16))
                .default_value("8700")
                .help("Port to listen on"),
            Arg::new("web")
                .long("web")
                .value_name("FOLDER")
                .value_parser(value_parser!(PathBuf))
                .help("Folder with the built web client"),
        ])
        .get_matches();

    let home = std::env::home_dir().context("No home folder")?;
    let songs = match args.get_one::<PathBuf>("songs") {
        Some(songs) => songs.clone(),
        None => home.join("Music/Neothesia"),
    };
    std::fs::create_dir_all(&songs).with_context(|| format!("Can't use {}", songs.display()))?;

    let web_dir = match args.get_one::<PathBuf>("web") {
        Some(dir) => dir.clone(),
        None => default_web_dir().context("No web client found, run `make build-web`")?,
    };
    let port = *args.get_one::<u16>("port").unwrap();

    log::info!("Songs: {}", songs.display());
    let (engine, thread) = engine::spawn(songs, memory_path(&home));

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let result = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
            .await
            .with_context(|| format!("Can't listen on port {port}"))?;
        log::info!("Open http://<address of this computer>:{port}");

        let app = server::router(engine.clone(), web_dir);
        tokio::select! {
            result = axum::serve(listener, app) => result.context("Web server failed"),
            () = shutdown_signal() => Ok(()),
        }
    });

    // Let the engine release its notes, or the piano would keep them ringing
    engine.commands.send(engine::Command::Quit).ok();
    thread.join().ok();
    result
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate()).expect("Can't listen for signals");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    tokio::signal::ctrl_c().await.ok();
}

fn memory_path(home: &Path) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| home.join(".config"), PathBuf::from)
        .join("neothesia/remote.json")
}

fn default_web_dir() -> Option<PathBuf> {
    // <prefix>/bin/neothesia-remote -> <prefix>/share/neothesia/web
    let installed = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("share/neothesia/web")));
    // Support running from a checkout
    let development = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/web");

    installed
        .into_iter()
        .chain([development])
        .find(|dir| dir.join("index.html").exists())
}
