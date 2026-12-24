//! Stands in for the daemon, the terminal host and the shell of a package, by the name it runs
//! under. The optional `mode` file next to it picks a failure. In the modes that end in `host`
//! the daemon needs the host, which leaves a `host-ready` file outside the version folder.
use std::{env, fs, io, path::Path, process, thread, time::Duration};

fn main() {
    let exe = env::current_exe().unwrap();
    let folder = exe.parent().unwrap();
    let mode = fs::read_to_string(folder.join("mode")).unwrap_or_default();
    let args: Vec<String> = env::args().skip(1).collect();
    let host_ready = folder.with_file_name("host-ready");
    match exe.file_stem().unwrap().to_str().unwrap() {
        "ads-daemon" => {
            let [lock_flag, lock, desktop, storage, host_flag, host] = &args[..] else {
                process::exit(2);
            };
            let flags = [lock_flag, desktop, storage, host_flag].map(String::as_str);
            let expected = ["--instance-lock", "--desktop", "--without-storage", "--host-config"];
            let outside = [lock, host].iter().all(|path| !Path::new(path).starts_with(folder));
            let channel = fs::read_to_string(host).unwrap_or_default();
            if flags != expected || !outside || !channel.starts_with("channel_name = ") {
                process::exit(2);
            }
            if mode == "crash" {
                process::exit(1);
            }
            if mode.ends_with("host") && !host_ready.exists() {
                // `ads_contracts::daemon_exit::HOST_UNAVAILABLE`.
                process::exit(75);
            }
            println!("bootstrap");
        }
        "ads-shell" => {
            let mut line = String::new();
            io::stdin().read_line(&mut line).unwrap();
            if mode != "silent" {
                let answered = args == ["--check-ready"] && line.trim() == "bootstrap";
                process::exit(i32::from(!answered || mode == "refuse"));
            }
        }
        _ => {
            match mode.as_str() {
                "slow-host" => thread::sleep(Duration::from_secs(8)),
                "broken-host" => process::exit(1),
                _ => {}
            }
            if mode.ends_with("host") {
                fs::write(host_ready, "").unwrap();
            }
        }
    }
    thread::sleep(Duration::from_secs(60));
}
