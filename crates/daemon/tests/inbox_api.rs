//! `inbox.get` through the authenticated local API: the counts, the unavailable state and the
//! refusals.

use ads_daemon::api::{ApiConfig, ApiError, DisabledLauncher, InboxFile, LocalApi};
use ads_daemon::events::new_id;
use ads_daemon::pty_client::{ClientConfig, PtyClient};
use ads_ptyhost::{FakeBackend, HostConfig, PtyHost, server};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest},
};

type Socket = WebSocketStream<TcpStream>;

struct Fixture {
    port: u16,
    token: String,
    api: tokio::task::JoinHandle<Result<(), ApiError>>,
    peer: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.api.abort();
        self.peer.abort();
    }
}

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("test timeout")
}

async fn fixture(file: Option<&Path>) -> Fixture {
    let backend = Arc::new(FakeBackend::with_echo());
    let host = Arc::new(PtyHost::new(backend, HostConfig::defaults()).unwrap());
    let (near, far) = tokio::io::duplex(262144);
    let peer = tokio::spawn(server::connection(host.clone(), far));
    let client = bounded(PtyClient::over(
        near,
        ClientConfig::recommended(host.config()),
    ))
    .await
    .unwrap();
    let mut config = ApiConfig::from_toml_str("").unwrap();
    config.inbox_counts_file = file.map_or("", |path| path.to_str().unwrap()).into();
    let inbox = InboxFile::from_config(&config, None);
    let mut api = LocalApi::bind(config, client, Arc::new(DisabledLauncher))
        .await
        .unwrap();
    if let Some(inbox) = inbox {
        api = api.with_inbox(Arc::new(inbox));
    }
    let port = api.port().unwrap();
    let url = api.launch_url().unwrap();
    let token = url.split_once("&token=").unwrap().1.to_owned();
    Fixture {
        port,
        token,
        api: tokio::spawn(api.run()),
        peer,
    }
}

async fn connect(f: &Fixture) -> Socket {
    let mut request = format!("ws://127.0.0.1:{}/", f.port)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", "http://127.0.0.1:5173".parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", f.port)).await.unwrap();
    bounded(tokio_tungstenite::client_async(request, stream))
        .await
        .unwrap()
        .0
}

fn command(method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({"idempotency_key": new_id().unwrap(), "origin": "local"});
    json!({"jsonrpc": "2.0", "id": new_id().unwrap(), "method": method, "params": params})
}

fn remote(mut value: Value) -> Value {
    value["params"]["_meta"]["origin"] = json!("remote");
    value["params"]["_meta"]["remote"] = json!({"device_id": "other", "signature": STANDARD.encode([0;64]), "nonce": STANDARD.encode([0;16]), "counter": 1, "expires_at": "2030-01-01T00:00:00Z"});
    value
}

fn valid(schema: &str, value: &Value) -> bool {
    ads_contracts::reencode(schema, value.clone())
        .unwrap()
        .is_ok()
}

async fn exchange(ws: &mut Socket, value: &Value) -> Value {
    bounded(ws.send(Message::Text(value.to_string().into())))
        .await
        .unwrap();
    let Message::Text(text) = bounded(ws.next()).await.unwrap().unwrap() else {
        panic!("expected text")
    };
    let reply: Value = serde_json::from_str(&text).unwrap();
    assert!(
        valid("urn:ads:contract:local-api.server-message:14", &reply),
        "{reply}"
    );
    if let Some(code) = reply["error"].get("code") {
        assert!(
            valid("urn:ads:contract:local-api.error-code:6", code),
            "{reply}"
        );
    }
    assert_eq!(reply["id"], value["id"]);
    reply
}

async fn authenticated(f: &Fixture) -> Socket {
    let mut ws = connect(f).await;
    let hello = exchange(&mut ws, &command("auth.hello", json!({"token": f.token}))).await;
    assert_eq!(hello["result"]["accepted"], true);
    ws
}

