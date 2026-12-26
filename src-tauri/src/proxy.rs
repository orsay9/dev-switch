//! One temporary lo0 /32 per active numeric VIP. No PF rules or IP forwarding.
#[cfg(all(debug_assertions, not(any(test, feature = "smoke"))))]
pub mod verify;
use crate::{
    config::{Result, Set, Vip},
    hosts::writer::Helper,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::{TcpSocket, TcpStream},
    sync::Semaphore,
};

const UNKNOWN: &str = "VIP 소유 상태 확인 필요 · 다른 설정은 삭제하지 않습니다. 주소를 확인한 뒤 해제를 재시도하세요.";

#[derive(Clone, Copy)]
pub struct Plan {
    pub ip: Ipv4Addr,
    port: u16,
    target: SocketAddr,
}
impl Plan {
    pub(crate) fn overlaps(self, other: Self) -> bool {
        other.ip == self.ip
            || other.target.ip() == IpAddr::V4(self.ip)
            || self.target.ip() == IpAddr::V4(other.ip)
    }

    pub fn new(set: &Set) -> Result<Self> {
        let rule = set.proxy_rule()?;
        if rule.program.is_some() {
            return Err("이전 프로그램 한정 규칙은 저장만 가능합니다.".into());
        }
        let Vip::Ip(IpAddr::V4(ip)) = rule.vip else {
            return Err(
                "원본은 숫자 IPv4 VIP만 전환할 수 있습니다. 도메인과 IPv6 원본은 저장 전용입니다."
                    .into(),
            );
        };
        if matches!(ip.octets()[0], 0 | 127 | 224..=255)
            || ip.is_link_local()
            || rule.target.ip() == IpAddr::V4(ip)
        {
            return Err("루프백·예약 주소 또는 대상과 같은 VIP는 사용할 수 없습니다.".into());
        }
        if rule.port < 1024 {
            return Err("일반 권한으로 수신할 원본 포트는 1024 이상이어야 합니다.".into());
        }
        Ok(Self {
            ip,
            port: rule.port,
            target: rule.target,
        })
    }
}

struct Active {
    plan: Plan,
    task: Option<tauri::async_runtime::JoinHandle<()>>,
}
impl Drop for Active {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[derive(Default)]
pub struct Manager {
    active: BTreeMap<String, Active>,
    helper: RefCell<Option<Helper>>,
    // 타임아웃 직후에는 아직 add가 실행 전일 수 있다. Helper 종료 뒤에만 부재를 확정한다.
    retiring: RefCell<Option<Helper>>,
}
impl Manager {
    // 계획 중에는 복구 파일을 정리하거나 포트를 열지 않는다.
    pub fn conflicts(&self, dir: &Path, set: &Set) -> Result<Vec<String>> {
        let plan = Plan::new(set)?;
        if self.settling() || self.contains(&set.id) {
            return Err(UNKNOWN.into());
        }
        let mut off = Vec::new();
        for (id, active) in &self.active {
            if plan.overlaps(active.plan) {
                if !self.verified_owner(dir, id)? {
                    return Err(UNKNOWN.into());
                }
                off.push(id.clone());
            }
        }
        let owned = |ip| self.active.values().any(|a| a.plan.ip == ip);
        if !owned(plan.ip) && (valid_marker(&marker(dir, plan.ip))? || present(dir, plan.ip)?) {
            return Err(UNKNOWN.into());
        }
        if let IpAddr::V4(target) = plan.target.ip() {
            if !owned(target) && valid_marker(&marker(dir, target))? {
                return Err(UNKNOWN.into());
            }
        }
        Ok(off)
    }

    pub fn verified_owner(&self, dir: &Path, id: &str) -> Result<bool> {
        let active = self.active.get(id).ok_or(UNKNOWN)?;
        Ok(valid_marker(&marker(dir, active.plan.ip))? && self.healthy(id))
    }

    pub fn contains(&self, id: &str) -> bool {
        self.active.contains_key(id)
    }
    pub fn ids(&self) -> Vec<String> {
        self.active.keys().cloned().collect()
    }

    fn request(&self, op: &str, ip: Ipv4Addr) -> Result<u8> {
        let mut slot = self.helper.borrow_mut();
        let helper = slot.as_ref().ok_or(UNKNOWN)?;
        match helper.request(&format!("{op} {ip}\n")) {
            Ok(reply @ (b'Y' | b'N' | b'U')) => Ok(reply),
            _ => {
                // 한 바이트 응답에는 요청 ID가 없다. 연결을 잃으면 이 Helper의 모든 소유권이 불확실하다.
                helper.finish_requests();
                *self.retiring.borrow_mut() = slot.take();
                for active in self.active.values() {
                    if let Some(task) = &active.task {
                        task.abort();
                    }
                }
                Err(UNKNOWN.into())
            }
        }
    }

