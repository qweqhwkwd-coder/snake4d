//! Сеть для арены. Хост держит у себя сервер: он один считает игру (arena.rs),
//! игроки шлют ему только повороты, а он раз в тик рассылает всем состояние поля.
//! Сам хост подключается к своему серверу так же, как остальные, через 127.0.0.1.
//!
//! Транспорт - TCP, сообщение = длина (u32 LE) + bincode. Модуль без графики.

use crate::arena::{Arena, Cell, DIRS, Event, Snake, TICK};
use bincode::Options;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const PORT: u16 = 40404;
/// Меняется, когда меняется формат сообщений: разные версии игры не смогут сыграть вместе.
pub const PROTOCOL: u32 = 1;
pub const MAX_PLAYERS: usize = 12;
/// Мест на арене: пустые занимают боты.
pub const SEATS: usize = 6;
pub const BOT_NAMES: [&str; 12] = [
    "Nyx", "Orbit", "Vortex", "Quill", "Zed", "Kite", "Moss", "Ion", "Rune", "Pike", "Echo", "Flux",
];
const MAX_MSG: u64 = 4 << 20;
const NAME_LEN: usize = 14;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub enum ToServer {
    Hello { name: String, protocol: u32 },
    Turn(Cell),
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Snapshot {
    pub tick: u64,
    pub now: f64, // часы сервера, чтобы клиент пересчитал время воскрешения
    pub snakes: Vec<Snake>,
    pub food: Vec<Cell>,
    pub events: Vec<Event>,
}

#[derive(Serialize, Deserialize)]
pub enum ToClient {
    Welcome {
        you: usize,
    },
    Reject(String),
    /// acked - сколько поворотов этого игрока сервер уже получил.
    State {
        acked: u32,
        snap: Snapshot,
    },
}

fn opts() -> impl Options {
    bincode::DefaultOptions::new().with_limit(MAX_MSG)
}

fn bad(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

pub fn send<T: Serialize>(w: &mut impl Write, msg: &T) -> io::Result<()> {
    let body = opts().serialize(msg).map_err(bad)?;
    let mut buf = Vec::with_capacity(4 + body.len());
    buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
    buf.extend_from_slice(&body);
    w.write_all(&buf)
}

pub fn recv<T: DeserializeOwned>(r: &mut impl Read) -> io::Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as u64;
    if n > MAX_MSG {
        return Err(bad("message too large"));
    }
    let mut body = vec![0; n as usize];
    r.read_exact(&mut body)?;
    opts().deserialize(&body).map_err(bad)
}

/// Имя без управляющих символов, не длиннее NAME_LEN.
pub fn clean_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(NAME_LEN)
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() { "player".into() } else { s }
}

/// "1.2.3.4", "1.2.3.4:5000" или имя хоста. Без порта берётся PORT.
pub fn resolve(addr: &str) -> io::Result<SocketAddr> {
    let addr = addr.trim();
    if let Ok(a) = addr.parse::<SocketAddr>() {
        return Ok(a);
    }
    let with_port = if addr.contains(':') {
        addr.to_string()
    } else {
        format!("{}:{}", addr, PORT)
    };
    with_port
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| bad("address not found"))
}

/// IP этого компьютера в локальной сети (по нему подключаются друзья).
/// UDP connect только выбирает маршрут, пакеты не отправляются.
pub fn local_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then(|| ip.to_string())
}

// ------------------------------------------------------------------ UPnP

/// Что получилось с открытием порта на роутере.
#[derive(Clone, Debug, PartialEq)]
pub enum PortStatus {
    Trying,
    /// Порт открыт: друзья из интернета подключаются по этому IP.
    Open(String),
    /// Порт открыт, но провайдер дал общий («серый») IP - снаружи всё равно не достучаться.
    SharedIp(String),
    Failed(String),
}

/// Серый IP: частная сеть или CGNAT провайдера (100.64.0.0/10).
pub fn is_shared_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || v4.is_loopback() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        std::net::IpAddr::V6(_) => false,
    }
}

