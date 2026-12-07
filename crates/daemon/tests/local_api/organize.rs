use super::{
    Fixture, Socket, TestLauncher, authenticated, bounded, closed, command, connect,
    fixture_with_organize, remote, transmit,
};
use ads_core::gate::{AbsPath, GatePolicy, HostFacts};
use ads_core::organize::OrganizePolicy;
use ads_daemon::api::ApiConfig;
use ads_daemon::organize::OrganizeService;
use ads_ptyhost::HostConfig;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use tokio_tungstenite::tungstenite::Message;

#[path = "../common/temp.rs"]
mod temp;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Folders {
    work: PathBuf,
    outside: PathBuf,
}

impl Folders {
    fn new() -> Self {
        let base = temp::directory().join(format!(
            "rpc-organize-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let (work, outside) = (base.join("work"), base.join("outside"));
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(work.join("a.jpg"), "jpeg").unwrap();
        fs::write(work.join("b.png"), "png").unwrap();
        fs::write(work.join("notes.txt"), "text").unwrap();
        fs::write(outside.join("c.jpg"), "other").unwrap();
        Self { work, outside }
    }

    fn service(&self, enabled: bool) -> Arc<OrganizeService> {
        let home = self.work.parent().unwrap().join("fake-home");
        let gate = GatePolicy::from_toml_str(
            "",
            &HostFacts {
                user_home: home.to_str().unwrap(),
            },
        )
        .unwrap()
        .with_work_roots(vec![AbsPath::parse(self.work.to_str().unwrap()).unwrap()]);
        Arc::new(OrganizeService::new(
            enabled,
            OrganizePolicy::recommended(),
            gate,
            Vec::new(),
        ))
    }
}

fn tree(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, dir: &Path, found: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                found.insert(rel, "<dir>".to_owned());
                walk(root, &path, found);
            } else {
                found.insert(rel, fs::read_to_string(&path).unwrap());
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(root, root, &mut found);
    found
}

async fn serve(service: Option<Arc<OrganizeService>>) -> Fixture {
    fixture_with_organize(
        ApiConfig::from_toml_str("allowed_origins = ['http://127.0.0.1:5173']").unwrap(),
        Arc::new(TestLauncher),
        HostConfig::defaults(),
        service,
    )
    .await
}

/// Sends `value` and reads the reply, which must be a server message of version 11.
async fn ask(ws: &mut Socket, value: &Value) -> Value {
    transmit(ws, value).await;
    let Message::Text(text) = bounded(ws.next()).await.unwrap().unwrap() else {
        panic!("expected text")
    };
    let reply: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(reply["id"], value["id"]);
    assert!(
        ads_contracts::reencode(
            "urn:ads:contract:local-api.server-message:12",
            reply.clone()
        )
        .unwrap()
        .is_ok(),
        "{reply}"
    );
    reply
}

fn root(folders: &Folders) -> Value {
    json!(folders.work.to_str().unwrap())
}

async fn plan(ws: &mut Socket, folders: &Folders) -> Value {
    let reply = ask(
        ws,
        &command("organize.plan", json!({"root": root(folders)})),
    )
    .await;
    reply["result"].clone()
}

fn apply(folders: &Folders, plan: &Value, consented: &[&str]) -> Value {
    command(
        "organize.apply",
        json!({"root": root(folders), "plan": plan, "consented": consented}),
    )
}

#[tokio::test]
async fn organize_methods_refuse_a_connection_that_did_not_authenticate() {
    let folders = Folders::new();
    let before = tree(&folders.work);
    let f = serve(Some(folders.service(true))).await;
    let mut ws = connect(&f, Some("http://127.0.0.1:5173"), None)
        .await
        .unwrap();
    transmit(
        &mut ws,
        &command("organize.plan", json!({"root": root(&folders)})),
    )
    .await;
    closed(&mut ws).await;
    assert_eq!(tree(&folders.work), before);
}

#[tokio::test]
async fn organize_plan_answers_a_dry_run_and_leaves_the_disk_alone() {
    let folders = Folders::new();
    let before = tree(&folders.work);
    let f = serve(Some(folders.service(true))).await;
    let mut ws = authenticated(&f).await;
    let plan = plan(&mut ws, &folders).await;
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["moves"].as_array().unwrap().len(), 3);
    assert!(
        plan["moves"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["consent"] == false)
    );
    assert_eq!(tree(&folders.work), before);
}

#[tokio::test]
async fn organize_plan_refuses_a_folder_outside_the_fence() {
    let folders = Folders::new();
    let before = tree(&folders.outside);
    let f = serve(Some(folders.service(true))).await;
    let mut ws = authenticated(&f).await;
    let reply = ask(
        &mut ws,
        &command(
            "organize.plan",
            json!({"root": folders.outside.to_str().unwrap()}),
        ),
    )
    .await;
    assert_eq!(reply["error"]["code"], -32602);
    assert_eq!(reply["error"]["data"]["reason"], "root_not_admitted");
    assert_eq!(tree(&folders.outside), before);
}

#[tokio::test]
async fn organize_apply_refuses_without_explicit_consent() {
    let folders = Folders::new();
    let f = serve(Some(folders.service(true))).await;
    let mut ws = authenticated(&f).await;
    let plan = plan(&mut ws, &folders).await;
    let before = tree(&folders.work);
    let none = ask(&mut ws, &apply(&folders, &plan, &[])).await;
    assert_eq!(none["error"]["code"], -32602);
    let unknown = ask(&mut ws, &apply(&folders, &plan, &["missing.bin"])).await;
    assert_eq!(unknown["error"]["code"], -32602);
    assert_eq!(unknown["error"]["data"]["reason"], "consent_refused");
    let outside = ask(
        &mut ws,
        &command(
            "organize.apply",
            json!({"root": folders.outside.to_str().unwrap(), "plan": plan, "consented": ["a.jpg"]}),
        ),
    )
    .await;
    assert_eq!(outside["error"]["code"], -32602);
    assert_eq!(tree(&folders.work), before);
    assert!(folders.outside.join("c.jpg").exists());
}

#[tokio::test]
async fn organize_apply_moves_only_the_consented_items() {
    let folders = Folders::new();
    let f = serve(Some(folders.service(true))).await;
    let mut ws = authenticated(&f).await;
    let plan = plan(&mut ws, &folders).await;
    let reply = ask(&mut ws, &apply(&folders, &plan, &["a.jpg"])).await;
    let moved = reply["result"]["moved"].as_array().unwrap();
    assert_eq!(moved.len(), 1, "{reply}");
    assert_eq!(moved[0]["source"], "a.jpg");
    assert_eq!(reply["result"]["failed"], Value::Null);
    let destination = folders.work.join(moved[0]["destination"].as_str().unwrap());
    let backup = folders.work.join(moved[0]["backup"].as_str().unwrap());
    assert_eq!(fs::read_to_string(destination).unwrap(), "jpeg");
    assert_eq!(fs::read_to_string(backup).unwrap(), "jpeg");
    assert!(!folders.work.join("a.jpg").exists());
    assert_eq!(
        fs::read_to_string(folders.work.join("b.png")).unwrap(),
        "png"
    );
    assert_eq!(
        fs::read_to_string(folders.work.join("notes.txt")).unwrap(),
        "text"
    );
    let after = tree(&folders.work);
    let again = ask(&mut ws, &apply(&folders, &plan, &["a.jpg"])).await;
    assert_eq!(again["error"]["code"], -32602, "{again}");
    assert_eq!(tree(&folders.work), after);
}

#[tokio::test]
async fn organize_methods_refuse_remote_origin_and_a_missing_service() {
    let folders = Folders::new();
    let before = tree(&folders.work);
    let f = serve(Some(folders.service(true))).await;
    let mut ws = authenticated(&f).await;
    let request = remote(command("organize.plan", json!({"root": root(&folders)})));
    assert_eq!(ask(&mut ws, &request).await["error"]["code"], -32010);
    drop(f);
    let f = serve(None).await;
    let mut ws = authenticated(&f).await;
    let missing = command("organize.plan", json!({"root": root(&folders)}));
    assert_eq!(ask(&mut ws, &missing).await["error"]["code"], -32601);
    let f = serve(Some(folders.service(false))).await;
    let mut ws = authenticated(&f).await;
    let off = command("organize.plan", json!({"root": root(&folders)}));
    assert_eq!(ask(&mut ws, &off).await["error"]["code"], -32601);
    assert_eq!(tree(&folders.work), before);
}