struct Counts(PathBuf);
impl Counts {
    fn new() -> Self {
        let name = format!("ads-inbox-api-{}.counts", new_id().unwrap());
        // The daemon refuses short names and the verbatim prefix of Windows.
        let folder = std::env::temp_dir().canonicalize().unwrap();
        let folder = folder.to_str().unwrap().trim_start_matches(r"\\?\");
        Self(Path::new(folder).join(name))
    }
    fn write(&self, value: &Value) {
        std::fs::write(&self.0, value.to_string()).unwrap();
    }
}
impl Drop for Counts {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn record() -> Value {
    let mut record: Value = serde_json::from_str(include_str!(
        "../../../contracts/golden/record.inbox-counts.v1/valid/01-base.json"
    ))
    .unwrap();
    let now = time::OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .unwrap();
    record["counted_at"] = json!(
        now.format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    );
    record
}

async fn served(ws: &mut Socket) -> Value {
    let reply = exchange(ws, &command("inbox.get", json!({}))).await;
    assert!(
        valid("urn:ads:command:inbox.get.response:1", &reply),
        "{reply}"
    );
    reply["result"]["counts"].clone()
}

#[tokio::test]
async fn serves_the_published_counts_and_follows_the_file() {
    let file = Counts::new();
    let f = fixture(Some(&file.0)).await;
    let mut ws = authenticated(&f).await;
    assert_eq!(served(&mut ws).await, Value::Null, "missing file");
    let mut counts = record();
    file.write(&counts);
    assert_eq!(served(&mut ws).await, counts);
    counts["overdue"] = json!(4);
    file.write(&counts);
    assert_eq!(served(&mut ws).await["overdue"], 4);
}

#[tokio::test]
async fn a_file_outside_the_contract_is_unavailable_and_never_quoted() {
    let file = Counts::new();
    let f = fixture(Some(&file.0)).await;
    let mut ws = authenticated(&f).await;
    let mut with_text = record();
    with_text["items"] = json!(["Renew the certificate"]);
    let mut old = record();
    old["counted_at"] = json!("2020-01-02T03:04:05Z");
    for value in [with_text, old, json!("{broken"), json!({"version": 1})] {
        file.write(&value);
        assert_eq!(served(&mut ws).await, Value::Null, "{value}");
    }
    std::fs::write(&file.0, [0xff, 0xfe]).unwrap();
    assert_eq!(served(&mut ws).await, Value::Null, "not UTF-8");
}

#[tokio::test]
async fn a_repeated_priority_is_unavailable() {
    let file = Counts::new();
    let f = fixture(Some(&file.0)).await;
    let mut ws = authenticated(&f).await;
    let mut counts = record();
    let entries = |second: &str| json!([{"priority": "urgent", "count": 4}, {"priority": second, "count": 2}]);
    counts["other_priority"] = json!(0);
    counts["by_priority"] = entries("high");
    file.write(&counts);
    assert_eq!(served(&mut ws).await, counts);
    counts["by_priority"] = entries("urgent");
    file.write(&counts);
    assert_eq!(served(&mut ws).await, Value::Null);
}

#[test]
fn a_home_path_is_refused_at_the_start_like_an_absolute_one() {
    let start = |path| ApiConfig::from_toml_str(&format!("inbox_counts_file = '{path}'"));
    assert!(start("~/inbox/inbox.counts").is_ok());
    for path in ["/a/../b", "~/../b", "/a*b", "~/a*b", "~//tmp/x"] {
        let refused = start(path).err().map(|error| error.code());
        assert_eq!(refused, Some(ApiError::Invalid.code()), "{path}");
    }
}

#[tokio::test]
async fn without_a_configured_file_the_counts_are_unavailable() {
    let f = fixture(None).await;
    let mut ws = authenticated(&f).await;
    assert_eq!(served(&mut ws).await, Value::Null);
}

#[tokio::test]
async fn a_remote_origin_and_an_unknown_param_are_refused() {
    let file = Counts::new();
    file.write(&record());
    let f = fixture(Some(&file.0)).await;
    let mut ws = authenticated(&f).await;
    let reply = exchange(&mut ws, &remote(command("inbox.get", json!({})))).await;
    assert!(reply.get("result").is_none(), "{reply}");
    assert_eq!(reply["error"]["code"], ApiError::Remote.code());
    let reply = exchange(&mut ws, &command("inbox.get", json!({"path": "x"}))).await;
    assert_eq!(reply["error"]["code"], ApiError::Invalid.code());
}
