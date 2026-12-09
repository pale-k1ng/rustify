use std::env;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rustify::server::{self, Config};
use rustify::session;
use rustify::shell;

fn main() -> io::Result<()> {
    let opts = parse_args()?;

    let instance = shell::acquire_single_instance();
    if instance.is_none() {
        println!("rustify is already running; brought the existing window to the front.");
        return Ok(());
    }

    let data_dir = data_dir();
    std::fs::create_dir_all(&data_dir)?;
    let session_path = session::session_path(&data_dir);
    let shared = Arc::new(Mutex::new(session::load(&session_path)));

    let cfg = Config::new(opts.root)?
        .with_session(shared.clone(), session::LOGIN_URL.to_string());
    let running = server::spawn_on(cfg, opts.port)?;
    println!("rustify serving {}", running.url());

    if opts.no_window {
        println!(
            "Static mode: open {} in a browser. Press Ctrl+C to stop.",
            running.url()
        );
        loop {
            std::thread::park();
        }
    }

    shell::run(shell::Options {
        url: running.url(),
        desktop_mode: opts.desktop_mode,
        data_dir,
        session: shared,
        session_path,
    })
}

const DEFAULT_PORT: u16 = 20518;

struct Args {
    root: PathBuf,
    no_window: bool,
    desktop_mode: bool,
    port: u16,
}

fn parse_args() -> io::Result<Args> {
    let mut args = env::args().skip(1);
    let mut root = env::var_os("RUSTIFY_ASSET_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("assets"));
    let mut no_window = false;
    let mut desktop_mode = true;
    let mut port = DEFAULT_PORT as u32;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => {
                let value = args.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "--root needs a path")
                })?;
                root = PathBuf::from(value);
            }
            "--no-window" => no_window = true,
            "--web-mode" => desktop_mode = false,
            "--port" => {
                let value = args.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "--port needs a number")
                })?;
                port = value.parse().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "--port must be 0-65535")
                })?;
            }
            "-h" | "--help" => {
                println!(
                    "usage: rustify [--root <asset-dir>] [--no-window] [--web-mode] [--port <0-65535>]"
                );
                std::process::exit(0);
            }
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unknown argument: {other}"),
                ));
            }
        }
    }
    Ok(Args {
        root,
        no_window,
        desktop_mode,
        port: port as u16,
    })
}

fn data_dir() -> PathBuf {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    base.join("rustify").join("webview2")
}
