use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use ads_contracts::{CommandHarnessListResponseV2, desktop_proof};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, WebviewWindow, ipc::Channel};
use tokio::{
    net::TcpStream,
    sync::{Mutex, mpsc},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, client_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use zeroize::Zeroizing;

use super::{Bootstrap, trusted_window};

const UNAVAILABLE: &str = "desktop connection unavailable";
const RETRY: &str = "desktop connection retry";
const PROOF_MISSING: &str = "desktop identity proof missing";
const RELAUNCH: &str = "desktop relaunch required";
const DEADLINE: Duration = Duration::from_secs(5);
const HELLO_ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAB";

pub(super) struct Bridge {
    bootstrap: Bootstrap,
    smoke: bool,
    connection: Mutex<ConnectionState>,
}

enum ConnectionState {
    Idle,
    Connected(Connection),
    Blocked(&'static str),
}

impl ConnectionState {
    fn sender_for(&self, id: &str) -> Result<mpsc::Sender<String>, &'static str> {
        match self {
            Self::Connected(connection) if connection.id == id => Ok(connection.requests.clone()),
            _ => Err(UNAVAILABLE),
        }
    }
}

struct Connection {
    id: String,
    requests: mpsc::Sender<String>,
    task: tauri::async_runtime::JoinHandle<()>,
    end: Ending,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.task.abort();
        self.end.close();
    }
}

/// Sends `Frame::Closed` once, whether the relay ends by itself or the connection is
/// replaced, so the window never keeps a socket that will receive nothing more.
#[derive(Clone)]
struct Ending {
    frames: Channel<Frame>,
    sent: Arc<AtomicBool>,
}

impl Ending {
    fn new(frames: Channel<Frame>) -> Self {
        Self {
            frames,
            sent: Arc::new(AtomicBool::new(false)),
        }
    }

    fn close(&self) {
        if !self.sent.swap(true, Ordering::AcqRel) {
            let _ = self.frames.send(Frame::Closed);
        }
    }
}

