use crate::host_binary::{Process, Socket, TIMEOUT, authenticate, exchange, receive};
use ads_contracts::CommonIdV1;
use ads_core::{
    queue::DEFAULT_POLICY,
    vault::{Secret, SecretName, Vault, VaultError},
};
use ads_daemon::{audit::open_local_log, events::new_id};
use ads_storage::StorageConfig;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `METHOD_NOT_FOUND` of the local API.
const METHOD_NOT_FOUND: i64 = -32601;
/// `QUEUE_NOT_CONFIGURED` of the local API.
const QUEUE_NOT_CONFIGURED: i64 = -32015;

/// First argument that makes this executable act as the tool of a queue task.
pub(crate) const STUB_TOOL: &str = "--stub-tool";
const STUB_READY: &str = "stub-ready";
/// Printed by the stub tool before the line it read.
const STUB_RECEIVED: &str = "stub-received:";
const TASK_TITLE: &str = "Fix the parser";
/// Created in the work folder to let the stub tool exit.
const STUB_RELEASE: &str = "release";
const VAULT_VARIABLE: &str = "ADS_TEST_VAULT";
const POLL: Duration = Duration::from_millis(20);

type Entries = BTreeMap<String, Vec<u8>>;

/// Synthetic secrets in a scratch file, so the test can read the log its daemon left.
#[derive(Clone)]
pub(crate) struct FileVault {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl FileVault {
    pub(crate) fn from_env() -> Self {
        Self::at(std::env::var_os(VAULT_VARIABLE).unwrap().into())
    }

    fn at(path: PathBuf) -> Self {
        Self {
            path,
            lock: Arc::default(),
        }
    }

    fn entries(&self) -> Result<Entries, VaultError> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| VaultError::Unavailable),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Entries::new()),
            Err(_) => Err(VaultError::Unavailable),
        }
    }

    fn update(&self, change: impl FnOnce(&mut Entries)) -> Result<(), VaultError> {
        let _guard = self.lock.lock().map_err(|_| VaultError::Unavailable)?;
        let mut entries = self.entries()?;
        change(&mut entries);
        let bytes = serde_json::to_vec(&entries).map_err(|_| VaultError::Unavailable)?;
        let staged = self.path.with_extension("tmp");
        std::fs::write(&staged, bytes)
            .and_then(|()| std::fs::rename(&staged, &self.path))
            .map_err(|_| VaultError::Unavailable)
    }
}

impl Vault for FileVault {
    fn store(&self, name: SecretName, secret: &Secret) -> Result<(), VaultError> {
        self.update(|entries| {
            entries.insert(name.as_str().into_owned(), secret.expose().to_vec());
        })
    }

    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        let _guard = self.lock.lock().map_err(|_| VaultError::Unavailable)?;
        let bytes = self.entries()?.remove(name.as_str().as_ref());
        bytes.map(Secret::new).transpose()
    }

    fn remove(&self, name: SecretName) -> Result<(), VaultError> {
        self.update(|entries| {
            entries.remove(name.as_str().as_ref());
        })
    }
}

/// The scratch folders and configuration of one daemon and its terminal host.
struct Installation {
    scratch: crate::temp::Scratch,
    run: String,
    /// The `[organize]` table; without it the shipped default applies.
    organize: Option<Value>,
}

impl Installation {
    fn new() -> Self {
        let run = new_id().unwrap();
        let scratch = crate::temp::Scratch::with_files(
            &format!("controls-binary-{run}"),
            &["daemon.toml", "host.toml", "vault.json", "vault.tmp"],
        )
        .with_subdirs(&[
            (
                "profile/ads",
                &[
                    "local-identities.toml",
                    "audit-binding.lock",
                    "local-runtime.lock",
                ],
            ),
            ("profile", &[]),
            ("control", &["daemon.lock"]),
            ("workspace", &[STUB_RELEASE, "photo.jpg"]),
            (
                "audit",
                &[
                    "audit.db",
                    "audit.db-journal",
                    "audit.db-wal",
                    "audit.db-shm",
                ],
            ),
        ]);
        let installation = Self {
            scratch,
            run,
            organize: None,
        };
        for directory in ["profile", "control", "workspace"] {
            std::fs::create_dir_all(installation.path(directory)).unwrap();
        }
        ads_private_dir::ControlDir::open_user_owned(&installation.path("profile/ads"), true)
            .unwrap()
            .publish(
                "local-identities.toml",
                b"queue_id = 'queue-01'\nowner_id = 'owner-01'\ndevice_id = 'device-01'\n",
            )
            .unwrap();
        installation
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.scratch.path().join(relative)
    }

