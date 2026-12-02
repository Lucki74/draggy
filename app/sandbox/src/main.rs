//! The sandbox VM launcher: `--krun <json>` on Linux (libkrun) and `--vz <json>` on macOS (Virtualization
//! framework), for core's backends in core/crates/tools/src/vm. It fails closed: any error stops before the VM starts.

#[cfg(target_os = "linux")]
mod krun;
#[cfg(target_os = "macos")]
mod vz;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    #[cfg(target_os = "linux")]
    if args.get(1).is_some_and(|flag| flag == "--krun") {
        let result = serde_json::from_str(args.get(2).map_or("", String::as_str))
            .map_err(|error| format!("bad VM spec: {error}"))
            .and_then(|spec| krun::run(&spec));
        if let Err(message) = result {
            eprintln!("sandbox: {message}");
        }
        std::process::exit(65);
    }
    // `--vz <json>` boots a VM with Apple's Virtualization framework for core's macOS backend (core/crates/tools/src/vm/vz.rs).
    #[cfg(target_os = "macos")]
    if args.get(1).is_some_and(|flag| flag == "--vz") {
        let result = serde_json::from_str(args.get(2).map_or("", String::as_str))
            .map_err(|error| format!("bad VM spec: {error}"))
            .and_then(|spec| vz::run(&spec));
        if let Err(message) = result {
            vz::fail(&message);
        }
        std::process::exit(65);
    }
    let _ = args;
    eprintln!("usage: draggy-sandbox --krun <spec.json> on Linux, or --vz <spec.json> on macOS");
    std::process::exit(64);
}