impl Bridge {
    pub(super) fn new(bootstrap: Bootstrap, smoke: bool) -> Self {
        Self {
            bootstrap,
            smoke,
            connection: Mutex::new(ConnectionState::Idle),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", content = "text", rename_all = "snake_case")]
pub(super) enum Frame {
    Message(String),
    Closed,
}

async fn authenticate(bootstrap: &Bootstrap) -> Result<WebSocketStream<TcpStream>, &'static str> {
    let address = bootstrap.url.strip_prefix("ws://").ok_or(RETRY)?;
    let stream = TcpStream::connect(address).await.map_err(|_| RETRY)?;
    let client = stream.local_addr().map_err(|_| RETRY)?;
    let server = stream.peer_addr().map_err(|_| RETRY)?;
    let request = bootstrap
        .url
        .as_str()
        .into_client_request()
        .map_err(|_| RETRY)?;
    let nonce = request.headers()["sec-websocket-key"].clone();
    let (mut socket, response) = client_async(request, stream).await.map_err(|_| RETRY)?;
    let proof = response
        .headers()
        .get(desktop_proof::HEADER)
        .ok_or(PROOF_MISSING)?;
    if !desktop_proof::verify(
        &bootstrap.token,
        nonce.as_bytes(),
        client,
        server,
        proof.as_bytes(),
    ) {
        return Err(RELAUNCH);
    }
    let hello = Zeroizing::new(format!(
        r#"{{"jsonrpc":"2.0","id":"{HELLO_ID}","method":"auth.hello","params":{{"token":"{}","_meta":{{"origin":"local","idempotency_key":"{HELLO_ID}"}}}}}}"#,
        bootstrap.token
    ));
    socket
        .send(Message::Text(hello.as_str().into()))
        .await
        .map_err(|_| RETRY)?;
    drop(hello);
    let Some(Ok(Message::Text(reply))) = socket.next().await else {
        return Err(RETRY);
    };
    let reply: Value = serde_json::from_str(&reply).map_err(|_| RETRY)?;
    if reply["jsonrpc"] != "2.0"
        || reply["id"] != HELLO_ID
        || reply.get("error").is_some()
        || reply["result"]["accepted"] != true
    {
        return Err(RETRY);
    }
    Ok(socket)
}

pub(super) async fn check_ready(bootstrap: &Bootstrap) -> Result<(), &'static str> {
    timeout(DEADLINE, async {
        let mut socket = authenticate(bootstrap).await?;
        socket
            .send(Message::Ping(Default::default()))
            .await
            .map_err(|_| UNAVAILABLE)?;
        match socket.next().await {
            Some(Ok(Message::Pong(bytes))) if bytes.is_empty() => Ok(()),
            _ => Err(UNAVAILABLE),
        }
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

async fn connect_socket(
    bootstrap: &Bootstrap,
    connection: &mut ConnectionState,
) -> Result<WebSocketStream<TcpStream>, &'static str> {
    if let ConnectionState::Blocked(reason) = connection {
        return Err(reason);
    }
    *connection = ConnectionState::Idle;
    let result = timeout(DEADLINE, authenticate(bootstrap))
        .await
        .unwrap_or(Err(RETRY));
    if let Err(reason @ (PROOF_MISSING | RELAUNCH)) = result {
        *connection = ConnectionState::Blocked(reason);
    }
    result
}

/// A reply to the window's own `harness.list` that the interface accepts: valid by
/// `command.harness.list.response:2` and with the id of the request. The reply and its
/// `result` have to be JSON objects: serde would also read either struct from an array.
fn is_smoke_reply(text: &str, request_id: Option<&str>) -> bool {
    let Some(request_id) = request_id else {
        return false;
    };
    let objects = serde_json::from_str::<Value>(text)
        .is_ok_and(|reply| reply.is_object() && reply["result"].is_object());
    objects
        && serde_json::from_str::<CommandHarnessListResponseV2>(text)
            .is_ok_and(|reply| reply.id.as_str() == request_id)
}

async fn relay(
    mut socket: WebSocketStream<TcpStream>,
    mut requests: mpsc::Receiver<String>,
    frames: &Channel<Frame>,
    smoke: Option<AppHandle>,
) -> Result<(), ()> {
    let mut smoke_request_id = None;
    loop {
        tokio::select! {
            request = requests.recv() => {
                let Some(request) = request else { return Ok(()) };
                if smoke.is_some()
                    && let Ok(command) = serde_json::from_str::<Value>(&request)
                    && command["method"] == "harness.list"
                    && let Some(id) = command["id"].as_str()
                {
                    smoke_request_id = Some(id.to_owned());
                }
                timeout(DEADLINE, socket.send(Message::Text(request.into())))
                    .await.map_err(|_| ())?.map_err(|_| ())?;
            }
            message = socket.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    frames.send(Frame::Message(text.to_string())).map_err(|_| ())?;
                    if let Some(app) = &smoke
                        && is_smoke_reply(&text, smoke_request_id.as_deref())
                    {
                        app.exit(0);
                        return Ok(());
                    }
                }
                Some(Ok(Message::Ping(_))) => {
                    timeout(DEADLINE, socket.flush()).await.map_err(|_| ())?.map_err(|_| ())?;
                }
                Some(Ok(Message::Pong(_))) => {}
                _ => return Ok(()),
            }
        }
    }
}

#[tauri::command]
pub(super) async fn desktop_connect(
    window: WebviewWindow,
    bridge: tauri::State<'_, Bridge>,
    id: String,
    frames: Channel<Frame>,
) -> Result<(), &'static str> {
    if !trusted_window(&window) {
        return Err(UNAVAILABLE);
    }
    let mut connection = bridge.connection.lock().await;
    let socket = connect_socket(&bridge.bootstrap, &mut connection).await?;
    let smoke = bridge.smoke.then(|| window.app_handle().clone());
    let (requests, incoming) = mpsc::channel(1);
    let end = Ending::new(frames.clone());
    let task_end = end.clone();
    let task = tauri::async_runtime::spawn(async move {
        let _ = relay(socket, incoming, &frames, smoke).await;
        task_end.close();
    });
    *connection = ConnectionState::Connected(Connection {
        id,
        requests,
        task,
        end,
    });
    Ok(())
}

#[tauri::command]
pub(super) async fn desktop_send(
    window: WebviewWindow,
    bridge: tauri::State<'_, Bridge>,
    id: String,
    text: String,
) -> Result<(), &'static str> {
    if !trusted_window(&window) {
        return Err(UNAVAILABLE);
    }
    let request: Value = serde_json::from_str(&text).map_err(|_| UNAVAILABLE)?;
    if request["method"]
        .as_str()
        .is_none_or(|method| method == "auth.hello")
    {
        return Err(UNAVAILABLE);
    }
    let sender = bridge.connection.lock().await.sender_for(&id)?;
    timeout(DEADLINE, sender.send(text))
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)
}

#[tauri::command]
pub(super) async fn desktop_disconnect(
    window: WebviewWindow,
    bridge: tauri::State<'_, Bridge>,
    id: String,
) -> Result<(), &'static str> {
    if !trusted_window(&window) {
        return Err(UNAVAILABLE);
    }
    let mut connection = bridge.connection.lock().await;
    if matches!(&*connection, ConnectionState::Connected(active) if active.id == id) {
        *connection = ConnectionState::Idle;
    }
    Ok(())
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
