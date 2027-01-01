#[cfg(all(test, windows))]
#[path = "../../src/main.rs"]
mod daemon;
#[cfg(all(test, windows))]
#[path = "../common/host_binary.rs"]
mod host_binary;
#[cfg(all(test, windows))]
#[path = "../common/temp.rs"]
mod temp;
#[cfg(all(test, windows))]
mod windows;

#[cfg(all(test, windows))]
fn main() -> std::process::ExitCode {
    let mode = std::env::args_os().nth(1);
    match mode.as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("--instance-lock") => return daemon::run(windows::FileVault::from_env()),
        Some(windows::STUB_TOOL) => windows::stub_tool(),
        _ => {
            windows::a_daemon_whose_host_does_not_answer_says_so();
            windows::daemon_serves_queue_and_approvals();
            windows::an_enabled_daemon_plans_the_organization_of_a_work_folder();
            windows::an_enabled_queue_runs_a_task_and_moves_it_to_review();
        }
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(not(all(test, windows)))]
fn main() {}