    /// Starts the host and the daemon with `tools` configured; gives the launch URL as well.
    fn start(&self, tools: Value) -> (Process, Process, String) {
        let host = self.host();
        let (daemon, launch_url) = self.daemon(&[], tools);
        (host, daemon, launch_url)
    }

    fn host(&self) -> Process {
        Process::host(&self.host_config())
    }

    fn host_config(&self) -> PathBuf {
        let host_config = self.path("host.toml");
        let endpoint = format!(r"\\.\pipe\ads-daemon-controls-{}", self.run);
        std::fs::write(&host_config, format!("channel_path = '{endpoint}'\n")).unwrap();
        host_config
    }

    fn daemon(&self, flags: &[&str], tools: Value) -> (Process, String) {
        let mut daemon = Process::start(&mut self.daemon_command(flags, tools));
        let launch_url = daemon.read_ready();
        (daemon, launch_url)
    }

    fn daemon_command(&self, flags: &[&str], tools: Value) -> Command {
        let config = self.path("daemon.toml");
        // The stub tool reads a whole line, so the task text needs the Enter after it.
        let mut settings = json!({
            "queue_text_submit": true,
            "storage": {"audit_database_path": self.path("audit/audit.db")},
            "workdirs": {"workspace": self.path("workspace")},
            "tools": tools,
        });
        if let Some(organize) = &self.organize {
            settings["organize"] = organize.clone();
        }
        std::fs::write(&config, toml::to_string(&settings).unwrap()).unwrap();

        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .arg("--instance-lock")
            .arg(self.path("control/daemon.lock"))
            .args(flags)
            .arg("--config")
            .arg(config)
            .arg("--host-config")
            .arg(self.path("host.toml"))
            .env_clear()
            .env("SystemRoot", std::env::var_os("SystemRoot").unwrap())
            .env("TEMP", self.scratch.path())
            .env("TMP", self.scratch.path())
            .env("LOCALAPPDATA", self.path("profile"))
            .env(VAULT_VARIABLE, self.path("vault.json"));
        command
    }

    /// Every event of the queue stream, read from the anchored log of a stopped daemon.
    fn queue_events(&self) -> Vec<Value> {
        let database = serde_json::to_string(&self.path("audit/audit.db")).unwrap();
        let config =
            StorageConfig::from_toml_str(&format!("audit_database_path = {database}")).unwrap();
        let vault = FileVault::at(self.path("vault.json"));
        let product = open_local_log(&self.path("profile/ads"), &config, vault, &[]).unwrap();
        let log = product.log().unwrap();
        log.read_queue(&CommonIdV1::new("queue-01").unwrap())
            .unwrap()
            .into_iter()
            .map(|stored| serde_json::to_value(stored.event).unwrap())
            .collect()
    }
}

/// Stands in for a tool: reports that it runs and the task it reads, then exits cleanly once
/// released.
pub(crate) fn stub_tool() {
    println!("{STUB_READY}");
    let mut task = String::new();
    std::io::stdin().read_line(&mut task).unwrap();
    println!("{STUB_RECEIVED}{}", task.trim_end());
    let deadline = Instant::now() + TIMEOUT * 2;
    while !Path::new(STUB_RELEASE).is_file() {
        assert!(Instant::now() < deadline, "the stub tool was not released");
        std::thread::sleep(POLL);
    }
}

/// The launcher tells this exit apart from a crash; 75 is part of the contract between versions.
pub(crate) fn a_daemon_whose_host_does_not_answer_says_so() {
    let installation = Installation::new();
    installation.host_config();
    let output = installation
        .daemon_command(&["--without-storage"], json!({}))
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(75), "{error}");
    println!("a_daemon_whose_host_does_not_answer_says_so passed");
}

