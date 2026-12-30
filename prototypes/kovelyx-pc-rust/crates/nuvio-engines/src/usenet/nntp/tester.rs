//! `NntpProviderTester.kt`: connects and signs in to an NNTP provider the way playback will, so
//! settings can be checked before anything is played. Results are categories only: raw errors
//! could echo credentials.

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::usenet::model::UsenetProvider;

/// `UsenetProviderTestResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UsenetProviderTestResult {
    Success,
    Unreachable,
    Tls,
    Auth,
    Refused,
    PrivateNetwork,
    Invalid,
}

pub const TIMEOUT: Duration = Duration::from_millis(10_000);
const MIN_ATTEMPT: Duration = Duration::from_millis(2_000);
const MAX_LINE: usize = 1024;

/// A plain or TLS connection.
pub enum NntpStream {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl NntpStream {
    fn socket(&self) -> &TcpStream {
        match self {
            Self::Plain(socket) => socket,
            Self::Tls(stream) => &stream.sock,
        }
    }
}

impl Read for NntpStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.read(buf),
            Self::Tls(stream) => stream.read(buf),
        }
    }
}

impl Write for NntpStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.write(buf),
            Self::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(socket) => socket.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

/// `NntpSession`: one NNTP connection with its own read buffer, so status lines and multi-line
/// bodies can be read from the same stream without reading past the end of a reply.
pub struct NntpSession {
    stream: NntpStream,
    buffer: Box<[u8]>,
    position: usize,
    limit: usize,
}

const IN_LINE: u8 = 0;
const AFTER_CR: u8 = 1;
const AT_LINE_START: u8 = 2;
const AFTER_DOT: u8 = 3;
const AFTER_DOT_CR: u8 = 4;
const DONE: u8 = 5;

impl NntpSession {
    pub fn new(stream: NntpStream) -> Self {
        Self {
            stream,
            buffer: vec![0u8; 64 * 1024].into_boxed_slice(),
            position: 0,
            limit: 0,
        }
    }

    pub fn set_timeout(&self, timeout: Duration) {
        let _ = self.stream.socket().set_read_timeout(Some(timeout));
    }

    pub fn command(&mut self, line: &str) -> io::Result<()> {
        self.stream.write_all(format!("{line}\r\n").as_bytes())?;
        self.stream.flush()
    }

    /// Several commands in one write, for pipelining.
    pub fn commands(&mut self, lines: &[String]) -> io::Result<()> {
        let joined: String = lines.iter().map(|line| format!("{line}\r\n")).collect();
        self.stream.write_all(joined.as_bytes())?;
        self.stream.flush()
    }

    fn fill(&mut self) -> io::Result<bool> {
        self.position = 0;
        self.limit = self.stream.read(&mut self.buffer)?;
        Ok(self.limit > 0)
    }

    /// A status line without its CRLF; `None` when the connection closed.
    pub fn read_line(&mut self) -> io::Result<Option<String>> {
        let mut line = String::new();
        loop {
            if self.position == self.limit && !self.fill()? {
                return Ok(None);
            }
            while self.position < self.limit {
                let byte = self.buffer[self.position];
                self.position += 1;
                if byte == b'\n' {
                    if line.ends_with('\r') {
                        line.pop();
                    }
                    return Ok(Some(line));
                }
                if line.len() < MAX_LINE {
                    line.push(byte as char);
                }
            }
        }
    }

    /// Reads a multi-line body up to its terminating "." line, reporting the bytes as they arrive;
    /// returns its size. A following pipelined reply stays buffered.
    pub fn skip_body(&mut self, on_bytes: &mut dyn FnMut(usize)) -> io::Result<u64> {
        let mut state = AT_LINE_START;
        let mut total = 0u64;
        loop {
            if self.position == self.limit && !self.fill()? {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Connection closed"));
            }
            let start = self.position;
            while self.position < self.limit {
                let byte = self.buffer[self.position];
                self.position += 1;
                state = match state {
                    AFTER_CR => match byte {
                        b'\n' => AT_LINE_START,
                        b'\r' => AFTER_CR,
                        _ => IN_LINE,
                    },
                    AT_LINE_START => match byte {
                        b'.' => AFTER_DOT,
                        b'\r' => AFTER_CR,
                        _ => IN_LINE,
                    },
                    AFTER_DOT => match byte {
                        b'\r' => AFTER_DOT_CR,
                        _ => IN_LINE,
                    },
                    AFTER_DOT_CR => match byte {
                        b'\n' => DONE,
                        b'\r' => AFTER_CR,
                        _ => IN_LINE,
                    },
                    _ => match byte {
                        b'\r' => AFTER_CR,
                        _ => IN_LINE,
                    },
                };
                if state == DONE {
                    break;
                }
            }
            let read = self.position - start;
            total += read as u64;
            on_bytes(read);
            if state == DONE {
                return Ok(total);
            }
        }
    }

