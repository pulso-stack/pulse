//! Build script of the shipped binary.
//!
//! - Windows and macOS targets: runs `tauri-build` (Windows resource with icon, version info
//!   and app manifest; ACL from `capabilities/`). App commands are declared through
//!   `AppManifest::commands`, so each one needs an explicit permission (plan 3.6 item 10),
//!   which only `capabilities/main.json` grants, to the window labelled `main`. The list must
//!   equal `commands::COMMANDS` (a unit test checks it).
//! - Windows MSVC, release profile: links the `pulso` binary with `/DEPENDENTLOADFLAG:0x800`,
//!   so its static imports are loaded from System32 only (plan 3.6 item 15). Cargo applies
//!   `rustc-link-arg-bins` to the unit-test harness of a bin target too, so the flag is limited
//!   to the release profile until spike S1 has proven it against the real import list.
//! - Any other target: does nothing; `main` is a stub there.

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" && target_os != "macos" {
        return;
    }
    // TODO(S1): drop the `release` condition once S1 has run a binary linked with this flag.
    let release = std::env::var("PROFILE").is_ok_and(|profile| profile == "release");
    if target_os == "windows" && target_env == "msvc" && release {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }

    let manifest = tauri_build::AppManifest::new().commands(&[
        "get_texts",
        "get_state",
        "run_action",
        "report_rendered",
    ]);
    let attributes = tauri_build::Attributes::new().app_manifest(manifest);
    if let Err(error) = tauri_build::try_build(attributes) {
        panic!("tauri-build failed: {error:#}");
    }
}
