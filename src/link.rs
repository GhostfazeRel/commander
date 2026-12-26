//! The encrypted connection between a Commander and another computer: a commander-server, or a Commander that shares its servers.
//!
//! TLS 1.3 with a certificate that each computer makes for itself. The code that people paste holds the certificate's
//! fingerprint, so nobody in between can pretend to be that computer. Over it go pieces of JSON, each after its length.
//! The first one says who is calling: with a code, which is traded for a key once, or with that key.

use crate::access::{WRONG_WAIT, remote_call};
use crate::server::*;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs as crypto};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::version::TLS13;
use rustls::{CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, ServerConfig, ServerConnection, SignatureScheme, StreamOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fmt, fs, thread};

/// The usual port for other computers. Arma's own ports are UDP; this is TCP.
pub const PORT: u16 = 8792;
/// Raise this when an older program would misunderstand a newer one. The first message must stay readable for all of them.
const PROTOCOL: u64 = 1;
const CODE: &str = "CMDR-";

/// Time for the encryption and the first message together.
const HELLO_TIME: Duration = Duration::from_secs(15);
/// A connection without a request ends after this. The other side gives it up earlier, see `KEEP`.
const IDLE: Duration = Duration::from_secs(120);
const KEEP: Duration = Duration::from_secs(40);
/// The largest messages: the first one, a request (a mod list, or a piece of a save), and an answer.
const HELLO_SIZE: usize = 4 << 10;
const REQUEST_SIZE: usize = 2 << 20;
const HELPER_REQUEST_SIZE: usize = 256 << 10;
const ANSWER_SIZE: usize = 8 << 20;
/// Connections that didn't say who they are yet, from one address and from everywhere.
const WAITING_EACH: usize = 8;
const WAITING_ALL: usize = 48;
/// How long an address that had a right key keeps its place when strangers fill all others.
const GOOD_TIME: Duration = Duration::from_secs(7 * 24 * 3600);
/// Connections of one key at the same time.
const EACH_KEY: usize = 16;
/// Wrong keys and codes from one address before it is ignored for a while.
const WRONG_MOST: u32 = 20;
const WRONG_TIME: Duration = Duration::from_secs(600);

// ---------- who this computer is ----------

/// This computer's certificate and its private key. Made once and kept.
pub struct Identity {
    cert: Vec<u8>,
    key: Vec<u8>,
    pub print: [u8; 32],
}

/// Two threads must not make two different ones.
static MAKING: Mutex<()> = Mutex::new(());

impl Identity {
    pub fn load(dir: &Path) -> Res<Identity> {
        let one = MAKING.lock().unwrap();
        let file = dir.join("identity.json");
        let broken = || (500, format!("{} is damaged. Without it, computers that know this one can't connect.", file.display()));
        let (cert, key) = match fs::read_to_string(&file) {
            Ok(saved) => {
                let v: Value = serde_json::from_str(&saved).map_err(|_| broken())?;
                let part = |name: &str| BASE64.decode(text(&v, name)).ok().filter(|b| !b.is_empty()).ok_or_else(broken);
                (part("cert")?, part("key")?)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let made = rcgen::generate_simple_self_signed(vec!["commander".into()]).map_err(|e| (500, format!("Can't make a certificate: {e}")))?;
                let (cert, key) = (made.cert.der().to_vec(), made.signing_key.serialize_der());
                let saved = json!({"cert": BASE64.encode(&cert), "key": BASE64.encode(&key)}).to_string();
                // `commander-server code` can run at the same moment. A link never replaces a file, so the first one wins.
                let own = dir.join(format!("identity-{}.json", std::process::id()));
                let linked = fs::create_dir_all(dir).and_then(|_| write_private(&own, &saved)).and_then(|_| fs::hard_link(&own, &file));
                let _ = fs::remove_file(&own);
                match linked {
                    Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(fail("Can't save this computer's certificate")(e)),
                    Err(_) => {
                        drop(one);
                        return Identity::load(dir);
                    }
                    Ok(()) => (cert, key),
                }
            }
            Err(e) => return Err(fail("Can't read this computer's certificate")(e)),
        };
        let print = Sha256::digest(&cert).into();
        Ok(Identity { cert, key, print })
    }
}

/// What people copy and paste: where a computer is, how to recognise it, and a secret that works once.
pub struct Code {
    pub secret: [u8; 16],
    pub print: [u8; 32],
    pub host: String,
    pub port: u16,
}

impl Code {
    pub fn secret(&self) -> String {
        BASE64.encode(self.secret)
    }

    pub fn parse(typed: &str) -> Option<Code> {
        // A terminal may have broken it into lines.
        let typed: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
        let raw = BASE64.decode(typed.strip_prefix(CODE)?).ok()?;
        let (secret, rest) = raw.split_first_chunk::<16>()?;
        let (print, rest) = rest.split_first_chunk::<32>()?;
        let (port, host) = rest.split_first_chunk::<2>()?;
        let host = String::from_utf8(host.to_vec()).ok().filter(|h| valid_host(h))?;
        Some(Code { secret: *secret, print: *print, port: u16::from_be_bytes(*port), host })
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let raw = [&self.secret[..], &self.print, &self.port.to_be_bytes(), self.host.as_bytes()].concat();
        write!(f, "{CODE}{}", BASE64.encode(raw))
    }
}

