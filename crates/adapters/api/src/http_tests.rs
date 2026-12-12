use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ads_core::vault::{Secret, VaultError};
use socket2::{Domain, Socket, Type};

use super::*;
use crate::{ApiConfig, ChatRequest, Message, Role, build_request};

const KEY: &str = "sentinel-key-value-0123";

#[derive(Default)]
struct MemoryVault {
    entries: HashMap<String, Vec<u8>>,
    broken: bool,
}

impl MemoryVault {
    fn with(blob: &[u8]) -> Self {
        let mut vault = Self::default();
        vault
            .entries
            .insert("api-key/provider-a/default".into(), blob.to_vec());
        vault
    }
}

impl Vault for MemoryVault {
    fn store(&self, _: SecretName, _: &Secret) -> Result<(), VaultError> {
        Err(VaultError::Unsupported)
    }

    fn read(&self, name: SecretName) -> Result<Option<Secret>, VaultError> {
        if self.broken {
            return Err(VaultError::Unavailable);
        }
        self.entries
            .get(name.as_str().as_ref())
            .map(|blob| Secret::new(blob.clone()))
            .transpose()
    }

    fn remove(&self, _: SecretName) -> Result<(), VaultError> {
        Err(VaultError::Unsupported)
    }
}

/// What the stub does with each connection, in order. `None` reads the request and hangs up.
struct Stub {
    url: String,
    connections: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<String>>>,
}

fn stub(answers: Vec<Option<Vec<u8>>>) -> Stub {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    );
    let connections = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (count, seen) = (connections.clone(), requests.clone());
    thread::spawn(move || {
        let mut answers = answers.into_iter();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            count.fetch_add(1, Ordering::SeqCst);
            seen.lock().unwrap().push(read_request(&mut stream));
            match answers.next() {
                Some(Some(answer)) => {
                    let _ = stream.write_all(&answer);
                }
                Some(None) => {}
                None => thread::sleep(Duration::from_secs(5)),
            }
        }
    });
    Stub {
        url,
        connections,
        requests,
    }
}

fn read_request(stream: &mut TcpStream) -> String {
    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        head.push_str(&line);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    head + "\r\n" + &String::from_utf8(body).unwrap()
}

fn answer(status: &str, extra: &str, body: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = format!(
        "HTTP/1.1 {status}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    bytes.extend_from_slice(body);
    Some(bytes)
}

fn timeouts(request_ms: u64) -> Timeouts {
    Timeouts {
        connect: Duration::from_secs(5),
        request: Duration::from_millis(request_ms),
    }
}

fn plain(vault: MemoryVault) -> HttpTransport<MemoryVault> {
    HttpTransport::with_scheme(vault, timeouts(10_000), false)
}

fn request_to(url: &str) -> PreparedRequest {
    let config = ApiConfig::from_toml(
        r#"
        [providers.provider-a]
        base_url = "https://api.example.com/v1"
        model = "model-x"
        input_usd_per_mtok = 1.0
        output_usd_per_mtok = 2.0
        price_version = "prices-1"
        "#,
    )
    .unwrap();
    let chat = ChatRequest {
        messages: vec![Message {
            role: Role::User,
            content: "hello".into(),
        }],
        max_tokens: None,
        temperature: None,
    };
    let mut prepared = build_request(config.provider("provider-a").unwrap(), &chat).unwrap();
    prepared.url = url.to_owned();
    prepared
}

#[test]
fn sends_one_post_with_the_vault_key_and_returns_the_answer() {
    let server = stub(vec![answer("200 OK", "", b"{\"ok\":true}")]);
    let transport = plain(MemoryVault::with(KEY.as_bytes()));
    let request = request_to(&server.url);
    let response = transport.send(&request).unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"{\"ok\":true}");
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
    let seen = server.requests.lock().unwrap()[0].clone();
    assert!(
        seen.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"),
        "{seen}"
    );
    let lower = seen.to_ascii_lowercase();
    assert!(lower.contains(&format!(
        "authorization: bearer {}\r\n",
        KEY.to_ascii_lowercase()
    )));
    assert!(lower.contains("content-type: application/json\r\n"));
    assert!(seen.ends_with(&request.body));
    assert!(!format!("{transport:?}").contains(KEY));
}