    pub fn shutdown(&self) {
        let _ = self.stream.socket().shutdown(std::net::Shutdown::Both);
    }

    /// Another handle to the connection's socket, so another thread can close it while this
    /// session is blocked reading (the tuner's `NntpSession.close()` from the run's thread).
    pub fn socket_handle(&self) -> io::Result<TcpStream> {
        self.stream.socket().try_clone()
    }
}

/// `OpenResult`: `session` is open and signed in only on success.
pub struct OpenResult {
    pub result: UsenetProviderTestResult,
    pub session: Option<NntpSession>,
}

impl OpenResult {
    fn failed(result: UsenetProviderTestResult) -> Self {
        Self {
            result,
            session: None,
        }
    }
}

/// `allowed`: the engine's dial policy — no unspecified, multicast or link-local address, and no
/// private one unless allowed.
pub fn allowed(address: IpAddr, allow_private: bool) -> bool {
    if address.is_unspecified() || address.is_multicast() {
        return false;
    }
    let private = match address {
        IpAddr::V4(v4) => {
            if v4.is_link_local() {
                return false;
            }
            let o = v4.octets();
            v4.is_loopback() || v4.is_private() || (o[0] == 100 && (o[1] & 0xC0) == 0x40)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            if (s[0] & 0xFFC0) == 0xFE80 {
                return false;
            }
            // `isSiteLocalAddress` (fec0::/10) and unique local addresses (fc00::/7).
            v6.is_loopback() || (s[0] & 0xFFC0) == 0xFEC0 || (s[0] & 0xFE00) == 0xFC00
        }
    };
    allow_private || !private
}

/// Name resolution, which tests replace.
pub type Resolver = Arc<dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

/// `NntpProviderTester`.
#[derive(Clone)]
pub struct NntpProviderTester {
    resolve: Resolver,
}

impl Default for NntpProviderTester {
    fn default() -> Self {
        Self {
            resolve: Arc::new(|host, port| (host, port).to_socket_addrs().map(Iterator::collect)),
        }
    }
}

impl NntpProviderTester {
    pub fn with_resolver(resolve: Resolver) -> Self {
        Self { resolve }
    }

    /// `test`: blocking; run it off the async runtime.
    pub fn test(&self, provider: &UsenetProvider, allow_private_network: bool) -> UsenetProviderTestResult {
        let opened = self.open(provider, allow_private_network, None);
        if let Some(mut session) = opened.session {
            let _ = session.command("QUIT");
            session.shutdown();
        }
        opened.result
    }

    /// `open`: a signed-in connection or why there is none; the same dial, TLS and sign-in steps
    /// as [`Self::test`].
    pub fn open(
        &self,
        provider: &UsenetProvider,
        allow_private_network: bool,
        addresses: Option<Vec<SocketAddr>>,
    ) -> OpenResult {
        self.open_with(provider, allow_private_network, addresses, &|_| Ok(()))
    }