/// An IP address or a name like "arma.example.com".
pub fn valid_host(host: &str) -> bool {
    let name = |h: &str| h.len() <= 253 && !h.starts_with(['-', '.']) && h.chars().all(|c| c.is_ascii_alphanumeric() || "-.".contains(c));
    !host.is_empty() && (host.parse::<IpAddr>().is_ok() || name(host))
}

// ---------- messages ----------

/// A connection where everything must be done by a certain time, however slowly the other side sends.
struct Timed {
    tcp: TcpStream,
    end: Instant,
}

impl Timed {
    fn left(&self) -> io::Result<Option<Duration>> {
        match self.end.saturating_duration_since(Instant::now()) {
            Duration::ZERO => Err(io::ErrorKind::TimedOut.into()),
            left => Ok(Some(left)),
        }
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(self.left()?)?;
        self.tcp.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(self.left()?)?;
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

fn send(to: &mut impl Write, message: &Value) -> io::Result<()> {
    let message = message.to_string();
    let length = u32::try_from(message.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    to.write_all(&[&length.to_be_bytes(), message.as_bytes()].concat())?;
    to.flush()
}

fn receive(from: &mut impl Read, most: usize) -> io::Result<Value> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > most {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut message = vec![]; // grows with what really arrives
    from.take(length as u64).read_to_end(&mut message)?;
    if message.len() < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_slice(&message)?)
}

// ---------- listening ----------

/// Other computers can connect until this is dropped.
pub struct Listening {
    pub port: u16,
    stop: Arc<AtomicBool>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the thread that waits for the next connection, and give it a moment to free the port.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_secs(1));
        thread::sleep(Duration::from_millis(50));
    }
}

/// Who is connected or tried to, to keep limits.
#[derive(Default)]
struct Door {
    /// Connections that didn't say who they are yet, the oldest first.
    waiting: Vec<(u64, IpAddr, Option<TcpStream>)>,
    last: u64,
    good: HashMap<IpAddr, Instant>,
    keys: HashMap<String, usize>,
    wrong: HashMap<IpAddr, (u32, Instant)>,
}

/// One address, or one IPv6 network, because a single customer gets a whole one.
fn caller(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => IpAddr::V6(Ipv6Addr::from(u128::from(ip) >> 64 << 64)),
        v4 => v4,
    }
}

impl Door {
    /// Let a new connection in, if it may, and give its number. When strangers fill the room, the one who waits longest
    /// has to go, so that they can't keep others out by saying nothing.
    fn enter(&mut self, ip: IpAddr, tcp: Option<TcpStream>) -> Option<u64> {
        self.wrong.retain(|_, (_, last)| last.elapsed() < WRONG_TIME);
        self.good.retain(|_, last| last.elapsed() < GOOD_TIME);
        if self.waiting.iter().filter(|w| w.1 == ip).count() >= WAITING_EACH || self.wrong.get(&ip).is_some_and(|w| w.0 >= WRONG_MOST) {
            return None;
        }
        if !self.good.contains_key(&ip) {
            let strangers: Vec<u64> = self.waiting.iter().filter(|w| !self.good.contains_key(&w.1)).map(|w| w.0).collect();
            if strangers.len() >= WAITING_ALL {
                self.known(strangers[0]);
            }
        }
        self.last += 1;
        self.waiting.push((self.last, ip, tcp));
        Some(self.last)
    }

    /// Someone doesn't wait any more. A connection that is still in here gets cut off when it is sent away.
    fn known(&mut self, number: u64) {
        if let Some(i) = self.waiting.iter().position(|w| w.0 == number)
            && let (_, _, Some(tcp)) = self.waiting.remove(i)
        {
            let _ = tcp.shutdown(std::net::Shutdown::Both);
        }
    }

    /// This one had a right key, so it stays.
    fn welcome(&mut self, number: u64, ip: IpAddr) {
        self.waiting.retain(|w| w.0 != number);
        self.good.insert(ip, Instant::now());
    }

    fn wrong(&mut self, ip: IpAddr) {
        let w = self.wrong.entry(ip).or_insert((0, Instant::now()));
        *w = (w.0 + 1, Instant::now());
    }
}

fn less<K: std::hash::Hash + Eq>(counts: &mut HashMap<K, usize>, key: &K) {
    if let Some(n) = counts.get_mut(key) {
        *n -= 1;
        if *n == 0 {
            counts.remove(key);
        }
    }
}

