use super::*;

use tokio::net::TcpListener;
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::handshake::server::{Request, Response},
};

#[test]
fn smoke_requires_a_successful_reply_to_the_window_request() {
    const ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAD";
    let reply = |rest: &str| format!(r#"{{"jsonrpc":"2.0","id":"{ID}",{rest}}}"#);
    let valid = reply(r#""result":{"harnesses":["claude"],"workdir_aliases":[]}"#);
    assert!(is_smoke_reply(&valid, Some(ID)));
    let missing = reply(
        r#""result":{"harnesses":["claude"],"workdir_aliases":[],"missing_workdir_aliases":["offline"]}"#,
    );
    assert!(is_smoke_reply(&missing, Some(ID)));
    assert!(!is_smoke_reply(&valid, None));
    assert!(!is_smoke_reply(&valid, Some("01ARZ3NDEKTSV4RRFFQ69G5FAE")));
    assert!(!is_smoke_reply(
        r#"{"jsonrpc":"2.0","method":"event","params":{}}"#,
        Some(ID)
    ));
    for refused in [
        r#""error":{"code":-32603}"#,
        r#""result":null"#,
        r#""result":{}"#,
        r#""result":[]"#,
        r#""result":{"workdir_aliases":[]}"#,
        r#""result":{"harnesses":[]}"#,
        r#""result":{"harnesses":[1],"workdir_aliases":[]}"#,
        r#""result":{"harnesses":["claude","claude"],"workdir_aliases":[]}"#,
        r#""result":{"harnesses":[],"workdir_aliases":["a","a"]}"#,
        r#""result":{"harnesses":[],"workdir_aliases":[],"missing_workdir_aliases":["/work"]}"#,
        r#""result":{"harnesses":[],"workdir_aliases":[]},"error":{"code":-32603}"#,
    ] {
        assert!(!is_smoke_reply(&reply(refused), Some(ID)), "{refused}");
    }
    for positional in [
        format!(r#"["2.0","{ID}",{{"harnesses":["claude"],"workdir_aliases":[]}}]"#),
        reply(r#""result":[["claude"],[]]"#),
    ] {
        assert!(!is_smoke_reply(&positional, Some(ID)), "{positional}");
    }
    let window =
        r#"{"jsonrpc":"2.0","id":"window","result":{"harnesses":[],"workdir_aliases":[]}}"#;
    assert!(!is_smoke_reply(window, Some("window")), "the id is a ULID");
}

fn bootstrap(listener: &TcpListener) -> Bootstrap {
    Bootstrap {
        url: format!("ws://{}", listener.local_addr().unwrap()),
        token: "a".repeat(43),
    }
}

#[allow(clippy::result_large_err)] // A assinatura do callback é definida pela biblioteca WebSocket.
async fn accept(
    stream: TcpStream,
    proof_token: Option<&str>,
    wrong_connection: bool,
) -> WebSocketStream<TcpStream> {
    let client = stream.peer_addr().unwrap();
    let server = stream.local_addr().unwrap();
    accept_hdr_async(stream, |request: &Request, mut response: Response| {
        if let Some(token) = proof_token {
            let (client, server) = if wrong_connection {
                (server, client)
            } else {
                (client, server)
            };
            let proof = desktop_proof::sign(
                token,
                request.headers()["sec-websocket-key"].as_bytes(),
                client,
                server,
            );
            response
                .headers_mut()
                .insert(desktop_proof::HEADER, proof.parse().unwrap());
        }
        Ok(response)
    })
    .await
    .unwrap()
}

fn accepted() -> Message {
    Message::Text(
        format!(r#"{{"jsonrpc":"2.0","id":"{HELLO_ID}","result":{{"accepted":true}}}}"#).into(),
    )
}

async fn accept_authenticated(listener: &TcpListener, token: &str) -> WebSocketStream<TcpStream> {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = accept(stream, Some(token), false).await;
    let hello = socket.next().await.unwrap().unwrap().into_text().unwrap();
    let hello: Value = serde_json::from_str(hello.as_str()).unwrap();
    assert_eq!(hello["method"], "auth.hello");
    assert_eq!(hello["params"]["token"], token);
    socket.send(accepted()).await.unwrap();
    socket
}

#[tokio::test]
async fn readiness_requires_a_pong_on_the_authenticated_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bootstrap = bootstrap(&listener);
    let daemon = async {
        let mut socket = accept_authenticated(&listener, &bootstrap.token).await;
        assert_eq!(
            socket.next().await.unwrap().unwrap(),
            Message::Ping(Default::default())
        );
        socket.flush().await.unwrap();
    };
    let (result, ()) = tokio::join!(check_ready(&bootstrap), daemon);
    assert_eq!(result, Ok(()));
    assert!(not_ready_while_port_is_held(&listener, &bootstrap).await);
}

/// The launcher owns the deadline of the check: a limit here would report a slow daemon as one
/// that refused the answer.
#[tokio::test]
async fn readiness_waits_for_a_daemon_slower_than_the_window_limit() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bootstrap = bootstrap(&listener);
    let daemon = async {
        let (stream, _) = listener.accept().await.unwrap();
        tokio::time::pause();
        tokio::time::advance(DEADLINE * 2).await;
        tokio::time::resume();
        let mut socket = accept(stream, Some(&bootstrap.token), false).await;
        assert!(matches!(socket.next().await, Some(Ok(Message::Text(_)))));
        socket.send(accepted()).await.unwrap();
        assert!(matches!(socket.next().await, Some(Ok(Message::Ping(_)))));
        socket.flush().await.unwrap();
    };
    tokio::select! {
        biased;
        result = check_ready(&bootstrap) => assert_eq!(result, Ok(())),
        () = async { daemon.await; std::future::pending().await } => {}
    }
}

/// Readiness against a peer that drops every connection. The listener stays bound, so no
/// other test can take the port in between.
async fn not_ready_while_port_is_held(listener: &TcpListener, bootstrap: &Bootstrap) -> bool {
    let accepted = std::cell::Cell::new(0_u32);
    let closer = async {
        loop {
            drop(listener.accept().await.unwrap());
            accepted.set(accepted.get() + 1);
        }
    };
    let failed = tokio::select! {
        result = check_ready(bootstrap) => result.is_err(),
        () = closer => unreachable!(),
    };
    failed && accepted.get() > 0
}

#[tokio::test]
async fn the_port_of_a_closing_peer_cannot_be_taken_by_another_server() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bootstrap = bootstrap(&listener);
    assert!(not_ready_while_port_is_held(&listener, &bootstrap).await);
    assert!(
        TcpListener::bind(listener.local_addr().unwrap())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn readiness_refuses_an_unproven_listener_without_sending_the_token() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bootstrap = bootstrap(&listener);
    let peer = async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept(stream, Some("different-token"), false).await;
        assert!(!matches!(socket.next().await, Some(Ok(_))));
    };
    let (result, ()) = tokio::join!(check_ready(&bootstrap), peer);
    assert_eq!(result, Err(RELAUNCH));
}

#[tokio::test]
async fn readiness_fails_when_the_daemon_refuses_hello() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bootstrap = bootstrap(&listener);
    let daemon = async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept(stream, Some(&bootstrap.token), false).await;
        assert!(matches!(socket.next().await, Some(Ok(Message::Text(_)))));
        socket.close(None).await.unwrap();
    };
    let (result, ()) = tokio::join!(check_ready(&bootstrap), daemon);
    assert!(result.is_err());
}