    /// [`Self::open`], handing each connected socket to `on_socket` before the greeting is read
    /// (upstream's `newSocket` parameter): the tuner keeps it to close a sign-in that is stopped
    /// mid-way. An error from `on_socket` closes the socket, and the result is `Unreachable`, as
    /// upstream's `newSocket` throwing is.
    pub fn open_with(
        &self,
        provider: &UsenetProvider,
        allow_private_network: bool,
        addresses: Option<Vec<SocketAddr>>,
        on_socket: &dyn Fn(&TcpStream) -> io::Result<()>,
    ) -> OpenResult {
        let usable = match addresses {
            Some(addresses) => addresses,
            None => match self.resolve_usable(provider, allow_private_network) {
                Ok(found) => found,
                Err(failure) => return OpenResult::failed(failure),
            },
        };
        let Some(socket) = connect(&usable) else {
            return OpenResult::failed(UsenetProviderTestResult::Unreachable);
        };
        if on_socket(&socket).is_err() {
            let _ = socket.shutdown(std::net::Shutdown::Both);
            return OpenResult::failed(UsenetProviderTestResult::Unreachable);
        }
        let _ = socket.set_read_timeout(Some(TIMEOUT));
        let _ = socket.set_write_timeout(Some(TIMEOUT));
        let stream = if provider.tls {
            match secure(socket, &provider.host) {
                Ok(stream) => stream,
                Err(failure) => return OpenResult::failed(failure),
            }
        } else {
            NntpStream::Plain(socket)
        };
        let mut session = NntpSession::new(stream);
        match sign_in(&mut session, provider) {
            Ok(UsenetProviderTestResult::Success) => OpenResult {
                result: UsenetProviderTestResult::Success,
                session: Some(session),
            },
            Ok(result) => {
                session.shutdown();
                OpenResult::failed(result)
            }
            Err(error) => {
                session.shutdown();
                OpenResult::failed(if is_tls_error(&error) {
                    UsenetProviderTestResult::Tls
                } else {
                    UsenetProviderTestResult::Unreachable
                })
            }
        }
    }

    /// `resolveUsable`: the provider's addresses this computer may dial, or why there are none.
    pub fn resolve_usable(
        &self,
        provider: &UsenetProvider,
        allow_private_network: bool,
    ) -> Result<Vec<SocketAddr>, UsenetProviderTestResult> {
        let host = provider
            .host
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .unwrap_or(&provider.host);
        let port = u16::try_from(provider.port).map_err(|_| UsenetProviderTestResult::Unreachable)?;
        let addresses = (self.resolve)(host, port).map_err(|_| UsenetProviderTestResult::Unreachable)?;
        // Mirror the engine's dial policy, or a test could pass where playback is refused.
        let usable: Vec<SocketAddr> = addresses
            .into_iter()
            .filter(|address| allowed(address.ip(), allow_private_network))
            .collect();
        if usable.is_empty() {
            Err(UsenetProviderTestResult::PrivateNetwork)
        } else {
            Ok(usable)
        }
    }
}

/// Tries each address in turn within one time budget, like the engine's dialer.
fn connect(addresses: &[SocketAddr]) -> Option<TcpStream> {
    let deadline = Instant::now() + TIMEOUT;
    for (index, address) in addresses.iter().enumerate() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        // Share what is left, so a silent address leaves time for the next ones.
        let share = left / (addresses.len() - index) as u32;
        let timeout = share.max(left.min(MIN_ATTEMPT));
        if let Ok(socket) = TcpStream::connect_timeout(address, timeout) {
            return Some(socket);
        }
    }
    None
}

fn is_tls_error(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<rustls::Error>())
        || error.kind() == io::ErrorKind::InvalidData
}

/// TLS with the system's trust roots and the host name checked, as playback connects.
fn secure(mut socket: TcpStream, host: &str) -> Result<NntpStream, UsenetProviderTestResult> {
    use rustls_platform_verifier::ConfigVerifierExt;
    let config = rustls::ClientConfig::with_platform_verifier().map_err(|_| UsenetProviderTestResult::Tls)?;
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    let name = rustls::pki_types::ServerName::try_from(bare.to_owned())
        .map_err(|_| UsenetProviderTestResult::Tls)?;
    let mut connection =
        rustls::ClientConnection::new(Arc::new(config), name).map_err(|_| UsenetProviderTestResult::Tls)?;
    while connection.is_handshaking() {
        if let Err(error) = connection.complete_io(&mut socket) {
            return Err(if is_tls_error(&error) {
                UsenetProviderTestResult::Tls
            } else {
                UsenetProviderTestResult::Unreachable
            });
        }
    }
    Ok(NntpStream::Tls(Box::new(rustls::StreamOwned::new(
        connection, socket,
    ))))
}