/// Автопроброс порта (UPnP): игра просит роутер пускать входящие на PORT к этому компьютеру.
/// Работает в фоне; при выходе из игры правило снимается.
pub struct PortMapping {
    status: Arc<std::sync::Mutex<PortStatus>>,
    stop: Arc<AtomicBool>,
}

impl PortMapping {
    pub fn start(port: u16) -> PortMapping {
        let status = Arc::new(std::sync::Mutex::new(PortStatus::Trying));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, flag) = (status.clone(), stop.clone());
        std::thread::spawn(move || {
            let set = |v: PortStatus| *st.lock().unwrap() = v;
            let gateway = match map_port(port) {
                Ok((g, ip)) => {
                    let ext = ip.to_string();
                    set(if is_shared_ip(ip) {
                        PortStatus::SharedIp(ext)
                    } else {
                        PortStatus::Open(ext)
                    });
                    g
                }
                Err(e) => return set(PortStatus::Failed(e)),
            };
            // правило выдано на 2 часа: продлеваем каждый час, пока идёт игра
            let mut since = Instant::now();
            while !flag.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
                if since.elapsed() > Duration::from_secs(3600) {
                    since = Instant::now();
                    let _ = add_mapping(&gateway, port);
                }
            }
            let _ = gateway.remove_port(igd_next::PortMappingProtocol::TCP, port);
        });
        PortMapping { status, stop }
    }

    pub fn status(&self) -> PortStatus {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for PortMapping {
    fn drop(&mut self) {
        // поток сам снимет правило; не ждём его, чтобы окно не подвисало
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn add_mapping(g: &igd_next::Gateway, port: u16) -> Result<(), igd_next::AddPortError> {
    use igd_next::{AddPortError, PortMappingProtocol::TCP};
    let ip: std::net::IpAddr = local_ip()
        .and_then(|s| s.parse().ok())
        .ok_or(AddPortError::ActionNotAuthorized)?;
    let local = SocketAddr::new(ip, port);
    match g.add_port(TCP, port, local, 7200, "Snake 4D") {
        Err(AddPortError::OnlyPermanentLeasesSupported) => {
            g.add_port(TCP, port, local, 0, "Snake 4D")
        }
        r => r,
    }
}

fn map_port(port: u16) -> Result<(igd_next::Gateway, std::net::IpAddr), String> {
    use igd_next::AddPortError;
    let lan: std::net::IpAddr = local_ip()
        .and_then(|s| s.parse().ok())
        .ok_or("this computer is not on a network")?;
    let mut opts = igd_next::SearchOptions::default();
    opts.bind_addr = SocketAddr::new(lan, 0);
    opts.timeout = Some(Duration::from_secs(4));
    let g = igd_next::search_gateway(opts)
        .map_err(|_| "the router didn't answer: UPnP is off or not supported".to_string())?;
    let ext = g
        .get_external_ip()
        .map_err(|_| "the router didn't tell its internet IP".to_string())?;
    match add_mapping(&g, port) {
        Ok(()) => Ok((g, ext)),
        Err(AddPortError::PortInUse) => Err(format!(
            "port {} on the router is taken by another computer",
            port
        )),
        Err(AddPortError::ActionNotAuthorized) => {
            Err("the router refused to open the port".to_string())
        }
        Err(e) => Err(format!("the router refused: {}", e)),
    }
}

// ------------------------------------------------------------------ server

pub struct Server {
    pub port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Открыть порт и запустить игру в отдельном потоке. port = 0 - любой свободный (для тестов).
    pub fn start(port: u16, seed: u64) -> io::Result<Server> {
        let listener = TcpListener::bind(("0.0.0.0", port))?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::spawn(move || run_server(listener, seed, flag));
        Ok(Server {
            port,
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Peer {
    stream: TcpStream,
    seat: Option<usize>,
    acked: u32,
    gone: bool,
}

fn free_bot_name(arena: &Arena) -> &'static str {
    BOT_NAMES
        .iter()
        .find(|n| !arena.snakes.iter().any(|s| s.name == **n))
        .unwrap_or(&"Bot")
}

fn run_server(listener: TcpListener, seed: u64, stop: Arc<AtomicBool>) {
    let start = Instant::now();
    let clock = || start.elapsed().as_secs_f64();
    let mut arena = Arena::new(seed);
    for name in &BOT_NAMES[..SEATS] {
        arena.add_snake(name, true);
    }
    arena.step(clock());
    arena.events.clear();
    let mut last = clock();

    let (tx, rx) = mpsc::channel::<(u64, Option<ToServer>)>();
    let mut peers: HashMap<u64, Peer> = HashMap::new();
    let mut next_id = 0u64;

    while !stop.load(Ordering::Relaxed) {
        // новые подключения: на каждое - поток, который читает сообщения
        while let Ok((stream, _)) = listener.accept() {
            let ok = stream.set_nonblocking(false).is_ok()
                && stream.set_nodelay(true).is_ok()
                && stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .is_ok();
            let Ok(reader) = stream.try_clone() else {
                continue;
            };
            if !ok {
                continue;
            }
            let id = next_id;
            next_id += 1;
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(reader);
                loop {
                    match recv::<ToServer>(&mut r) {
                        Ok(m) => {
                            if tx.send((id, Some(m))).is_err() {
                                break;
                            }
                        }
                        Err(_) => {
                            let _ = tx.send((id, None));
                            break;
                        }
                    }
                }
            });
            peers.insert(
                id,
                Peer {
                    stream,
                    seat: None,
                    acked: 0,
                    gone: false,
                },
            );
        }

        // сообщения игроков
        while let Ok((id, msg)) = rx.try_recv() {
            let Some(p) = peers.get_mut(&id) else {
                continue;
            };
            match msg {
                Some(ToServer::Hello { name, protocol }) if p.seat.is_none() => {
                    let reply = if protocol != PROTOCOL {
                        ToClient::Reject("the host has a different version of the game".into())
                    } else {
                        match arena.seat_player(&clean_name(&name), MAX_PLAYERS) {
                            Some(i) => {
                                p.seat = Some(i);
                                ToClient::Welcome { you: i }
                            }
                            None => ToClient::Reject("the arena is full".into()),
                        }
                    };
                    if p.seat.is_none() {
                        p.gone = true;
                    }
                    if send(&mut p.stream, &reply).is_err() {
                        p.gone = true;
                    }
                }
                Some(ToServer::Turn(d)) => {
                    p.acked += 1;
                    if let Some(i) = p.seat {
                        if DIRS.contains(&d) && arena.snakes[i].alive {
                            arena.snakes[i].turn(d);
                        }
                    }
                }
                Some(ToServer::Hello { .. }) => {}
                None => p.gone = true,
            }
        }

        // ушедшие: их змей дальше ведут боты
        peers.retain(|_, p| {
            if p.gone {
                if let Some(i) = p.seat {
                    let name = free_bot_name(&arena);
                    arena.free_seat(i, name);
                }
                let _ = p.stream.shutdown(Shutdown::Both);
            }
            !p.gone
        });

        let now = clock();
        if now - last >= TICK {
            last = now;
            arena.events.clear();
            arena.step(now);
            let snap = Snapshot {
                tick: arena.tick,
                now,
                snakes: arena.snakes.clone(),
                food: arena.food.clone(),
                events: std::mem::take(&mut arena.events),
            };
            for p in peers.values_mut().filter(|p| p.seat.is_some()) {
                let msg = ToClient::State {
                    acked: p.acked,
                    snap: snap.clone(),
                };
                if send(&mut p.stream, &msg).is_err() {
                    p.gone = true;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    for p in peers.values() {
        let _ = p.stream.shutdown(Shutdown::Both);
    }
}

// ------------------------------------------------------------------ client

pub enum NetMsg {
    Connected(TcpStream),
    Server(ToClient),
    /// Не удалось подключиться или связь оборвалась.
    Lost(String),
}

pub struct Client {
    stream: Option<TcpStream>,
    rx: mpsc::Receiver<NetMsg>,
    /// Сколько поворотов отправлено (номер последнего).
    pub sent: u32,
}

impl Client {
    /// Подключение идёт в фоне, чтобы окно не зависало; ответы забираются через poll().
    pub fn start(addr: &str, name: &str) -> Client {
        let (tx, rx) = mpsc::channel();
        let (addr, name) = (addr.to_string(), name.to_string());
        std::thread::spawn(move || {
            let stream = resolve(&addr).and_then(|a| {
                let s = TcpStream::connect_timeout(&a, Duration::from_secs(5))?;
                s.set_nodelay(true)?;
                s.set_write_timeout(Some(Duration::from_secs(2)))?;
                Ok(s)
            });
            let mut stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(NetMsg::Lost(connect_error(&e)));
                    return;
                }
            };
            let hello = ToServer::Hello {
                name,
                protocol: PROTOCOL,
            };
            let (Ok(()), Ok(writer)) = (send(&mut stream, &hello), stream.try_clone()) else {
                let _ = tx.send(NetMsg::Lost("connection failed".into()));
                return;
            };
            if tx.send(NetMsg::Connected(writer)).is_err() {
                return;
            }
            let mut r = BufReader::new(stream);
            loop {
                match recv::<ToClient>(&mut r) {
                    Ok(m) => {
                        if tx.send(NetMsg::Server(m)).is_err() {
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = tx.send(NetMsg::Lost("the host closed the game".into()));
                        return;
                    }
                }
            }
        });
        Client {
            stream: None,
            rx,
            sent: 0,
        }
    }

    /// Всё, что пришло с прошлого раза.
    pub fn poll(&mut self) -> Vec<NetMsg> {
        let mut out = vec![];
        while let Ok(m) = self.rx.try_recv() {
            match m {
                NetMsg::Connected(s) => self.stream = Some(s),
                m => out.push(m),
            }
        }
        out
    }

    /// Отправить поворот; возвращает его номер.
    pub fn turn(&mut self, d: Cell) -> Option<u32> {
        let s = self.stream.as_mut()?;
        send(s, &ToServer::Turn(d)).ok()?;
        self.sent += 1;
        Some(self.sent)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(s) = &self.stream {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn connect_error(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::TimedOut => "no answer from that address".into(),
        io::ErrorKind::ConnectionRefused => "nobody is hosting at that address".into(),
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => {
            "can't read that address".into()
        }
        _ => format!("can't connect: {}", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ждать сообщений, пока check не скажет «хватит» (не дольше 5 с).
    fn wait(c: &mut Client, mut check: impl FnMut(&NetMsg) -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) {
            for m in c.poll() {
                if check(&m) {
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn welcome(c: &mut Client) -> usize {
        let mut you = None;
        assert!(wait(c, |m| {
            if let NetMsg::Server(ToClient::Welcome { you: i }) = m {
                you = Some(*i);
            }
            you.is_some()
        }));
        you.unwrap()
    }

    #[test]
    fn frames_roundtrip() {
        let mut buf = vec![];
        send(&mut buf, &ToServer::Turn([0, 0, 0, -1])).unwrap();
        send(
            &mut buf,
            &ToServer::Hello {
                name: "Ann".into(),
                protocol: 7,
            },
        )
        .unwrap();
        let mut r = &buf[..];
        assert_eq!(
            recv::<ToServer>(&mut r).unwrap(),
            ToServer::Turn([0, 0, 0, -1])
        );
        assert_eq!(
            recv::<ToServer>(&mut r).unwrap(),
            ToServer::Hello {
                name: "Ann".into(),
                protocol: 7
            }
        );
        // мусор вместо длины не должен заставить выделить гигабайты
        let mut junk = &[0xff, 0xff, 0xff, 0xff, 1, 2][..];
        assert!(recv::<ToServer>(&mut junk).is_err());
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  "), "player");
        assert_eq!(clean_name("a\nb\tc"), "abc");
        assert_eq!(clean_name("abcdefghijklmnopqrstuvwxyz"), "abcdefghijklmn");
    }

    #[test]
    fn two_players_see_each_other_and_seats_return_to_bots() {
        let server = Server::start(0, 5).unwrap();
        let addr = format!("127.0.0.1:{}", server.port);
        let mut a = Client::start(&addr, "Ann");
        let mut b = Client::start(&addr, "Bob");
        let (ia, ib) = (welcome(&mut a), welcome(&mut b));
        assert_ne!(ia, ib);

        // оба видят обоих: игроки заняли места ботов
        assert!(wait(&mut a, |m| {
            if let NetMsg::Server(ToClient::State { snap, .. }) = m {
                let names: Vec<&str> = snap.snakes.iter().map(|s| s.name.as_str()).collect();
                assert_eq!(snap.snakes.len(), SEATS);
                return names.contains(&"Ann") && names.contains(&"Bob");
            }
            false
        }));
        // поворот Ann сервер подтверждает
        assert!(a.turn([0, 0, 0, 1]).is_some());
        assert!(wait(&mut a, |m| matches!(
            m,
            NetMsg::Server(ToClient::State { acked: 1, .. })
        )));
        assert!(wait(&mut b, |m| matches!(
            m,
            NetMsg::Server(ToClient::State { .. })
        )));

        // Ann ушла - Bob видит на её месте бота
        drop(a);
        assert!(wait(&mut b, |m| {
            if let NetMsg::Server(ToClient::State { snap, .. }) = m {
                return snap.snakes[ia].bot && snap.snakes[ia].name != "Ann";
            }
            false
        }));

        // хост закрыл игру - Bob узнаёт об этом
        drop(server);
        assert!(wait(&mut b, |m| matches!(m, NetMsg::Lost(_))));
    }

    #[test]
    fn wrong_version_is_rejected() {
        let server = Server::start(0, 6).unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
        send(
            &mut s,
            &ToServer::Hello {
                name: "Old".into(),
                protocol: PROTOCOL + 1,
            },
        )
        .unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert!(matches!(
            recv::<ToClient>(&mut s).unwrap(),
            ToClient::Reject(_)
        ));
    }

    #[test]
    fn nobody_hosting_is_reported() {
        // свободный порт: открыть и сразу закрыть
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut c = Client::start(&format!("127.0.0.1:{}", port), "Ann");
        assert!(wait(&mut c, |m| matches!(m, NetMsg::Lost(_))));
    }

    #[test]
    fn shared_ips_are_detected() {
        let ip = |s: &str| s.parse::<std::net::IpAddr>().unwrap();
        assert!(is_shared_ip(ip("192.168.1.5")));
        assert!(is_shared_ip(ip("10.2.3.4")));
        assert!(is_shared_ip(ip("100.72.1.1")));
        assert!(!is_shared_ip(ip("100.128.0.1")));
        assert!(!is_shared_ip(ip("85.140.12.7")));
    }

    /// Только чтение: отвечает ли роутер по UPnP и какой у него внешний IP. Ничего не открывает.
    /// Запуск: cargo test --release upnp_probe -- --ignored --nocapture
    #[test]
    #[ignore]
    fn upnp_probe() {
        let lan: std::net::IpAddr = local_ip().unwrap().parse().unwrap();
        let mut opts = igd_next::SearchOptions::default();
        opts.bind_addr = SocketAddr::new(lan, 0);
        opts.timeout = Some(Duration::from_secs(4));
        match igd_next::search_gateway(opts) {
            Err(e) => eprintln!("UPNP: router did not answer: {}", e),
            Ok(g) => match g.get_external_ip() {
                Ok(ip) => eprintln!(
                    "UPNP: router answered, external IP shared = {}",
                    is_shared_ip(ip)
                ),
                Err(e) => eprintln!("UPNP: router answered, no external IP: {}", e),
            },
        }
    }
}
