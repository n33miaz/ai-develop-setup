//! Builds the stand-in program once per test process.

use std::{env, fs, path::Path, process::Command, sync::OnceLock};

pub const PROGRAMS: [&str; 3] = ["ads-daemon.exe", "ads-ptyhost.exe", "ads-shell.exe"];

/// The bytes of the compiled stand-in. `scratch` is an existing folder that receives the build.
pub fn program(scratch: &Path) -> &'static [u8] {
    static PROGRAM: OnceLock<Vec<u8>> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let source = scratch.join("stub.rs");
        fs::write(&source, include_str!("../fixtures/stub_program.rs")).unwrap();
        let program = scratch.join("stub.exe");
        let compiled = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args(["--edition", "2024", "-C", "debuginfo=0", "-o"])
            .arg(&program)
            .arg(&source)
            .status()
            .unwrap();
        assert!(compiled.success());
        fs::read(program).unwrap()
    })
}
