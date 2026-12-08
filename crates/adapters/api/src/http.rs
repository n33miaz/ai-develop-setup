//! Network transport over HTTPS. The key is read from the vault inside each `send` and dropped
//! right after; it never reaches an error, a log or a field of this type.

use std::fmt;
use std::io::{ErrorKind, Read};

use ads_core::vault::{ApiKeyName, SecretName, Vault};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Error, Timeout};
use zeroize::Zeroizing;

use crate::chat::{KeyAuth, MAX_RESPONSE_BYTES, PreparedRequest};
use crate::config::Timeouts;
use crate::transport::{Transport, TransportError, TransportResponse};

/// [`Transport`] over HTTPS, with the operating system TLS and trust store. One fresh
/// connection per call: no pool, no proxy, no redirect and no retry.
pub struct HttpTransport<V> {
    agent: Agent,
    vault: V,
}

impl<V> fmt::Debug for HttpTransport<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HttpTransport")
    }
}

impl<V: Vault> HttpTransport<V> {
    pub fn new(vault: V, timeouts: Timeouts) -> Self {
        Self::with_scheme(vault, timeouts, true)
    }

    fn with_scheme(vault: V, timeouts: Timeouts, https_only: bool) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .https_only(https_only)
            .tls_config(tls)
            .proxy(None)
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .timeout_connect(Some(timeouts.connect))
            .timeout_global(Some(timeouts.request))
            .build()
            .new_agent();
        Self { agent, vault }
    }

    fn header_value(&self, key: &KeyAuth) -> Result<Zeroizing<String>, TransportError> {
        let name = ApiKeyName::new(key.handle.reference()).map_err(|_| TransportError::NotSent)?;
        let secret = self
            .vault
            .read(SecretName::ApiKey(name))
            .ok()
            .flatten()
            .ok_or(TransportError::NotSent)?;
        let key_bytes = key_bytes(secret.expose()).ok_or(TransportError::NotSent)?;
        let mut value = Zeroizing::new(String::with_capacity(key.prefix.len() + key_bytes.len()));
        value.push_str(&key.prefix);
        value.extend(key_bytes.iter().map(|&b| char::from(b)));
        Ok(value)
    }
}

/// The key as visible ASCII, stored either as such or as UTF-16LE, the form the Windows
/// credential tools write. Anything else, CR and LF included, is refused.
fn key_bytes(blob: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let visible = |b: &u8| (0x21..=0x7e).contains(b);
    if blob.iter().all(visible) {
        Some(Zeroizing::new(blob.to_vec()))
    } else if blob.len().is_multiple_of(2) && blob.chunks(2).all(|c| visible(&c[0]) && c[1] == 0) {
        Some(Zeroizing::new(blob.iter().step_by(2).copied().collect()))
    } else {
        None
    }
}

impl<V: Vault> Transport for HttpTransport<V> {
    fn send(&self, request: &PreparedRequest) -> Result<TransportResponse, TransportError> {
        let mut call = self.agent.post(&request.url);
        for (name, value) in &request.headers {
            call = call.header(name, value);
        }
        let response = {
            let key = self.header_value(&request.key)?;
            call.header(&request.key.header, key.as_str())
                .send(request.body.as_bytes())
        };
        let response = response.map_err(classify)?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_RESPONSE_BYTES as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|_| TransportError::MaybeSent)?;
        Ok(TransportResponse { status, body })
    }
}

/// Only failures before any HTTP byte leaves are `NotSent`; any doubt is `MaybeSent`.
fn classify(error: Error) -> TransportError {
    match error {
        Error::BadUri(_)
        | Error::Http(_)
        | Error::RequireHttpsOnly(_)
        | Error::HostNotFound
        | Error::ConnectionFailed
        | Error::Timeout(Timeout::Resolve | Timeout::Connect) => TransportError::NotSent,
        Error::Io(io) if io.kind() == ErrorKind::ConnectionRefused => TransportError::NotSent,
        _ => TransportError::MaybeSent,
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