#[tokio::main(flavor = "current_thread")]
pub(crate) async fn daemon_serves_queue_and_approvals() {
    let installation = Installation::new();
    let _host = installation.host();
    let start = |flags: &[&str]| installation.daemon(flags, json!({}));
    let profile = installation.path("profile");

    // The same files with and without the flag, so only the flag can keep the storage closed.
    let (daemon, launch_url) = start(&["--without-storage"]);
    tokio::time::timeout(TIMEOUT, async {
        let mut ws = authenticate(&launch_url).await;
        for method in ["queue.get", "queue.create"] {
            let reply = exchange(&mut ws, method, json!({"queue_id": "queue-01"})).await;
            assert_eq!(
                reply["error"]["code"], QUEUE_NOT_CONFIGURED,
                "{method}: {reply}"
            );
        }
    })
    .await
    .expect("the daemon without storage did not answer");
    drop(daemon);
    assert_eq!(entries(&profile), ["ads"]);
    assert_eq!(entries(&profile.join("ads")), ["local-identities.toml"]);
    assert!(!installation.path("audit").exists());

    let (_daemon, launch_url) = start(&[]);
    tokio::time::timeout(TIMEOUT, async {
        let mut ws = authenticate(&launch_url).await;
        let queue = json!({"queue_id": "queue-01"});
        let created = exchange(&mut ws, "queue.create", queue.clone()).await;
        let read = exchange(&mut ws, "queue.get", queue).await;
        let listed = exchange(&mut ws, "approval.list", json!({})).await;
        let root = json!({"root": installation.path("workspace")});
        let organized = exchange(&mut ws, "organize.plan", root).await;
        assert_eq!(organized["error"]["code"], METHOD_NOT_FOUND, "{organized}");
        let mut policy: toml::Table = toml::from_str(DEFAULT_POLICY).unwrap();
        policy.remove("task_list_limit");

        assert!(
            created["result"]["accepted"] == true
                && read["result"]
                    == json!({
                        "queue_id": "queue-01",
                        "state": "stopped",
                        "policy": policy,
                        "tasks": [],
                        "more_tasks": false
                    })
                && listed["result"] == json!({"approvals": [], "more": false, "unreadable": 0}),
            "queue.create: {created}\nqueue.get: {read}\napproval.list: {listed}",
        );
    })
    .await
    .expect("queue and approval commands did not finish");
    assert!(installation.path("audit/audit.db").is_file());
    println!("daemon_serves_queue_and_approvals passed");
}

#[tokio::main(flavor = "current_thread")]
pub(crate) async fn an_enabled_daemon_plans_the_organization_of_a_work_folder() {
    let mut installation = Installation::new();
    installation.organize = Some(json!({"file_organization_enabled": true}));
    let workspace = installation.path("workspace");
    std::fs::write(workspace.join("photo.jpg"), b"jpeg").unwrap();
    let (_host, _daemon, launch_url) = installation.start(json!({}));
    tokio::time::timeout(TIMEOUT, async {
        let mut ws = authenticate(&launch_url).await;
        let planned = exchange(&mut ws, "organize.plan", json!({"root": workspace})).await;
        let plan = &planned["result"];
        assert_eq!(plan["dry_run"], true, "{planned}");
        assert_eq!(plan["moves"][0]["source"], "photo.jpg", "{planned}");
        assert_eq!(plan["moves"][0]["consent"], false, "{planned}");

        let outside = json!({"root": installation.path("control")});
        let refused = exchange(&mut ws, "organize.plan", outside).await;
        assert_eq!(
            refused["error"]["data"]["reason"], "root_not_admitted",
            "{refused}"
        );
    })
    .await
    .expect("the organize commands did not finish");
    assert_eq!(entries(&workspace), ["photo.jpg"]);
    println!("an_enabled_daemon_plans_the_organization_of_a_work_folder passed");
}