    fn settling(&self) -> bool {
        let mut retired = self.retiring.borrow_mut();
        if retired.as_mut().is_some_and(Helper::exited) {
            *retired = None;
        }
        retired.is_some()
    }

    pub fn pending(&self, dir: &Path) -> Result<BTreeSet<Ipv4Addr>> {
        let mut pending = BTreeSet::new();
        for entry in fs::read_dir(dir).map_err(|_| UNKNOWN)? {
            let name = entry.map_err(|_| UNKNOWN)?.file_name();
            let Some(ip) = name
                .to_str()
                .and_then(|n| n.strip_prefix("vip-"))
                .and_then(|n| n.strip_suffix(".pending"))
                .and_then(|n| n.parse::<Ipv4Addr>().ok())
            else {
                continue;
            };
            if !self.active.values().any(|a| a.plan.ip == ip)
                && (self.settling() || recover(dir, ip).is_err())
            {
                pending.insert(ip);
            }
        }
        Ok(pending)
    }

    pub fn connected(&self) -> bool {
        self.helper.borrow().is_some()
    }

    pub fn recovered(&self, dir: &Path, set: &Set) -> Result<()> {
        if let Ok(plan) = Plan::new(set) {
            if !self.active.values().any(|a| a.plan.ip == plan.ip) {
                if self.settling() {
                    return Err(UNKNOWN.into());
                }
                recover(dir, plan.ip)?;
            }
        }
        Ok(())
    }

    pub fn start(&mut self, dir: &Path, set: &Set) -> Result<()> {
        let plan = Plan::new(set)?;
        if self.settling() {
            return Err(UNKNOWN.into());
        }
        if self.contains(&set.id) {
            return Err("이미 사용 중입니다.".into());
        }
        for other in self.active.values().map(|a| a.plan) {
            if plan.overlaps(other) {
                return Err("같은 VIP 또는 연쇄 전환입니다. 기존 세트를 먼저 끄세요.".into());
            }
        }
        recover(dir, plan.ip)?;
        if present(dir, plan.ip)? {
            return Err("이미 Mac에 할당된 VIP는 사용할 수 없습니다.".into());
        }
        if self.active.is_empty()
            && self
                .helper
                .get_mut()
                .as_mut()
                .is_none_or(|h| h.request("ping\n").ok() != Some(b'R'))
        {
            *self.helper.get_mut() = None;
            *self.helper.get_mut() = Some(Helper::alias_helper()?);
        }
        if !self.connected() {
            return Err(UNKNOWN.into());
        }
        let path = marker(dir, plan.ip);
        let file = fs::File::create_new(&path).map_err(|_| UNKNOWN)?;
        file.sync_all().map_err(|_| UNKNOWN)?;
        let response = self.request("add", plan.ip)?;
        if response == b'N' {
            recover(dir, plan.ip)?;
            return Err("이미 Mac에 할당된 IP이거나 VIP를 추가할 수 없습니다.".into());
        }
        self.active
            .insert(set.id.clone(), Active { plan, task: None });
        let task = match response {
            b'Y' => listen(plan)
                .map_err(|_| "VIP 포트를 열 수 없습니다. 기존 리스너와 포트 충돌을 확인하세요."),
            _ => Err(UNKNOWN),
        };
        match task {
            Ok(t) => {
                self.active.get_mut(&set.id).unwrap().task = Some(t);
                Ok(())
            }
            Err(reason) => {
                self.stop(dir, &set.id)?;
                Err(reason.into())
            }
        }
    }

    pub fn stop(&mut self, dir: &Path, id: &str) -> Result<()> {
        let Some(active) = self.active.get_mut(id) else {
            return Ok(());
        };
        let ip = active.plan.ip;
        if let Some(task) = active.task.take() {
            task.abort();
            // 같은 포트에 다시 바인딩하기 전에 accept 작업만 종료한다.
            // 이미 수락한 연결의 중계 작업은 독립적으로 끝난다.
            let _ = tauri::async_runtime::block_on(task);
        }
        if self.connected() {
            self.request("del", ip)?;
        }
        if self.settling() || present(dir, ip)? {
            return Err(UNKNOWN.into());
        }
        self.active.remove(id);
        clear(&marker(dir, ip))
    }

