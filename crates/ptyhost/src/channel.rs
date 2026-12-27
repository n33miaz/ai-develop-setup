//! The local channel the core connects to: a named pipe on Windows, a Unix socket elsewhere.
//! Only the user running this process can open it.

use std::io;

use crate::config::HostConfig;

/// The stream of one accepted client.
#[cfg(windows)]
pub type Stream = tokio::net::windows::named_pipe::NamedPipeServer;
#[cfg(unix)]
pub type Stream = tokio::net::UnixStream;

/// Where the channel lives: `channel_path` when set, otherwise a per-user place built from
/// `channel_name`.
pub fn endpoint(config: &HostConfig) -> io::Result<String> {
    if !config.channel_path.is_empty() {
        return Ok(config.channel_path.clone());
    }
    default_endpoint(&config.channel_name)
}

#[cfg(windows)]
fn default_endpoint(name: &str) -> io::Result<String> {
    // Pipe names are shared by every user of the machine: the identifier keeps them apart.
    Ok(format!(
        r"\\.\pipe\{name}.{}",
        crate::win::current_user_sid()?
    ))
}

#[cfg(unix)]
fn default_endpoint(name: &str) -> io::Result<String> {
    match std::env::var("XDG_RUNTIME_DIR") {
        Ok(dir) if !dir.is_empty() => Ok(format!("{dir}/{name}.sock")),
        _ => Err(io::Error::new(
            io::ErrorKind::NotFound,
            "XDG_RUNTIME_DIR is not set; set `channel_path`",
        )),
    }
}

/// The stream of a client connected to the channel.
#[cfg(windows)]
pub type ClientStream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
pub type ClientStream = tokio::net::UnixStream;

/// Why a client could not use the channel.
#[derive(Debug)]
pub enum ConnectError {
    /// Nothing answers at the endpoint, or it could not be opened.
    Unavailable(io::Error),
    /// Something answers, but it is not served by the current user; nothing was sent to it.
    NotOwnedByUser,
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unavailable(_) => "the channel is not available",
            Self::NotOwnedByUser => "the channel is not served by the current user",
        })
    }
}

impl std::error::Error for ConnectError {}

/// Connects to the channel at `endpoint` as a client. On Windows the stream is handed over only
/// after confirming that the current user serves the pipe (`win::check_pipe_server`): anyone can
/// create a pipe with this name before the host starts.
/// Must be called inside a Tokio runtime with I/O enabled.
///
/// The check cannot be swapped from outside this crate:
///
/// ```compile_fail
/// use ads_ptyhost::channel::connect_checked;
/// ```
///
/// ```compile_fail
/// use ads_ptyhost::win::check_pipe_server_as;
/// ```
#[cfg(windows)]
pub async fn connect(endpoint: &str) -> Result<ClientStream, ConnectError> {
    connect_checked(endpoint, crate::win::check_pipe_server)
}

/// Connects to the channel at `endpoint` as a client.
/// Must be called inside a Tokio runtime with I/O enabled.
#[cfg(unix)]
pub async fn connect(endpoint: &str) -> Result<ClientStream, ConnectError> {
    tokio::net::UnixStream::connect(endpoint)
        .await
        .map_err(ConnectError::Unavailable)
}

/// `connect` with the check of who serves the pipe given by the caller; private, so only the
/// tests of this crate can pass another check.
#[cfg(windows)]
pub(crate) fn connect_checked(
    endpoint: &str,
    check: impl FnOnce(std::os::windows::io::RawHandle) -> io::Result<()>,
) -> Result<ClientStream, ConnectError> {
    use std::os::windows::io::AsRawHandle;

    let stream = tokio::net::windows::named_pipe::ClientOptions::new()
        .open(endpoint)
        .map_err(ConnectError::Unavailable)?;
    // Dropping the stream on refusal closes the pipe before a single byte goes through it.
    check(stream.as_raw_handle()).map_err(|_| ConnectError::NotOwnedByUser)?;
    Ok(stream)
}

#[cfg(windows)]
pub struct Listener {
    endpoint: String,
    user_sid: String,
    /// The instance waiting for the next client.
    next: Stream,
}

#[cfg(windows)]
impl Listener {
    /// Must be called inside a Tokio runtime with I/O enabled.
    pub fn bind(endpoint: &str) -> io::Result<Self> {
        let user_sid = crate::win::current_user_sid()?;
        let next = crate::win::create_user_pipe(endpoint, &user_sid, true)?;
        Ok(Self {
            endpoint: endpoint.to_owned(),
            user_sid,
            next,
        })
    }