fn entries(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[tokio::main(flavor = "current_thread")]
pub(crate) async fn an_enabled_queue_runs_a_task_and_moves_it_to_review() {
    let installation = Installation::new();
    let stub = json!({"program": std::env::current_exe().unwrap(), "args": [STUB_TOOL]});
    let (host, daemon, launch_url) = installation.start(json!({"claude": stub}));
    let session_id = tokio::time::timeout(TIMEOUT, async {
        let mut ws = authenticate(&launch_url).await;
        accepted(&mut ws, "queue.create", json!({"queue_id": "queue-01"})).await;
        accepted(
            &mut ws,
            "queue.add",
            json!({
                "queue_id": "queue-01", "title": TASK_TITLE,
                "workspace_alias": "workspace", "tool": "claude"
            }),
        )
        .await;
        assert_eq!(running_session(&mut ws).await, None);

        accepted(&mut ws, "queue.start", json!({"queue_id": "queue-01"})).await;
        let session_id = loop {
            if let Some(id) = running_session(&mut ws).await {
                break id;
            }
            tokio::time::sleep(POLL).await;
        };

        // Events have a connection of their own, so they never mix with command replies.
        let mut events = authenticate(&launch_url).await;
        let stream = json!({"stream": format!("session/{session_id}"), "after_seq": 0});
        accepted(&mut events, "events.subscribe", stream).await;
        let created = receive(&mut events).await;
        assert_eq!(
            created["type"], "urn:ads:event:session.created:1",
            "{created}"
        );
        // The task text reaches the tool itself, not only its terminal.
        let received = format!("{STUB_RECEIVED}{TASK_TITLE}");
        let mut output = Vec::new();
        while !String::from_utf8_lossy(&output).contains(&received) {
            let event = receive(&mut events).await;
            assert_eq!(event["type"], "urn:ads:event:session.output:1", "{event}");
            let payload = event["data"]["payload"].as_str().unwrap();
            output.extend(STANDARD.decode(payload).unwrap());
        }
        assert_eq!(running_session(&mut ws).await, Some(session_id.clone()));

        std::fs::write(installation.path("workspace").join(STUB_RELEASE), []).unwrap();
        let ended = loop {
            let event = receive(&mut events).await;
            if event["type"] != "urn:ads:event:session.output:1" {
                break event;
            }
        };
        assert_eq!(ended["type"], "urn:ads:event:session.ended:1", "{ended}");
        assert_eq!(ended["data"]["reason"], "exit", "{ended}");
        assert_eq!(ended["data"]["exit_code"], 0, "{ended}");
        while running_session(&mut ws).await.is_some() {
            tokio::time::sleep(POLL).await;
        }
        session_id
    })
    .await
    .expect("the queued task did not finish");
    drop(daemon);
    drop(host);

    let events = installation.queue_events();
    let kinds: Vec<_> = events
        .iter()
        .map(|event| event["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "urn:ads:event:queue.created:2",
            "urn:ads:event:queue.task_created:4",
            "urn:ads:event:queue.enabled:1",
            "urn:ads:event:queue.task_state_changed:2",
            "urn:ads:event:queue.task_state_changed:2",
        ]
    );
    let task_id = events[1]["data"]["task_id"].as_str().unwrap();
    let start_id = events[3]["id"].as_str().unwrap();
    assert_eq!(session_id, format!("queue:{start_id}"));
    for (event, from, to) in [
        (&events[3], "queued", "running"),
        (&events[4], "running", "review"),
    ] {
        let data = &event["data"];
        assert_eq!(data["task_id"], task_id, "{event}");
        assert_eq!(data["from"], from, "{event}");
        assert_eq!(data["to"], to, "{event}");
        assert_eq!(data["attempts"], 1, "{event}");
        assert_eq!(data["failure"], Value::Null, "{event}");
    }
    println!("an_enabled_queue_runs_a_task_and_moves_it_to_review passed");
}

async fn accepted(ws: &mut Socket, method: &str, params: Value) {
    let reply = exchange(ws, method, params).await;
    assert_eq!(reply["result"]["accepted"], true, "{method}: {reply}");
}

async fn running_session(ws: &mut Socket) -> Option<String> {
    let reply = exchange(ws, "queue.get", json!({"queue_id": "queue-01"})).await;
    assert_eq!(reply["result"]["queue_id"], "queue-01", "{reply}");
    reply["result"]["running_session_id"]
        .as_str()
        .map(str::to_owned)
}
