//! Alone in its file: the panic message is silenced for the whole process.

use std::process::ExitCode;

#[test]
fn a_panic_inside_the_hook_still_exits_0() {
    let code = ads_memory_cli::hook::shielded(|| panic!("synthetic"));
    assert_eq!(code, ExitCode::SUCCESS);
}