#[tokio::test]
async fn reports_retry_for_refused_upgrade_between_authenticated_connections() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bootstrap = bootstrap(&listener);
    let token = bootstrap.token.clone();
    let daemon = tokio::spawn(async move {
        accept_authenticated(&listener, &token).await;
        drop(listener.accept().await.unwrap());
        accept_authenticated(&listener, &token).await;
    });

    let mut state = ConnectionState::Idle;
    let mut socket = connect_socket(&bootstrap, &mut state).await.unwrap();
    assert!(matches!(
        timeout(DEADLINE, socket.next()).await,
        Ok(None | Some(Err(_)))
    ));
    assert!(matches!(
        connect_socket(&bootstrap, &mut state).await,
        Err(RETRY)
    ));
    assert!(connect_socket(&bootstrap, &mut state).await.is_ok());
    timeout(DEADLINE, daemon).await.unwrap().unwrap();
}

async fn listener_without_valid_proof_receives_no_frames(wrong_connection: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bootstrap = bootstrap(&listener);
    let token = bootstrap.token.clone();
    let impostor = tokio::spawn(async move {
        accept_authenticated(&listener, &token).await;
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept(stream, wrong_connection.then_some(token.as_str()), true).await;
        let _ = socket.send(accepted()).await;
        assert!(!matches!(socket.next().await, Some(Ok(_))));
    });

    let mut state = ConnectionState::Idle;
    let mut socket = connect_socket(&bootstrap, &mut state).await.unwrap();
    assert!(matches!(
        timeout(DEADLINE, socket.next()).await,
        Ok(None | Some(Err(_)))
    ));
    let result = connect_socket(&bootstrap, &mut state).await;
    let expected = if wrong_connection {
        RELAUNCH
    } else {
        PROOF_MISSING
    };
    assert_eq!(result.err(), Some(expected));
    timeout(DEADLINE, impostor).await.unwrap().unwrap();
    assert_eq!(
        connect_socket(&bootstrap, &mut state).await.err(),
        Some(expected)
    );
}

