//! Exports a PDF through a real WebKitGTK window and reads it back. It needs a display and the main thread, so it has
//! no test harness, and it runs only when DRAGGY_PDF_TEST is set: `xvfb-run -a cargo test --test pdf_linux`.

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() {
    if std::env::var_os("DRAGGY_PDF_TEST").is_none() {
        println!("skipped: DRAGGY_PDF_TEST is not set");
        return;
    }
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .setup(|app| {
            let app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let code = match export(&app).await {
                    Ok(()) => 0,
                    Err(error) => {
                        eprintln!("{error}");
                        1
                    }
                };
                app.exit(code);
            });
            Ok(())
        })
        .run(context)
        .expect("the app starts");
}

#[cfg(target_os = "linux")]
async fn export(app: &tauri::AppHandle) -> Result<(), String> {
    use draggy_documents::office_pdf::read_pdf;
    use draggy_win::ipc::pdf_writer::write_pdf;

    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut content = "# Quarterly report\n\nПривет, café.\n".to_owned();
    for line in 1..=120 {
        content.push_str(&format!("\nParagraph number {line} of the report.\n"));
    }
    // Twice, since the first run must leave nothing behind that stops the next.
    for name in ["first.pdf", "a name with spaces é.pdf"] {
        let path = dir.path().join(name);
        write_pdf(app, &path, &content).await?;
        let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
        let text = read_pdf(&bytes).map_err(|error| error.to_string())?;
        println!("{name}: {} bytes\n{text}", bytes.len());
        for wanted in [
            "Quarterly report",
            "Привет, café.",
            "Paragraph number 120 of the report.",
            "--- Page 2 ---",
        ] {
            if !text.contains(wanted) {
                return Err(format!("{name} has no {wanted:?}"));
            }
        }
    }
    Ok(())
}
