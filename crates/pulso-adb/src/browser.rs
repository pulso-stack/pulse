//! Chooses the browser package on the phone and judges the answer of `am start` (plan 5.5).

use crate::backend::ShellOutput;
use crate::commands;

/// Browsers Pulso looks for when none is configured, in order of preference: Chrome,
/// Firefox, Edge, Samsung Internet, Mi Browser and the stock Android / MIUI browser.
pub const KNOWN_BROWSERS: [&str; 6] = [
    "com.android.chrome",
    "org.mozilla.firefox",
    "com.microsoft.emmx",
    "com.sec.android.app.sbrowser",
    "com.mi.globalbrowser",
    "com.android.browser",
];

/// Most package names kept from one `pm list packages -e`.
pub const MAX_PACKAGES: usize = 4096;

/// Parses the output of `pm list packages -e` (`package:<name>` per line).
///
/// Lines of any other shape and names that fail the package grammar are dropped.
pub fn parse_enabled_packages(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|line| line.trim().strip_prefix("package:"))
        .filter(|name| commands::is_valid_package(name))
        .take(MAX_PACKAGES)
        .map(str::to_owned)
        .collect()
}

fn contains(enabled: &[String], name: &str) -> bool {
    enabled.iter().any(|package| package == name)
}

/// Picks the package for `am start -p`: the configured one if it is enabled, else the first
/// enabled entry of [`KNOWN_BROWSERS`], else `None` (Android then uses its default handler).
///
/// `enabled` is `None` when the package list could not be read; that also gives `None`.
pub fn resolve(configured: Option<&str>, enabled: Option<&[String]>) -> Option<String> {
    let enabled = enabled?;
    let wanted = configured.filter(|name| contains(enabled, name));
    if let Some(name) = wanted {
        return Some(name.to_owned());
    }
    let known = KNOWN_BROWSERS.iter().find(|n| contains(enabled, n));
    known.map(|name| String::from(*name))
}

/// Returns true when `am start` opened the page: exit status 0 and no `Error` line (old
/// Android versions report a failed start with status 0).
pub fn open_succeeded(output: &ShellOutput) -> bool {
    let has_error = output
        .stdout
        .lines()
        .any(|line| line.trim_start().starts_with("Error"));
    output.exit_code == Some(0) && !has_error
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| String::from(*name)).collect()
    }

    fn output(stdout: &str, exit_code: Option<i32>) -> ShellOutput {
        ShellOutput {
            stdout: stdout.to_owned(),
            exit_code,
        }
    }

    #[test]
    fn package_lists() {
        let text = "package:com.android.chrome\r\n  package:org.mozilla.firefox\nnoise\n";
        let packages = parse_enabled_packages(text);
        assert_eq!(packages, ["com.android.chrome", "org.mozilla.firefox"]);

        assert!(parse_enabled_packages("").is_empty());
        assert!(parse_enabled_packages("package:\npackage:a b\n").is_empty());
        assert!(parse_enabled_packages("package:x;reboot\n").is_empty());
    }

    #[test]
    fn package_lists_are_capped() {
        let mut text = String::new();
        for index in 0..MAX_PACKAGES + 10 {
            text.push_str(&format!("package:app{index}\n"));
        }
        assert_eq!(parse_enabled_packages(&text).len(), MAX_PACKAGES);
    }

    #[test]
    fn configured_browser_wins_when_enabled() {
        let list = enabled(&["com.android.chrome", "org.example.browser"]);
        let choice = resolve(Some("org.example.browser"), Some(&list));
        assert_eq!(choice.as_deref(), Some("org.example.browser"));
    }

    #[test]
    fn disabled_configured_browser_falls_back() {
        let list = enabled(&["org.mozilla.firefox", "com.microsoft.emmx"]);
        let choice = resolve(Some("com.android.chrome"), Some(&list));
        assert_eq!(choice.as_deref(), Some("org.mozilla.firefox"));
    }

    #[test]
    fn chrome_is_preferred() {
        let list = enabled(&["com.mi.globalbrowser", "com.android.chrome"]);
        let choice = resolve(None, Some(&list));
        assert_eq!(choice.as_deref(), Some("com.android.chrome"));
    }

    #[test]
    fn no_known_browser_means_no_package() {
        let list = enabled(&["com.example.app"]);
        assert_eq!(resolve(None, Some(&list)), None);
        assert_eq!(resolve(Some("com.android.chrome"), None), None);
        assert_eq!(resolve(None, None), None);
    }

    #[test]
    fn am_start_answers() {
        let started = "Starting: Intent { act=android.intent.action.VIEW }\n";
        assert!(open_succeeded(&output(started, Some(0))));
        assert!(!open_succeeded(&output(started, Some(1))));
        assert!(!open_succeeded(&output(started, None)));

        let failed = "Starting: Intent { }\nError: Activity not started, unable to resolve\n";
        assert!(!open_succeeded(&output(failed, Some(0))));
        let warned = "Warning: Activity not started, intent has been delivered\n";
        assert!(open_succeeded(&output(warned, Some(0))));
    }
}