    pub async fn accept(&mut self) -> io::Result<Stream> {
        // A client that opens the pipe and leaves before being accepted makes `connect` fail;
        // that instance is thrown away and the wait goes on with a fresh one.
        while self.next.connect().await.is_err() {
            self.next = crate::win::create_user_pipe(&self.endpoint, &self.user_sid, false)?;
        }
        let next = crate::win::create_user_pipe(&self.endpoint, &self.user_sid, false)?;
        Ok(std::mem::replace(&mut self.next, next))
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
}

#[cfg(unix)]
pub struct Listener {
    endpoint: String,
    /// The socket file made here, the only one that the drop removes.
    file: FileId,
    inner: tokio::net::UnixListener,
}

/// The device, the inode and, since a new file may get the inode of one that is gone, the time it
/// was made, where the system tells it.
#[cfg(unix)]
type FileId = (u64, u64, Option<std::time::SystemTime>);

/// A socket cannot be opened as a file, so its identity comes from its name.
#[cfg(unix)]
fn file_id(meta: &std::fs::Metadata) -> FileId {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino(), meta.created().ok())
}

/// A new name in the folder of `endpoint`, short because a socket path has a small limit.
#[cfg(unix)]
fn new_name(endpoint: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};

    // Two threads can read the same time from the clock.
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let folder = endpoint.rfind('/').map_or("", |at| &endpoint[..=at]);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let part = now.unwrap_or_default().subsec_nanos();
    format!("{folder}.{:x}-{part:x}-{count:x}", std::process::id())
}

#[cfg(unix)]
fn in_use() -> io::Error {
    let text = "the channel path is already in use";
    io::Error::new(io::ErrorKind::AddrInUse, text)
}

/// Removes the socket at `endpoint` if it is still the file `id`. As `ControlDir::remove_file`
/// does, it first moves the entry to a new name and looks at it there; another one is put back,
/// never over a third. `checked` runs before the move, for the tests. Known limit: no call removes
/// a file by its identity, so a process of the user that finds the new name can still replace it.
#[cfg(unix)]
fn remove_socket(endpoint: &str, id: FileId, checked: impl FnOnce()) -> io::Result<()> {
    use std::fs;

    if file_id(&fs::symlink_metadata(endpoint)?) != id {
        return Err(in_use());
    }
    checked();
    let aside = new_name(endpoint);
    fs::rename(endpoint, &aside)?;
    let moved = fs::symlink_metadata(&aside)?;
    if file_id(&moved) == id {
        return fs::remove_file(&aside);
    }
    // A folder has no second name, and its rename replaces nothing but an empty folder.
    let back = match moved.is_dir() {
        true => fs::rename(&aside, endpoint),
        false => fs::hard_link(&aside, endpoint).and_then(|()| fs::remove_file(&aside)),
    };
    back.map_err(|error| {
        let text = format!("another file had the channel path and is now {aside}: {error}");
        io::Error::other(text)
    })?;
    Err(in_use())
}

#[cfg(unix)]
impl Listener {
    /// Must be called inside a Tokio runtime with I/O enabled.
    pub fn bind(endpoint: &str) -> io::Result<Self> {
        Self::bind_with(endpoint, || {}, || {})
    }

    /// `checked_stale` runs before a stale socket is removed and `created` after the new one was
    /// made; tests use them to replace the file at `endpoint`.
    fn bind_with(
        endpoint: &str,
        checked_stale: impl FnOnce(),
        created: impl FnOnce(),
    ) -> io::Result<Self> {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};

        // A socket file nobody answers on is what a previous run left behind; anything else
        // at that path is not ours to remove.
        if let Ok(meta) = std::fs::symlink_metadata(endpoint) {
            let stale = meta.file_type().is_socket()
                && std::os::unix::net::UnixStream::connect(endpoint).is_err();
            if !stale {
                return Err(in_use());
            }
            remove_socket(endpoint, file_id(&meta), checked_stale)?;
        }
        // Made under a name that nobody knows, and given the known one only when it is ready. Known
        // limit: a process of the user that finds that name can replace the socket before this looks.
        let made = new_name(endpoint);
        let inner = tokio::net::UnixListener::bind(&made)?;
        created();
        let file = file_id(&std::fs::symlink_metadata(&made)?);
        let mut listener = Self {
            endpoint: made.clone(),
            file,
            inner,
        };
        std::fs::set_permissions(&made, std::fs::Permissions::from_mode(0o600))?;
        // Unlike a rename, a link replaces nothing.
        std::fs::hard_link(&made, endpoint).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => in_use(),
            _ => error,
        })?;
        listener.endpoint = endpoint.to_owned();
        remove_socket(&made, file, || {})?;
        Ok(listener)
    }

    pub async fn accept(&mut self) -> io::Result<Stream> {
        let (stream, _) = self.inner.accept().await?;
        Ok(stream)
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        // The listener is still open here, so no other file can have its identity.
        let _ = remove_socket(&self.endpoint, self.file, || {});
    }
}

#[cfg(test)]
mod tests;
