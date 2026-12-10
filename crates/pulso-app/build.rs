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
//!   The same profile delay-loads the DLLs in `DELAY_LOADED` (`/DELAYLOAD`, with
//!   `delayimp.lib`). `0x800` only covers the exe's own imports: the imports of those System32
//!   DLLs still search the exe's folder first. `powrprof.dll` (sysinfo's
//!   `CallNtPowerInformation`) imports `umpdc.dll`, and `advapi32!SystemFunction036`
//!   (getrandom 0.2's fallback, through ring) is forwarded to `cryptbase.dll`; a DLL of either
//!   name beside Setup in Downloads, or beside the uninstall copy in `%TEMP%`, was loaded (T16,
//!   found by the canary test). Delay-loaded, both resolve after `main` has called
//!   `SetDefaultDllDirectories`, so from System32 only.
//! - Any other target: does nothing; `main` is a stub there.

/// System32 DLLs whose own imports would otherwise be searched for in the exe's folder.
/// `tests/ci/build-windows.ps1` checks that `dumpbin /dependents` lists them as delay-loaded.
const DELAY_LOADED: [&str; 2] = ["powrprof.dll", "advapi32.dll"];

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
        for dll in DELAY_LOADED {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
        }
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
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
