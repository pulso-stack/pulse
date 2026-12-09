//! One line per install step: always to the log, and in `ci-hooks` builds also to the file
//! named by `PULSO_CI_TRACE`. Stage 2 of the uninstall outlives the process CI started and
//! deletes the log folder, so CI can only read its result from that file. Shipped builds
//! never look at the variable.

/// Records one step.
pub fn line(message: &str) {
    log::info!("{message}");
    #[cfg(feature = "ci-hooks")]
    write_ci_trace(message);
}

#[cfg(feature = "ci-hooks")]
fn write_ci_trace(message: &str) {
    use std::io::Write;

    let Some(path) = std::env::var_os("PULSO_CI_TRACE") else {
        return;
    };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path);
    if let Ok(mut file) = file {
        let _ = writeln!(file, "[pid {}] {message}", std::process::id());
    }
}