pub fn listen(app: &Arc<App>, port: u16) -> Res<Listening> {
    let identity = Identity::load(app.access.dir())?;
    let trouble = |e: rustls::Error| (500, format!("Can't use this computer's certificate: {e}"));
    let config = ServerConfig::builder_with_provider(Arc::new(crypto::default_provider()))
        .with_protocol_versions(&[&TLS13])
        .map_err(trouble)?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(identity.cert)], PrivatePkcs8KeyDer::from(identity.key).into())
        .map_err(trouble)?;
    // On Linux this takes IPv4 too. Windows keeps them apart, and so do systems without IPv6.
    let six = if cfg!(unix) { TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)) } else { Err(io::ErrorKind::Unsupported.into()) };
    let listener = six.or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))).map_err(|e| (500, format!("Can't use port {port}: {e}")))?;
    let port = listener.local_addr().map_or(port, |a| a.port());
    let (stop, config, door) = (Arc::new(AtomicBool::new(false)), Arc::new(config), Arc::new(Mutex::new(Door::default())));
    let (app, stopped) = (app.clone(), stop.clone());
    thread::spawn(move || {
        for tcp in listener.incoming() {
            if stopped.load(Ordering::SeqCst) {
                return;
            }
            let Ok(tcp) = tcp else {
                thread::sleep(Duration::from_millis(50)); // out of file handles, most likely
                continue;
            };
            let Ok(ip) = tcp.peer_addr().map(|a| caller(a.ip())) else { continue };
            let Some(number) = door.lock().unwrap().enter(ip, tcp.try_clone().ok()) else { continue };
            let (app, config, inside, stopped) = (app.clone(), config.clone(), door.clone(), stopped.clone());
            let begun = thread::Builder::new().spawn(move || {
                let mut visit = Visit { door: &inside, ip, number, key: None };
                let _ = answer(&app, config, tcp, &stopped, &mut visit);
            });
            if begun.is_err() {
                door.lock().unwrap().known(number);
            }
        }
    });
    Ok(Listening { port, stop })
}

/// One connection's place in the counts. It gives it back however the connection ends.
struct Visit<'a> {
    door: &'a Mutex<Door>,
    ip: IpAddr,
    number: u64,
    key: Option<String>,
}

impl Drop for Visit<'_> {
    fn drop(&mut self) {
        let mut door = self.door.lock().unwrap_or_else(|e| e.into_inner());
        door.known(self.number);
        if let Some(key) = &self.key {
            less(&mut door.keys, key);
        }
    }
}

/// Everything one connection asks for, until it ends.
fn answer(app: &Arc<App>, config: Arc<ServerConfig>, tcp: TcpStream, stopped: &AtomicBool, visit: &mut Visit) -> io::Result<()> {
    let _ = tcp.set_nodelay(true);
    let tls = ServerConnection::new(config).map_err(io::Error::other)?;
    let mut s = StreamOwned::new(tls, Timed { tcp, end: Instant::now() + HELLO_TIME });
    let hello = receive(&mut s, HELLO_SIZE)?;
    let mut welcome = json!({"protocol": PROTOCOL, "version": VERSION, "program": app.program});
    let key = if let Some(code) = hello["code"].as_str() {
        app.access.use_code(code, text(&hello, "name"), app.program != "commander").map(|(key, _)| {
            (welcome["key"], welcome["name"]) = (json!(key), json!(computer_name()));
            key
        })
    } else {
        let key = text(&hello, "key").to_string();
        app.access.who(&key).map(|_| key).ok_or((403, "This computer doesn't know you any more. Ask its owner for a new code.".to_string()))
    };
    let key = match key {
        Ok(key) => key,
        Err((code, e)) => {
            if code == 403 {
                visit.door.lock().unwrap().wrong(visit.ip);
                thread::sleep(WRONG_WAIT);
            }
            s.sock.end = Instant::now() + HELLO_TIME;
            return send(&mut s, &json!({"error": [code, e]}));
        }
    };
    let who = app.access.who(&key).unwrap_or_default();
    let id = text(&who, "id").to_string();
    let most = if who["owner"] == true { REQUEST_SIZE } else { HELPER_REQUEST_SIZE };
    {
        let mut door = visit.door.lock().unwrap();
        door.welcome(visit.number, visit.ip);
        let count = door.keys.entry(id.clone()).or_default();
        *count += 1;
        visit.key = Some(id);
        if *count > EACH_KEY {
            return Ok(());
        }
    }
    s.sock.end = Instant::now() + HELLO_TIME;
    send(&mut s, &welcome)?;
    // The other side sees the number in our welcome and says who has to update. Updating us must work even then.
    let other = hello["protocol"] != PROTOCOL;
    loop {
        s.sock.end = Instant::now() + IDLE;
        let request = receive(&mut s, most)?;
        if stopped.load(Ordering::SeqCst) {
            return Ok(());
        }
        let answer = match app.access.who(&key) {
            Some(_) if other && request["path"] != "update" => return Ok(()),
            Some(who) => remote_call(app, &who, &request),
            None => Err((403, "The owner removed you.".into())),
        };
        let gone = app.access.who(&key).is_none();
        let answer = match answer {
            Ok(v) => json!({"ok": v}),
            Err((code, e)) => json!({"error": [code, e], "gone": gone}),
        };
        s.sock.end = Instant::now() + IDLE;
        send(&mut s, &answer)?;
        if gone {
            return Ok(());
        }
    }
}

