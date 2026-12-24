//! Stands in for the daemon, the terminal host and the shell of a package, by the name it runs
//! under. The optional `mode` file next to it picks a failure.
use std::{env, fs, io, path::Path, process, thread, time::Duration};

fn main() {
    let exe = env::current_exe().unwrap();
    let folder = exe.parent().unwrap();
    let mode = fs::read_to_string(folder.join("mode")).unwrap_or_default();
    let args: Vec<String> = env::args().skip(1).collect();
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
        _ => {}
    }
    thread::sleep(Duration::from_secs(60));
}
