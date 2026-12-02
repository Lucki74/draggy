//! The Linux sandbox launcher: `--krun <json>` becomes a libkrun VM for core's Linux backend
//! (core/crates/tools/src/vm/krun.rs). It fails closed: any error stops before the VM starts.

#[cfg(target_os = "linux")]
mod krun;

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
    let _ = args;
    eprintln!("usage: draggy-sandbox --krun <spec.json>, on Linux");
    std::process::exit(64);
}
