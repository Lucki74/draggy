//! `draggy-relay [--listen ADDRESS]`: the relay for Draggy's remote access. Put it behind a reverse proxy that
//! terminates TLS, and set its `wss://` address in Draggy under Settings, Remote access.

use std::process::ExitCode;

const USAGE: &str = "usage: draggy-relay [--listen 127.0.0.1:8787]";

#[tokio::main]
async fn main() -> ExitCode {
    let mut listen = String::from("127.0.0.1:8787");
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => match args.next() {
                Some(value) => listen = value,
                None => {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let listener = match tokio::net::TcpListener::bind(&listen).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("draggy-relay: cannot listen on {listen}: {error}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("draggy-relay: listening on {listen}");
    match draggy_relay::serve(listener, draggy_relay::Relay::new()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("draggy-relay: {error}");
            ExitCode::FAILURE
        }
    }
}
