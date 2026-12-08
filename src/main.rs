use std::env;
use std::io;
use std::path::PathBuf;

use rustify::server::{self, Config};

fn main() -> io::Result<()> {
    let root = parse_args()?;
    let cfg = Config::new(root)?;
    let running = server::spawn(cfg)?;
    println!("rustify serving {}", running.url());
    println!("Press Ctrl+C to stop.");
    loop {
        std::thread::park();
    }
}

fn parse_args() -> io::Result<PathBuf> {
    let mut args = env::args().skip(1);
    let mut root = env::var_os("RUSTIFY_ASSET_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("assets"));
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => {
                let value = args
                    .next()
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "--root needs a path"))?;
                root = PathBuf::from(value);
            }
            "-h" | "--help" => {
                println!("usage: rustify [--root <asset-dir>]");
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
    Ok(root)
}