    pub fn healthy(&self, id: &str) -> bool {
        let Some(a) = self.active.get(id) else {
            return false;
        };
        let ip = a.plan.ip;
        let Some(task) = &a.task else {
            return false;
        };
        if !matches!(self.request("check", ip), Ok(b'Y')) {
            task.abort();
            return false;
        }
        !task.inner().is_finished()
    }
}

fn marker(dir: &Path, ip: Ipv4Addr) -> PathBuf {
    dir.join(format!("vip-{ip}.pending"))
}
fn valid_marker(path: &Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt;
    match fs::symlink_metadata(path) {
        Ok(m)
            if m.is_file()
                && m.len() == 0
                && m.nlink() == 1
                && m.uid() == unsafe { libc::geteuid() }
                && m.mode() & 0o022 == 0 =>
        {
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(UNKNOWN.into()),
    }
}
fn clear(path: &Path) -> Result<()> {
    if valid_marker(path)? {
        fs::remove_file(path).map_err(|_| UNKNOWN)?;
    }
    Ok(())
}
fn recover(dir: &Path, ip: Ipv4Addr) -> Result<()> {
    let path = marker(dir, ip);
    if valid_marker(&path)? {
        if present(dir, ip)? {
            return Err(UNKNOWN.into());
        }
        clear(&path)?;
    }
    Ok(())
}
#[cfg(not(any(test, feature = "smoke")))]
fn present(_dir: &Path, ip: Ipv4Addr) -> Result<bool> {
    let output = std::process::Command::new("/sbin/ifconfig")
        .args(["-a", "inet"])
        .output()
        .map_err(|_| UNKNOWN)?;
    if !output.status.success() {
        return Err(UNKNOWN.into());
    }
    let text = std::str::from_utf8(&output.stdout).map_err(|_| UNKNOWN)?;
    if !text.lines().any(|l| l.starts_with("lo0: flags=")) {
        return Err(UNKNOWN.into());
    }
    Ok(text.lines().any(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some("inet") && fields.next().and_then(|s| s.parse().ok()) == Some(ip)
    }))
}
#[cfg(any(test, feature = "smoke"))]
fn present(dir: &Path, ip: Ipv4Addr) -> Result<bool> {
    match fs::read_to_string(dir.join(format!("mock-vip-{ip}"))) {
        Ok(s) if s == "present" => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(UNKNOWN.into()),
    }
}

fn listen(plan: Plan) -> io::Result<tauri::async_runtime::JoinHandle<()>> {
    let runtime = tauri::async_runtime::handle();
    let _guard = runtime.inner().enter();
    let socket = TcpSocket::new_v4()?;
    // SAFETY: lo0 is NUL-terminated; the option receives a valid unsigned index.
    let index = unsafe { libc::if_nametoindex(c"lo0".as_ptr()) };
    if index == 0
        || unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::IPPROTO_IP,
                libc::IP_BOUND_IF,
                (&index as *const libc::c_uint).cast(),
                std::mem::size_of_val(&index) as _,
            )
        } != 0
    {
        return Err(io::Error::last_os_error());
    }
    #[cfg(not(any(test, feature = "smoke")))]
    let bind = plan.ip;
    #[cfg(any(test, feature = "smoke"))]
    let bind = Ipv4Addr::LOCALHOST;
    socket.set_reuseaddr(true)?;
    socket.bind(SocketAddr::from((bind, plan.port)))?;
    let listener = socket.listen(64)?;
    let permits = Arc::new(Semaphore::new(128));
    Ok(runtime.spawn(async move {
        while let Ok((mut client, peer)) = listener.accept().await {
            if peer.ip() != IpAddr::V4(bind) && !peer.ip().is_loopback() {
                continue;
            }
            let Ok(permit) = permits.clone().try_acquire_owned() else {
                continue;
            };
            // Existing TCP sessions keep their target after the accept loop stops.
            tokio::spawn(async move {
                let _permit = permit;
                #[cfg(any(test, feature = "smoke"))]
                if !plan.target.ip().is_loopback() {
                    return;
                }
                if let Ok(Ok(mut server)) =
                    tokio::time::timeout(Duration::from_secs(8), TcpStream::connect(plan.target))
                        .await
                {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                }
            });
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Data;

    #[test]
    fn timeout_invalidates_connection_before_late_reply() {
        let mut m = Manager::default();
        let ip = Ipv4Addr::new(192, 0, 2, 1);
        *m.helper.get_mut() = Some(Helper::delayed_alias("my %v; sub present { $v{$_[0]} // 0 } sub change { select undef,undef,undef,0.3 if $_[1]; $v{$_[0]}=$_[1] }").unwrap());
        assert!(m.request("add", ip).is_err());
        std::thread::sleep(Duration::from_millis(400));
        assert!(
            m.request("del", ip).is_err(),
            "received stale add acknowledgement"
        );
    }

    #[test]
    fn failed_delete_keeps_marker_until_address_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = Manager::default();
        let ip = Ipv4Addr::new(192, 0, 2, 20);
        *m.helper.get_mut()=Some(Helper::delayed_alias("my %v; sub present { $v{$_[0]} // 0 } sub change { die unless $_[1]; $v{$_[0]}=$_[1] }").unwrap());
        m.request("add", ip).unwrap();
        m.active.insert(
            "test".into(),
            Active {
                plan: Plan {
                    ip,
                    port: 3000,
                    target: "127.0.0.1:12345".parse().unwrap(),
                },
                task: None,
            },
        );
        let record = marker(dir.path(), ip);
        fs::write(&record, "").unwrap();
        let alias = dir.path().join(format!("mock-vip-{ip}"));
        fs::write(&alias, "present").unwrap();
        assert!(m.stop(dir.path(), "test").is_err());
        assert!(m.contains("test") && record.exists());
        fs::remove_file(alias).unwrap();
        m.stop(dir.path(), "test").unwrap();
        assert!(!record.exists());
    }

    #[test]
    fn disconnected_helper_stops_other_listeners_and_checks_each_vip() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let mut m = Manager::default();
        let rule = |id: &str, ip: &str| Set {
            id: id.into(),
            name: id.into(),
            data: Data::Proxy {
                all_programs: true,
                program: String::new(),
                vip: ip.into(),
                port: std::net::TcpListener::bind("127.0.0.1:0")
                    .unwrap()
                    .local_addr()
                    .unwrap()
                    .port(),
                target: "127.0.0.1:12345".parse().unwrap(),
            },
        };
        m.start(d, &rule("a", "192.0.2.1")).unwrap();
        m.start(d, &rule("b", "192.0.2.2")).unwrap();
        let marker_a = d.join("vip-192.0.2.1.pending");
        let marker_b = d.join("vip-192.0.2.2.pending");
        fs::write(d.join("mock-vip-192.0.2.1"), "present").unwrap();
        // Helper 성공 응답만으로는 외부에서 다시 할당한 주소의 기록을 지우지 않는다.
        assert!(m.stop(d, "a").is_err());
        assert!(marker_a.exists());
        m.helper.borrow().as_ref().unwrap().finish_requests();
        assert!(!m.healthy("b"));
        assert!(!m.connected());
        assert!(!m.healthy("a"));
        for _ in 0..100 {
            if !m.settling() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        m.stop(d, "b").unwrap();
        assert!(!marker_b.exists());
        assert!(m.stop(d, "a").is_err());
        assert!(marker_a.exists());
        fs::remove_file(d.join("mock-vip-192.0.2.1")).unwrap();
        m.stop(d, "a").unwrap();
        assert!(!marker_a.exists());
    }

    #[test]
    fn helper_rejects_invalid_or_repeated_requests() {
        let helper = Helper::alias_helper().unwrap();
        assert_eq!(helper.request("check 192.0.2.12\n").unwrap(), b'N');
        assert_eq!(helper.request("add 192.0.2.12\n").unwrap(), b'Y');
        assert_eq!(helper.request("add 192.0.2.12\n").unwrap(), b'U');
        assert_eq!(helper.request("del 192.0.2.12\n").unwrap(), b'Y');
        assert_eq!(helper.request("check 192.0.2.12\n").unwrap(), b'N');
        assert!(helper.request("add 127.0.0.1\n").is_err());
    }

    #[test]
    fn only_numeric_distinct_unicast_vips_can_switch() {
        for vip in [
            "db.example.test",
            "::1",
            "127.0.0.1",
            "169.254.1.2",
            "0.0.0.1",
            "192.0.2.2",
            "224.0.0.2",
        ] {
            let set = Set {
                id: "test".into(),
                name: "test".into(),
                data: Data::Proxy {
                    vip: vip.into(),
                    program: String::new(),
                    all_programs: true,
                    port: 3306,
                    target: "[::ffff:192.0.2.2]:13306".parse().unwrap(),
                },
            };
            assert!(Plan::new(&set).is_err());
        }
    }
}