/// The greeting and sign-in.
fn sign_in(session: &mut NntpSession, provider: &UsenetProvider) -> io::Result<UsenetProviderTestResult> {
    fn code(session: &mut NntpSession) -> io::Result<i32> {
        session
            .read_line()?
            .and_then(|line| line.get(..3).and_then(|code| code.parse().ok()))
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "Connection closed"))
    }
    // 400 and 502 greetings mean the service is unavailable, often too many connections.
    if !(200..=201).contains(&code(session)?) {
        return Ok(UsenetProviderTestResult::Refused);
    }
    if !provider.username.is_empty() || !provider.password.is_empty() {
        session.command(&format!("AUTHINFO USER {}", provider.username))?;
        let mut reply = code(session)?;
        if reply == 381 {
            session.command(&format!("AUTHINFO PASS {}", provider.password))?;
            reply = code(session)?;
        }
        match reply {
            281 => {}
            // Some providers report too many connections (or a spent block) as 502.
            502 => return Ok(UsenetProviderTestResult::Refused),
            _ => return Ok(UsenetProviderTestResult::Auth),
        }
    }
    Ok(UsenetProviderTestResult::Success)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// A fake NNTP server on loopback: `greeting`, then AUTHINFO answered with `pass_reply`.
    fn fake_server(greeting: &'static str, pass_reply: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let _ = writer.write_all(format!("{greeting}\r\n").as_bytes());
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 {
                        let reply = if line.starts_with("AUTHINFO USER") {
                            "381 PASS required"
                        } else if line.starts_with("AUTHINFO PASS") {
                            pass_reply
                        } else {
                            "205 bye"
                        };
                        let _ = writer.write_all(format!("{reply}\r\n").as_bytes());
                        line.clear();
                    }
                });
            }
        });
        port
    }

    fn provider(port: u16) -> UsenetProvider {
        UsenetProvider {
            name: "Fake".into(),
            host: "127.0.0.1".into(),
            port: i32::from(port),
            tls: false,
            username: "user".into(),
            password: "pass".into(),
            ..Default::default()
        }
    }

    // `NntpProviderTesterTest`.
    #[test]
    fn signs_in_like_playback() {
        let tester = NntpProviderTester::default();
        let ok = fake_server("200 welcome", "281 ok");
        assert_eq!(
            tester.test(&provider(ok), true),
            UsenetProviderTestResult::Success
        );
        let denied = fake_server("200 welcome", "481 no");
        assert_eq!(
            tester.test(&provider(denied), true),
            UsenetProviderTestResult::Auth
        );
        let busy = fake_server("502 too many connections", "281 ok");
        assert_eq!(
            tester.test(&provider(busy), true),
            UsenetProviderTestResult::Refused
        );
        let blocked = fake_server("200 welcome", "502 block spent");
        assert_eq!(
            tester.test(&provider(blocked), true),
            UsenetProviderTestResult::Refused
        );
        // TLS against a plain server fails the handshake.
        let plain = fake_server("200 welcome", "281 ok");
        let tls = UsenetProvider {
            tls: true,
            host: "localhost".into(),
            ..provider(plain)
        };
        assert_eq!(tester.test(&tls, true), UsenetProviderTestResult::Tls);
    }

    #[test]
    fn private_addresses_follow_the_engines_dial_policy() {
        let tester = NntpProviderTester::default();
        let ok = fake_server("200 welcome", "281 ok");
        assert_eq!(
            tester.test(&provider(ok), false),
            UsenetProviderTestResult::PrivateNetwork
        );
        assert!(!allowed("169.254.1.1".parse().unwrap(), true));
        assert!(!allowed("0.0.0.0".parse().unwrap(), true));
        assert!(!allowed("100.64.0.1".parse().unwrap(), false));
        assert!(allowed("100.128.0.1".parse().unwrap(), false));
        assert!(!allowed("fd00::1".parse().unwrap(), false));
        assert!(!allowed("fe80::1".parse().unwrap(), true));
        assert!(allowed("8.8.8.8".parse().unwrap(), false));
        // Nothing listens on a closed port.
        let closed = UsenetProvider {
            port: 9,
            ..provider(ok)
        };
        assert_eq!(tester.test(&closed, true), UsenetProviderTestResult::Unreachable);
    }

    #[test]
    fn bodies_end_at_the_dot_line_and_keep_the_next_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.write_all(b"222 body\r\nline\r\n..dotted\r\n.\r\n223 next\r\n");
        });
        let socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut session = NntpSession::new(NntpStream::Plain(socket));
        assert_eq!(session.read_line().unwrap().as_deref(), Some("222 body"));
        let mut seen = 0;
        let size = session.skip_body(&mut |read| seen += read).unwrap();
        // "line\r\n..dotted\r\n.\r\n": the terminator included, the next reply not.
        assert_eq!(size, 19);
        assert_eq!(seen, 19);
        assert_eq!(session.read_line().unwrap().as_deref(), Some("223 next"));
    }
}
