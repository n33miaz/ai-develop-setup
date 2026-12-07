use super::{Fixture, authenticated, bounded, call, new_id, open_params, receive, temp::Scratch};
use ads_contracts::CommandSessionOpenV1Params;
use ads_daemon::api::{ApiConfig, ApiError, Launcher, LocalApi};
use ads_daemon::pty_client::{ClientConfig, PtyClient};
use ads_ptyhost::{FakeBackend, HostConfig, PtyHost, server, wire::OpenParams};
use serde_json::json;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const ROLE: &str = "ADS_TEST_SESSION_TREE_ROLE";
const HELPER_ARGS: [&str; 3] = [
    "--exact",
    "windows_sessions::session_tree_helper",
    "--ignored",
];
const POLL: Duration = Duration::from_millis(20);
const HELPER_TIMEOUT: Duration = Duration::from_secs(20);
/// Far above the 10 s cleanup wait, and still finite if the job fails to end the leaf.
const LEAF_AFTER_EXIT: Duration = Duration::from_secs(60);

struct LeftBehindLauncher(PathBuf);
impl Launcher for LeftBehindLauncher {
    fn prepare(&self, request: &CommandSessionOpenV1Params) -> Result<OpenParams, ApiError> {
        serde_json::from_value(json!({
            "session_id": request.session_id, "cols": request.cols, "rows": request.rows,
            "program": std::env::current_exe().unwrap(), "args": HELPER_ARGS, "cwd": self.0,
            "env": { (ROLE): "shell", "SystemRoot": std::env::var("SystemRoot").unwrap() }
        }))
        .map_err(|_| ApiError::Invalid)
    }
}

fn helper(role: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(HELPER_ARGS).env(ROLE, role);
    command
}

fn wait_for_signal(name: &str) {
    let deadline = Instant::now() + HELPER_TIMEOUT;
    while !Path::new(name).is_file() {
        assert!(Instant::now() < deadline, "timed out waiting for {name}");
        thread::sleep(POLL);
    }
}

#[test]
#[ignore = "helper started by the Windows session tree test"]
fn session_tree_helper() {
    match std::env::var(ROLE).as_deref() {
        Ok("shell") => {
            // Wait until ConPTY's root process has been assigned to the job.
            wait_for_signal("start");
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut child = helper("console")
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            wait_for_signal("exit");
            assert!(child.try_wait().unwrap().is_none());
        }
        Ok("console") => {
            let visible = ads_testkit::console_window_visible();
            let mut child = helper("leaf").spawn().unwrap();
            fs::write(
                "report.tmp",
                serde_json::to_vec(&([std::process::id(), child.id()], visible)).unwrap(),
            )
            .unwrap();
            fs::rename("report.tmp", "report.json").unwrap();
            assert!(child.wait().unwrap().success());
        }
        Ok("leaf") => {
            // Outlive the cleanup wait from the exit signal on, so only the job can end it.
            wait_for_signal("exit");
            thread::sleep(LEAF_AFTER_EXIT);
        }
        _ => panic!("session tree helper requires a role"),
    }
}

#[tokio::test]
async fn ended_session_leaves_no_child_behind_on_windows() {
    use ads_ptyhost::{PortablePtyBackend, win::ProcessProbe};
    let scratch = Scratch::with_files(
        &new_id().unwrap(),
        &["start", "exit", "report.tmp", "report.json"],
    );
    let host =
        Arc::new(PtyHost::new(Arc::new(PortablePtyBackend), HostConfig::defaults()).unwrap());
    let (near, far) = tokio::io::duplex(262144);
    let peer = tokio::spawn(server::connection(host.clone(), far));
    let client = bounded(PtyClient::over(
        near,
        ClientConfig::recommended(host.config()),
    ))
    .await
    .unwrap();
    let api = LocalApi::bind(
        ApiConfig::from_toml_str("max_sessions = 1").unwrap(),
        client,
        Arc::new(LeftBehindLauncher(scratch.path().to_owned())),
    )
    .await
    .unwrap();
    let token = api
        .launch_url()
        .unwrap()
        .split_once("&token=")
        .unwrap()
        .1
        .to_owned();
    let f = Fixture {
        port: api.port().unwrap(),
        token,
        backend: Arc::new(FakeBackend::new()),
        host: host.clone(),
        hooks: api.test_hooks(),
        release: Arc::default(),
        api: tokio::spawn(api.run()),
        peer,
    };
    let mut ws = authenticated(&f).await;
    call(
        &mut ws,
        "events.subscribe",
        json!({"stream": "session/tree", "after_seq": 0}),
    )
    .await;
    assert_eq!(
        call(&mut ws, "session.open", open_params("tree")).await["result"]["accepted"],
        true
    );
    let id = ads_ptyhost::wire::SessionId::new("tree").unwrap();
    fs::write(scratch.path().join("start"), []).unwrap();
    let report = scratch.path().join("report.json");
    let (left, visible): ([u32; 2], bool) = bounded(async {
        loop {
            match fs::read(&report) {
                Ok(bytes) => break serde_json::from_slice(&bytes).unwrap(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    tokio::time::sleep(POLL).await;
                }
                Err(error) => panic!("read the session tree report: {error}"),
            }
        }
    })
    .await;
    let tree = host.tree_process_ids(&id).unwrap();
    let probes: Vec<ProcessProbe> = left
        .iter()
        .map(|pid| ProcessProbe::open(*pid).expect("open a left-behind process"))
        .collect();
    for (pid, probe) in left.iter().zip(&probes) {
        assert!(probe.is_alive().expect("query a left-behind process"));
        assert!(tree.contains(pid), "{pid} outside the job: {tree:?}");
    }
    assert!(!visible, "the session descendant created a visible console");
    fs::write(scratch.path().join("exit"), []).unwrap();
    loop {
        let event = receive(&mut ws).await;
        if event["type"] == "urn:ads:event:session.ended:1" {
            assert_eq!(event["data"]["reason"], "exit");
            assert_eq!(event["data"]["exit_code"], 0);
            break;
        }
    }
    // The daemon gives the slot back on its own, and what ran in its own console is gone too.
    let alive = || {
        probes
            .iter()
            .any(|p| p.is_alive().expect("query a left-behind process"))
    };
    bounded(async {
        while !host.sessions().is_empty() || alive() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert_eq!(f.hooks.automatic_closes(), 1);
}