#[tokio::test]
async fn missing_proof_sends_no_frames_and_blocks_reconnection() {
    listener_without_valid_proof_receives_no_frames(false).await;
}

#[tokio::test]
async fn proof_for_another_connection_sends_no_frames_and_requires_relaunch() {
    listener_without_valid_proof_receives_no_frames(true).await;
}

fn counted_channel() -> (Channel<Frame>, Arc<std::sync::Mutex<Vec<String>>>) {
    let received = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = received.clone();
    let channel = Channel::new(move |body| {
        if let tauri::ipc::InvokeResponseBody::Json(json) = body {
            sink.lock().unwrap().push(json);
        }
        Ok(())
    });
    (channel, received)
}

fn pending_connection(id: &str, frames: Channel<Frame>) -> Connection {
    let (requests, _) = mpsc::channel(1);
    Connection {
        id: id.into(),
        requests,
        task: tauri::async_runtime::spawn(std::future::pending()),
        end: Ending::new(frames),
    }
}

#[tokio::test]
async fn replaced_connection_tells_its_window_once() {
    let (frames, received) = counted_channel();
    let mut state = ConnectionState::Connected(pending_connection("old", frames.clone()));
    assert!(matches!(state, ConnectionState::Connected(_)));
    assert!(received.lock().unwrap().is_empty());
    state = ConnectionState::Idle;
    assert!(matches!(state, ConnectionState::Idle));
    assert_eq!(*received.lock().unwrap(), [r#"{"kind":"closed"}"#]);

    let connection = pending_connection("ended", frames);
    connection.end.close();
    drop(connection);
    assert_eq!(received.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn desktop_send_rejects_the_previous_connection_id() {
    let (requests, mut incoming) = mpsc::channel(1);
    let (frames, _) = counted_channel();
    let state = ConnectionState::Connected(Connection {
        id: "current".into(),
        requests,
        task: tauri::async_runtime::spawn(std::future::pending()),
        end: Ending::new(frames),
    });
    assert!(matches!(state.sender_for("previous"), Err(UNAVAILABLE)));
    state
        .sender_for("current")
        .unwrap()
        .try_send("command".into())
        .unwrap();
    assert_eq!(incoming.try_recv().unwrap(), "command");
}

#[test]
fn ending_sends_closed_frame_only_once_across_clones() {
    let (frames, received) = counted_channel();
    let ending = Ending::new(frames);
    let relay_ending = ending.clone();
    relay_ending.close();
    ending.close();
    assert_eq!(*received.lock().unwrap(), [r#"{"kind":"closed"}"#]);
}

#[test]
fn smoke_reply_rejects_invalid_json() {
    const ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAD";
    for malformed in ["invalid", "", "{"] {
        assert!(!is_smoke_reply(malformed, Some(ID)), "{malformed:?}");
    }
}