#[test]
fn a_utf16_key_from_the_windows_credential_tools_is_sent_as_ascii() {
    let server = stub(vec![answer("200 OK", "", b"{}")]);
    let wide: Vec<u8> = KEY.encode_utf16().flat_map(u16::to_le_bytes).collect();
    plain(MemoryVault::with(&wide))
        .send(&request_to(&server.url))
        .unwrap();
    let seen = server.requests.lock().unwrap()[0].clone();
    assert!(seen.contains(&format!("Bearer {KEY}\r\n")), "{seen}");
}

#[test]
fn a_key_that_cannot_be_read_or_used_never_opens_a_connection() {
    let mut broken = MemoryVault::with(KEY.as_bytes());
    broken.broken = true;
    for vault in [
        MemoryVault::default(),
        broken,
        MemoryVault::with(b"sk-abc\r\nx-injected: 1"),
        MemoryVault::with(b"key with spaces"),
        MemoryVault::with(&[0xff, 0xfe]),
    ] {
        let server = stub(vec![answer("200 OK", "", b"{}")]);
        let result = plain(vault).send(&request_to(&server.url));
        assert_eq!(result, Err(TransportError::NotSent));
        assert_eq!(server.connections.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn redirects_and_error_statuses_come_back_as_they_came() {
    let target = stub(vec![answer("200 OK", "", b"{}")]);
    let location = format!("location: {}\r\n", target.url);
    let server = stub(vec![
        answer("302 Found", &location, b""),
        answer("307 Temporary Redirect", &location, b""),
        answer("500 Internal Server Error", "", b"down"),
    ]);
    let transport = plain(MemoryVault::with(KEY.as_bytes()));
    for status in [302, 307, 500] {
        assert_eq!(
            transport.send(&request_to(&server.url)).unwrap().status,
            status
        );
    }
    assert_eq!(server.connections.load(Ordering::SeqCst), 3);
    assert_eq!(target.connections.load(Ordering::SeqCst), 0);
}

#[test]
fn a_dropped_connection_is_maybe_sent_and_never_retried() {
    let server = stub(vec![None, answer("200 OK", "", b"{}")]);
    let result = plain(MemoryVault::with(KEY.as_bytes())).send(&request_to(&server.url));
    assert_eq!(result, Err(TransportError::MaybeSent));
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn a_provider_that_never_answers_is_maybe_sent_after_the_request_timeout() {
    let server = stub(vec![]);
    let transport =
        HttpTransport::with_scheme(MemoryVault::with(KEY.as_bytes()), timeouts(300), false);
    let result = transport.send(&request_to(&server.url));
    assert_eq!(result, Err(TransportError::MaybeSent));
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
}

/// Bound but never listening: connections are refused and no other test can take the port.
fn refused_address() -> (Socket, SocketAddr) {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
    socket
        .bind(&SocketAddr::from(([127, 0, 0, 1], 0)).into())
        .unwrap();
    let address = socket.local_addr().unwrap().as_socket().unwrap();
    (socket, address)
}

#[test]
fn the_refused_port_cannot_be_taken_by_another_server() {
    let (_held, address) = refused_address();
    assert!(TcpListener::bind(address).is_err());
}

#[test]
fn a_refused_connection_is_not_sent() {
    let (_held, address) = refused_address();
    let url = format!("http://{address}/v1/chat/completions");
    let result = plain(MemoryVault::with(KEY.as_bytes())).send(&request_to(&url));
    assert_eq!(result, Err(TransportError::NotSent));
}

#[test]
fn the_network_transport_refuses_plain_http() {
    let server = stub(vec![answer("200 OK", "", b"{}")]);
    let transport = HttpTransport::new(MemoryVault::with(KEY.as_bytes()), timeouts(10_000));
    assert_eq!(
        transport.send(&request_to(&server.url)),
        Err(TransportError::NotSent)
    );
    assert_eq!(server.connections.load(Ordering::SeqCst), 0);
}

#[test]
fn reads_one_byte_past_the_response_limit_and_never_cuts_to_it() {
    let exact = vec![b'a'; MAX_RESPONSE_BYTES];
    let over = vec![b'b'; MAX_RESPONSE_BYTES + 1024];
    let server = stub(vec![
        answer("200 OK", "", &exact),
        answer("200 OK", "", &over),
    ]);
    let transport = plain(MemoryVault::with(KEY.as_bytes()));
    let request = request_to(&server.url);
    assert_eq!(
        transport.send(&request).unwrap().body.len(),
        MAX_RESPONSE_BYTES
    );
    assert_eq!(
        transport.send(&request).unwrap().body.len(),
        MAX_RESPONSE_BYTES + 1
    );
}