// ---------- connecting ----------

/// Accepts exactly the one certificate from the code, and no other, whoever signed it.
#[derive(Debug)]
struct Pinned {
    print: [u8; 32],
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, cert: &CertificateDer, _: &[CertificateDer], _: &ServerName, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        match <[u8; 32]>::from(Sha256::digest(cert)) == self.print {
            true => Ok(ServerCertVerified::assertion()),
            false => Err(CertificateError::ApplicationVerificationFailure.into()),
        }
    }

    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("only TLS 1.3 is used".into()))
    }

    /// The certificate is public, so the other side also has to prove that it has the key.
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer, signed: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, signed, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

type Stream = StreamOwned<ClientConnection, Timed>;

/// The program there is too old for ours, or ours for it.
const THEY_ARE_OLD: u16 = 426;
const WE_ARE_OLD: u16 = 505;

/// `old_too` accepts a computer with an older program, which can only be told to update.
fn connect(host: &str, port: u16, print: [u8; 32], hello: Value, old_too: bool) -> Res<(Stream, Value)> {
    let place = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let addresses: Vec<_> = (host, port).to_socket_addrs().map_err(|_| (502, format!("Can't find the address {host}. Check your internet connection and the address.")))?.collect();
    let mut tcp = Err(io::ErrorKind::AddrNotAvailable.into());
    for a in addresses.iter().take(4) {
        tcp = TcpStream::connect_timeout(a, Duration::from_secs(8 / addresses.len().min(4) as u64));
        if tcp.is_ok() {
            break;
        }
    }
    let tcp = tcp.map_err(|e| {
        (502, match e.kind() {
            io::ErrorKind::ConnectionRefused => format!("{place} is there, but nothing answers. Either Commander isn't running or sharing there, or the port isn't forwarded to that computer."),
            _ => format!("Can't reach {place}. Is that computer on, and is TCP port {port} open in its router and firewall? Its address may also have changed."),
        })
    })?;
    let _ = tcp.set_nodelay(true);
    let provider = Arc::new(crypto::default_provider());
    let trouble = |e: rustls::Error| (500, format!("Can't encrypt the connection: {e}"));
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&TLS13])
        .map_err(trouble)?
        .dangerous() // rustls calls every own check that; ours is stricter than the usual one
        .with_custom_certificate_verifier(Arc::new(Pinned { print, provider }))
        .with_no_client_auth();
    config.enable_sni = false;
    let name = ServerName::try_from("commander").expect("a valid name");
    let tls = ClientConnection::new(Arc::new(config), name).map_err(trouble)?;
    let mut s = StreamOwned::new(tls, Timed { tcp, end: Instant::now() + HELLO_TIME });
    let welcome = send(&mut s, &hello).and_then(|_| receive(&mut s, HELLO_SIZE)).map_err(|e| {
        let wrong = e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()).is_some_and(|e| matches!(e, rustls::Error::InvalidCertificate(_)));
        match wrong {
            true => (495, format!("{place} is not the computer that your code is for, so nothing was sent to it. If Commander was installed again there, ask for a new code.")),
            false => (502, format!("{place} ended the connection. Try again in a few minutes.")),
        }
    })?;
    refused(&welcome)?;
    match welcome["protocol"].as_u64() {
        Some(PROTOCOL) => Ok((s, welcome)),
        Some(newer) if newer > PROTOCOL => Err((WE_ARE_OLD, "Your Commander is too old for that computer. Update it, then it works again.".into())),
        _ if old_too => Ok((s, welcome)),
        _ => Err((THEY_ARE_OLD, "The program on that computer is too old for your Commander. Its owner has to update it.".into())),
    }
}

fn refused(answer: &Value) -> Res<()> {
    match answer["error"].as_array() {
        Some(e) => Err((e.first().and_then(Value::as_u64).and_then(|c| u16::try_from(c).ok()).unwrap_or(500), e.get(1).and_then(Value::as_str).unwrap_or("Something went wrong there.").chars().take(500).collect())),
        None => Ok(()),
    }
}

/// Another computer whose servers we may control, as the owner or as a helper.
pub struct Machine {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    print: [u8; 32],
    /// The secret that lets us in.
    key: String,
    idle: Mutex<Vec<(Stream, Instant)>>,
    pub seen: Mutex<Seen>,
}

/// What we know about it.
#[derive(Default)]
pub struct Seen {
    /// The last answer to "servers".
    pub last: Value,
    /// Why it can't be used right now, and since when we know.
    pub trouble: Option<(Instant, String)>,
    /// It doesn't know our key any more. Asking again would only look like an attack.
    pub refused: bool,
    /// Its program is too old, so its owner has to update it.
    pub old: bool,
    asking: bool,
}

