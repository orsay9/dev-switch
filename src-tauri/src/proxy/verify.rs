//! Opt-in debug probe. No user configuration, external DNS or off-route traffic.
use super::*;
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream as Client},
    process::Command,
    time::Instant,
};

const VIP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 123);
const TIMEOUT: Duration = Duration::from_secs(4);
type Check<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn route() -> Check<Vec<String>> {
    let output = Command::new("/sbin/route")
        .args(["-n", "get", &VIP.to_string()])
        .output()?;
    let fields: Vec<_> = String::from_utf8(output.stdout)?
        .lines()
        .map(str::trim)
        .filter(|s| {
            ["destination:", "gateway:", "interface:", "mask:"]
                .iter()
                .any(|key| s.starts_with(key))
        })
        .map(String::from)
        .collect();
    if !output.status.success() || !fields.iter().any(|s| s.starts_with("interface:")) {
        return Err("경로 확인 실패".into());
    }
    Ok(fields)
}

fn local(fields: &[String]) -> bool {
    fields.iter().any(|s| {
        s.strip_prefix("interface:")
            .is_some_and(|v| v.trim() == "lo0")
    })
}

fn exchange(manager: &Manager, server: &TcpListener, port: u16) -> Check<()> {
    if !manager.healthy("probe") || !local(&route()?) {
        return Err("VIP가 lo0에 연결되지 않아 송신을 중단했습니다.".into());
    }
    let mut client = Client::connect_timeout(&SocketAddr::from((VIP, port)), TIMEOUT)?;
    client.set_read_timeout(Some(TIMEOUT))?;
    client.set_write_timeout(Some(TIMEOUT))?;
    let start = Instant::now();
    let mut backend = loop {
        match server.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && start.elapsed() < TIMEOUT => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => return Err(e.into()),
        }
    };
    backend.set_nonblocking(false)?;
    backend.set_read_timeout(Some(TIMEOUT))?;
    backend.set_write_timeout(Some(TIMEOUT))?;
    let mut bytes = [0; 4];
    backend.write_all(b"ping")?;
    client.read_exact(&mut bytes)?;
    if &bytes != b"ping" {
        return Err("서버 응답 불일치".into());
    }
    client.write_all(b"pong")?;
    backend.read_exact(&mut bytes)?;
    if &bytes != b"pong" {
        return Err("클라이언트 응답 불일치".into());
    }
    println!("ON: {VIP}:{port} → {} · ping/pong OK", server.local_addr()?);
    Ok(())
}

pub fn run() -> Check<()> {
    let dir = tempfile::tempdir()?;
    let before = route()?;
    if present(dir.path(), VIP)? || local(&before) {
        return Err("기존 로컬 주소 또는 경로가 있어 중단했습니다.".into());
    }
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    server.set_nonblocking(true)?;
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port();
    let set = Set {
        restore_on_quit: false,
        id: "probe".into(),
        name: "probe".into(),
        data: crate::config::Data::Proxy {
            all_programs: true,
            program: String::new(),
            vip: VIP.to_string(),
            port,
            target: server.local_addr()?,
        },
    };
    let mut manager = Manager::default();
    println!("OFF: {VIP} 미등록 · 원래 경로 확인");
    for _ in 0..2 {
        let result = manager
            .start(dir.path(), &set)
            .map_err(Into::into)
            .and_then(|()| exchange(&manager, &server, port));
        // Always attempt cleanup, also after failed bind, failed routing or timeout.
        manager.stop(dir.path(), "probe")?;
        if present(dir.path(), VIP)? || route()? != before {
            return Err("VIP 또는 원래 경로 복원 확인 필요".into());
        }
        println!("OFF: 임시 주소 없음 · 원래 경로 일치");
        result?;
    }
    Ok(())
}