impl Machine {
    /// Trade a code for a key.
    pub fn pair(code: &Code) -> Res<Machine> {
        let hello = json!({"protocol": PROTOCOL, "version": VERSION, "code": code.secret(), "name": computer_name()});
        let (s, welcome) = connect(&code.host, code.port, code.print, hello, false)?;
        let key = text(&welcome, "key").to_string();
        if key.is_empty() {
            return Err((502, "That computer didn't give this one a key. Ask for a new code.".into()));
        }
        let name: String = text(&welcome, "name").chars().filter(|c| !c.is_control()).take(60).collect();
        // From the fingerprint, so the same computer is never in the list twice.
        let id = code.print[..8].iter().map(|b| format!("{b:02x}")).collect();
        let name = if name.trim().is_empty() { code.host.clone() } else { name };
        let idle = Mutex::new(vec![(s, Instant::now())]);
        Ok(Machine { id, name, host: code.host.clone(), port: code.port, print: code.print, key, idle, seen: Mutex::default() })
    }

    pub fn load(v: &Value) -> Option<Machine> {
        let print = BASE64.decode(text(v, "print")).ok()?.try_into().ok()?;
        let (host, port) = (text(v, "host").to_string(), u16::try_from(v["port"].as_u64()?).ok()?);
        let id = text(v, "id").to_string();
        (valid_host(&host) && !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())).then(|| Machine {
            id, name: text(v, "name").into(), host, port, print, key: text(v, "key").into(), idle: Mutex::default(), seen: Mutex::default(),
        })
    }

    pub fn save(&self) -> Value {
        json!({"id": self.id, "name": self.name, "host": self.host, "port": self.port, "print": BASE64.encode(self.print), "key": self.key})
    }

    /// Ask that computer, and give its answer or its refusal.
    pub fn ask(&self, request: &Value) -> Res<Value> {
        let change = !request["body"].is_null();
        {
            let seen = self.seen.lock().unwrap();
            // Not every look should wait for a computer that just didn't answer.
            if let Some((when, why)) = &seen.trouble
                && request["path"] != "update"
                && (seen.refused || !change && when.elapsed() < Duration::from_secs(8))
            {
                return Err((502, why.clone()));
            }
        }
        let answer = self.exchange(request, change);
        let mut seen = self.seen.lock().unwrap();
        match &answer {
            Ok(v) if v["gone"] == true => {
                seen.refused = true;
                seen.trouble = Some((Instant::now(), "The owner removed you from that computer.".into()));
            }
            Ok(_) => seen.trouble = None,
            Err((code, e)) => {
                seen.old = *code == THEY_ARE_OLD;
                seen.refused |= *code == 403;
                seen.trouble = Some((Instant::now(), e.clone()));
            }
        }
        drop(seen);
        let mut answer = answer?;
        refused(&answer)?;
        Ok(answer.get_mut("ok").map(Value::take).unwrap_or_default()) // the other computer may answer anything
    }

    fn exchange(&self, request: &Value, change: bool) -> Res<Value> {
        // Looks that repeat every few seconds must not hang long. Others may take a while: a restart waits for the server to stop.
        let often = ["servers", "state", "stats", "log", "job"].contains(&text(request, "path"));
        let time = Duration::from_secs(if often && !change { 20 } else { 150 });
        let talk = |s: &mut Stream| {
            s.sock.end = Instant::now() + time;
            send(s, request)?;
            receive(s, ANSWER_SIZE)
        };
        // An old connection may be dead, which only shows when it is used. That is harmless for a look, but a change must not be sent twice.
        while !change {
            let Some((mut s, when)) = self.idle.lock().unwrap().pop() else { break };
            if when.elapsed() < KEEP
                && let Ok(answer) = talk(&mut s)
            {
                self.keep(s);
                return Ok(answer);
            }
        }
        let (mut s, _) = connect(&self.host, self.port, self.print, json!({"protocol": PROTOCOL, "version": VERSION, "key": self.key}), request["path"] == "update")?;
        let answer = talk(&mut s).map_err(|_| match change {
            true => (504, "The connection was lost before the answer came. Check whether it worked before you try again.".to_string()),
            false => (502, format!("The connection to {} was lost.", self.name)),
        })?;
        self.keep(s);
        Ok(answer)
    }

    fn keep(&self, s: Stream) {
        let mut idle = self.idle.lock().unwrap();
        idle.retain(|(_, when)| when.elapsed() < KEEP);
        if idle.len() < 4 {
            idle.push((s, Instant::now()));
        }
    }

    /// Get its servers again in the background, unless that is going on already.
    pub fn refresh(self: &Arc<Self>) {
        if std::mem::replace(&mut self.seen.lock().unwrap().asking, true) {
            return;
        }
        let me = self.clone();
        thread::spawn(move || {
            let answer = me.ask(&json!({"path": "servers"}));
            let mut seen = me.seen.lock().unwrap();
            seen.asking = false;
            if let Ok(v) = answer {
                seen.last = v;
            }
        });
    }

    /// Whether it ever answered or failed since Commander started.
    pub fn known(&self) -> bool {
        let seen = self.seen.lock().unwrap();
        !seen.last.is_null() || seen.trouble.is_some()
    }

    /// Forget that it failed, to try again right now.
    pub fn retry(&self) {
        let mut seen = self.seen.lock().unwrap();
        (seen.trouble, seen.refused, seen.old) = (None, false, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(e: Res<impl Sized>) -> (u16, String) {
        e.err().expect("it should have failed")
    }

    #[test]
    fn codes_survive_copying() {
        let code = Code { secret: [7; 16], print: [9; 32], host: "arma.example.com".into(), port: 8792 };
        let typed = code.to_string();
        let back = Code::parse(&format!("  {}\n{} ", &typed[..40], &typed[40..])).unwrap();
        assert_eq!((back.secret, back.print, back.host.as_str(), back.port), (code.secret, code.print, "arma.example.com", 8792));
        for wrong in ["", "CMDR-", "CMDR-????", &typed[..50], &typed[5..], "hello"] {
            assert!(Code::parse(wrong).is_none(), "{wrong}");
        }
        assert!(["1.2.3.4", "2001:db8::1", "my-pc.example.com"].iter().all(|h| valid_host(h)));
        assert!(!["", "a b", "-x", "a/b", "a:b", "a@b", "x\n"].iter().any(|h| valid_host(h)));
    }

    /// A computer that listens, with two servers.
    fn computer(name: &str, program: &'static str) -> (Arc<App>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("commander-link-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for one in ["one", "two"] {
            fs::create_dir_all(dir.join(one)).unwrap();
            let mods = json!([{"modId": "A", "name": "Mod A", "version": "1.0"}, {"modId": "B", "name": "Mod B", "version": "1.0"}]);
            fs::write(dir.join(one).join("config.json"), json!({"game": {"name": one, "passwordAdmin": "hunter22", "mods": mods}}).to_string()).unwrap();
            fs::write(dir.join(one).join(if cfg!(windows) { "ArmaReforgerServer.exe" } else { "ArmaReforgerServer" }), "").unwrap();
        }
        let mut app = App::load(0, dir.join("settings/servers.json"), &[dir.join("one"), dir.join("two")]);
        app.program = program;
        let app = Arc::new(app);
        *app.access.open.lock().unwrap() = Some(listen(&app, 0).unwrap());
        (app, dir)
    }

    fn port(app: &App) -> u16 {
        app.access.open.lock().unwrap().as_ref().unwrap().port
    }

    fn invite(app: &Arc<App>, servers: &[&str], rights: &[&str]) -> Code {
        let ids: Vec<_> = app.panels().iter().filter(|p| servers.contains(&p.name().as_str())).map(|p| p.id()).collect();
        let made = app.call_helpers(Some(&json!({"action": "invite", "name": "Greg", "address": "127.0.0.1", "servers": ids, "rights": rights}))).unwrap();
        Code::parse(text(&made, "code")).unwrap()
    }

    fn get(m: &Machine, path: &str, server: &str) -> Res<Value> {
        m.retry();
        m.ask(&json!({"path": path, "server": server}))
    }

    fn change(m: &Machine, path: &str, server: &str, body: Value) -> Res<Value> {
        m.retry();
        m.ask(&json!({"path": path, "server": server, "body": body}))
    }

    #[test]
    fn a_helper_can_only_do_what_was_ticked() {
        let (app, dir) = computer("helper", "commander");
        let code = invite(&app, &["one"], &["mods"]);
        let m = Machine::pair(&code).unwrap();
        assert_eq!(text_of(Machine::pair(&code)).0, 403, "a code works once");

        let list = m.ask(&json!({"path": "servers"})).unwrap();
        assert_eq!((list["servers"].as_array().unwrap().len(), &list["servers"][0]["name"], &list["rights"], &list["owner"]), (1, &json!("one"), &json!(["see", "mods"]), &json!(false)));
        assert!(!list.to_string().contains("config"), "no paths for helpers: {list}");
        let one = text(&list["servers"][0], "id").to_string();
        let two = app.panels().iter().map(|p| p.id()).find(|id| *id != one).unwrap();

        assert_eq!(get(&m, "state", &one).unwrap()["name"], "one");
        assert_eq!(get(&m, "log", &one).unwrap(), json!({"starting": null}));
        for path in ["state", "mods", "stats"] {
            assert_eq!(text_of(get(&m, path, &two)).0, 404, "{path} of a server that isn't theirs");
        }
        for path in ["lines", "history", "settings", "saves", "auto", "job", "helpers", "update"] {
            assert_eq!(text_of(get(&m, path, &one)).0, 403, "{path}");
        }
        for path in ["start", "stop", "kill", "restart", "admin", "admin/enable", "settings", "saves", "auto", "servers", "servers/forget", "job/install", "job/update", "job/cancel", "move/file", "helpers", "update"] {
            assert_eq!(text_of(change(&m, path, &one, json!({"action": "x"}))).0, 403, "{path}");
        }
        for path in ["quit", "machines", "move", "lan", "x"] {
            assert_eq!(text_of(change(&m, path, &one, json!({}))).0, 404, "{path}");
        }
        for server in ["lan", "x@y", &format!("{two}&x="), &format!("{one}&server={two}"), "../x", ""] {
            assert!(get(&m, "state", server).is_err(), "{server}");
        }
        assert!(m.ask(&json!({"path": "stats", "server": one, "run": format!("&server={two}")})).is_err());

        // Mods and their undo are fine, but an old config can hold more than mods.
        let rev = |app: &Arc<App>| call(app, &format!("mods?server={one}"), None).unwrap()["rev"].clone();
        change(&m, "mods", &one, json!({"rev": rev(&app), "changes": [{"modId": "A", "on": false}]})).unwrap();
        let backup = |app: &Arc<App>| call(app, &format!("backups?server={one}"), None).unwrap()["backups"][0]["name"].clone();
        change(&m, "restore", &one, json!({"rev": rev(&app), "name": backup(&app)})).unwrap();
        call(&app, &format!("settings?server={one}"), Some(&json!({"rev": rev(&app), "set": {"passwordAdmin": "other"}}))).unwrap();
        let body = json!({"rev": rev(&app), "name": backup(&app)});
        assert_eq!(text_of(change(&m, "restore", &one, body.clone())).0, 403);
        assert_eq!(text_of(change(&m, "restore", &one, json!({"rev": rev(&app), "name": "../two/config.json"}))).0, 400);

        // New rights and a removal count at once, on the connection that is already open.
        let helpers = app.call_helpers(None).unwrap();
        assert!(helpers["helpers"][0]["connected"] == true && !helpers.to_string().contains("hash"));
        assert!(helpers["activity"].to_string().contains("one: changed 1 of its mods"), "{}", helpers["activity"]);
        let id = helpers["helpers"][0]["id"].clone();
        let all: Vec<_> = crate::access::RIGHTS.iter().map(|r| r.0).collect();
        app.call_helpers(Some(&json!({"action": "change", "id": id, "servers": [one], "rights": all}))).unwrap();
        change(&m, "restore", &one, body).unwrap();
        assert_eq!(text_of(change(&m, "saves", &one, json!({"action": "delete", "id": "x"}))).0, 403);
        assert_eq!(text_of(change(&m, "servers", "", json!({"dir": dir.join("two"), "args": "-x"}))).0, 403);
        app.call_helpers(Some(&json!({"action": "remove", "id": id}))).unwrap();
        assert_eq!(text_of(get(&m, "state", &one)).1, "The owner removed you.");
        assert_eq!(text_of(get(&m, "state", &one)).0, 403);
        assert_eq!(text_of(m.ask(&json!({"path": "state", "server": one}))).0, 502, "it doesn't keep knocking");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_owner_controls_a_cloud_machine() {
        let (app, dir) = computer("owner", "commander-server");
        let settings = dir.join("settings");
        let make = || { let mut c = Code::parse(&crate::access::owner_code(&settings, "127.0.0.1").unwrap()).unwrap(); c.port = port(&app); c };
        let old = make();
        let m = Machine::pair(&make()).unwrap();
        assert_eq!(text_of(Machine::pair(&old)).0, 403, "a newer code replaces the older one");
        let list = m.ask(&json!({"path": "servers"})).unwrap();
        assert!(list["owner"] == true && list["servers"].as_array().unwrap().len() == 2 && list["servers"][0]["config"].is_string());
        for path in ["job", "helpers"] {
            get(&m, path, "").unwrap();
        }
        assert!(get(&m, "auto", text(&list["servers"][0], "id")).unwrap().get("startup").is_none());
        assert_eq!(text_of(change(&m, "quit", "", json!({}))).0, 404);
        change(&m, "servers/forget", "", json!({"id": list["servers"][0]["id"]})).unwrap();
        assert_eq!(app.panels().len(), 1);

        // An app at home must never take such a code, even if the file is there.
        let (home, other) = computer("home", "commander");
        let mut code = Code::parse(&crate::access::owner_code(&other.join("settings"), "127.0.0.1").unwrap()).unwrap();
        code.port = port(&home);
        assert_eq!(text_of(Machine::pair(&code)).0, 403);

        // Too old to use.
        let mut code = make();
        let file = settings.join("owner-code.json");
        let mut saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        saved["until"] = json!(1);
        fs::write(&file, saved.to_string()).unwrap();
        code.port = port(&app);
        assert_eq!(text_of(Machine::pair(&code)).0, 403);
        for d in [dir, other] {
            fs::remove_dir_all(&d).unwrap();
        }
    }

    #[test]
    fn someone_in_between_is_noticed() {
        let ((app, dir), (thief, other)) = (computer("real", "commander"), computer("thief", "commander"));
        let mut code = invite(&app, &["one"], &[]);
        code.port = port(&thief);
        assert_eq!(text_of(Machine::pair(&code)).0, 495);
        // The code was not sent to the wrong computer, so it still works at the right one.
        code.port = port(&app);
        Machine::pair(&code).unwrap();

        // Someone who copied the certificate but doesn't have its key.
        let (real, own) = (Identity::load(&dir.join("settings")).unwrap(), Identity::load(&other.join("settings")).unwrap());
        let mut fake = ServerConfig::builder_with_provider(Arc::new(crypto::default_provider())).with_protocol_versions(&[&TLS13]).unwrap().with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(own.cert)], PrivatePkcs8KeyDer::from(own.key.clone()).into()).unwrap();
        #[derive(Debug)]
        struct Copied(Arc<rustls::sign::CertifiedKey>);
        impl rustls::server::ResolvesServerCert for Copied {
            fn resolve(&self, _: rustls::server::ClientHello) -> Option<Arc<rustls::sign::CertifiedKey>> {
                Some(self.0.clone())
            }
        }
        let key = crypto::sign::any_supported_type(&PrivatePkcs8KeyDer::from(own.key).into()).unwrap();
        fake.cert_resolver = Arc::new(Copied(Arc::new(rustls::sign::CertifiedKey::new(vec![CertificateDer::from(real.cert)], key))));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        code.port = listener.local_addr().unwrap().port();
        let got = thread::spawn(move || {
            let tcp = listener.accept().unwrap().0;
            let mut s = StreamOwned::new(ServerConnection::new(Arc::new(fake)).unwrap(), Timed { tcp, end: Instant::now() + HELLO_TIME });
            receive(&mut s, HELLO_SIZE).is_ok()
        });
        assert!(Machine::pair(&code).is_err());
        assert!(!got.join().unwrap(), "nothing may reach someone without the key");
        for d in [dir, other] {
            fs::remove_dir_all(&d).unwrap();
        }
    }

    #[test]
    fn rubbish_and_floods_do_no_harm() {
        let (app, dir) = computer("rubbish", "commander");
        let (port, print) = (port(&app), Identity::load(&dir.join("settings")).unwrap().print);
        // Not TLS at all.
        for rubbish in [&b"GET / HTTP/1.1\r\n\r\n"[..], &[0xFF; 5000], b""] {
            let _ = TcpStream::connect(("127.0.0.1", port)).unwrap().write_all(rubbish);
        }
        let raw = |hello: &[u8]| {
            let provider = Arc::new(crypto::default_provider());
            let config = ClientConfig::builder_with_provider(provider.clone()).with_protocol_versions(&[&TLS13]).unwrap().dangerous()
                .with_custom_certificate_verifier(Arc::new(Pinned { print, provider })).with_no_client_auth();
            let tls = ClientConnection::new(Arc::new(config), ServerName::try_from("commander").unwrap()).unwrap();
            let mut s = StreamOwned::new(tls, Timed { tcp: TcpStream::connect(("127.0.0.1", port)).unwrap(), end: Instant::now() + Duration::from_secs(10) });
            s.write_all(hello).and_then(|_| receive(&mut s, HELLO_SIZE))
        };
        let begin = Instant::now();
        assert!(raw(&[0xFF; 8]).is_err() && raw(b"\0\0\0\x05hello").is_err(), "a huge length and no JSON");
        assert!(begin.elapsed() < Duration::from_secs(5), "it ends those at once");
        for hello in ["{}", "[]", "null", r#"{"key":""}"#, r#"{"key":null,"protocol":1}"#, r#"{"code":""}"#] {
            let answer = raw(&[&(hello.len() as u32).to_be_bytes(), hello.as_bytes()].concat()).unwrap();
            assert_eq!(answer["error"][0], 403, "{hello}");
            assert!(answer.get("version").is_none(), "strangers learn nothing");
        }

        // People who connect and say nothing can't take all the places for long, and a known helper still gets in after them.
        let code = invite(&app, &["one"], &[]);
        let m = Machine::pair(&code).unwrap();
        let silent: Vec<_> = (0..40).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
        thread::sleep(Duration::from_millis(300));
        m.ask(&json!({"path": "servers"})).unwrap();
        drop(silent);
        thread::sleep(Duration::from_millis(300));
        assert!(change(&m, "start", "x", json!({})).is_err_and(|e| e.0 == 403), "a new connection works again");

        // After many wrong keys an address is ignored.
        let mut door = Door::default();
        let (bad, good) = ("203.0.113.7".parse().unwrap(), "203.0.113.8".parse().unwrap());
        for _ in 0..WRONG_MOST {
            let number = door.enter(bad, None).unwrap();
            door.known(number);
            door.wrong(bad);
        }
        assert!(door.enter(bad, None).is_none() && door.enter(good, None).is_some());

        // Strangers from many addresses can fill the room, but they only push each other out.
        let mut door = Door::default();
        let number = door.enter(good, None).unwrap();
        door.welcome(number, good);
        let known = door.enter(good, None).unwrap();
        for i in 0..200u8 {
            assert!(door.enter(IpAddr::from([198, 51, 100, i]), None).is_some());
        }
        assert_eq!(door.waiting.len(), WAITING_ALL + 1);
        assert!(door.waiting.iter().any(|w| w.0 == known) && door.enter(good, None).is_some());
        assert_eq!(caller("2001:db8:1:2:3::4".parse().unwrap()), caller("2001:db8:1:2::9".parse().unwrap()));

        // Turning sharing off ends connections that are open.
        app.call_helpers(Some(&json!({"action": "share", "on": false}))).unwrap();
        assert!(get(&m, "servers", "").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
