//! One temporary lo0 /32 per active numeric VIP. No PF rules or IP forwarding.
#[cfg(all(debug_assertions, not(any(test, feature = "smoke"))))]
pub mod verify;
use crate::{
    config::{Data, Result, Set},
    hosts::writer::Helper,
};
use std::{
    collections::BTreeMap,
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
    ip: Ipv4Addr,
    port: u16,
    target: SocketAddr,
}
impl Plan {
    pub fn new(set: &Set) -> Result<Self> {
        set.entries()?;
        let Data::Proxy {
            all_programs: true,
            vip,
            port,
            target,
            ..
        } = &set.data
        else {
            return Err("이전 프로그램 한정 규칙은 저장만 가능합니다.".into());
        };
        let ip = vip.parse::<Ipv4Addr>().map_err(|_| {
            "원본은 숫자 IPv4 VIP만 전환할 수 있습니다. 도메인과 IPv6 원본은 저장 전용입니다."
        })?;
        if matches!(ip.octets()[0], 0 | 127 | 224..=255)
            || ip.is_link_local()
            || target.ip().to_canonical() == IpAddr::V4(ip)
        {
            return Err("루프백·예약 주소 또는 대상과 같은 VIP는 사용할 수 없습니다.".into());
        }
        if *port < 1024 {
            return Err("일반 권한으로 수신할 원본 포트는 1024 이상이어야 합니다.".into());
        }
        Ok(Self {
            ip,
            port: *port,
            target: SocketAddr::new(target.ip().to_canonical(), target.port()),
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
    helper: Option<Helper>,
}
impl Manager {
    pub fn contains(&self, id: &str) -> bool {
        self.active.contains_key(id)
    }
    pub fn ids(&self) -> Vec<String> {
        self.active.keys().cloned().collect()
    }

    fn request(&self, op: &str, ip: Ipv4Addr) -> Result<u8> {
        let helper = self.helper.as_ref().ok_or(UNKNOWN)?;
        helper
            .request(&format!("{op} {ip}\n"))
            .map_err(|_| UNKNOWN.into())
    }

    pub fn recovered(&self, dir: &Path, set: &Set) -> Result<()> {
        if let Ok(plan) = Plan::new(set) {
            if !self.active.values().any(|a| a.plan.ip == plan.ip) {
                plan.recover(dir)?;
            }
        }
        Ok(())
    }

    pub fn start(&mut self, dir: &Path, set: &Set) -> Result<()> {
        let plan = Plan::new(set)?;
        if self.contains(&set.id) {
            return Err("이미 사용 중입니다.".into());
        }
        for other in self.active.values().map(|a| a.plan) {
            if other.ip == plan.ip
                || other.target.ip() == IpAddr::V4(plan.ip)
                || plan.target.ip() == IpAddr::V4(other.ip)
            {
                return Err("같은 VIP 또는 연쇄 전환입니다. 기존 세트를 먼저 끄세요.".into());
            }
        }
        plan.recover(dir)?;
        if present(plan.ip)? {
            return Err("이미 Mac에 할당된 VIP는 사용할 수 없습니다.".into());
        }
        if self.active.is_empty()
            && self
                .helper
                .as_mut()
                .is_none_or(|h| h.request("ping\n").ok() != Some(b'R'))
        {
            self.helper = Some(Helper::alias_helper()?);
        }
        let path = marker(dir, plan.ip);
        let file = fs::File::create_new(&path).map_err(|_| UNKNOWN)?;
        file.sync_all().map_err(|_| UNKNOWN)?;
        let response = self.request("add", plan.ip);
        if matches!(response, Ok(b'N')) {
            clear(&path)?;
            return Err("이미 Mac에 할당된 IP이거나 VIP를 추가할 수 없습니다.".into());
        }
        self.active
            .insert(set.id.clone(), Active { plan, task: None });
        let task = match response {
            Ok(b'Y') => listen(plan)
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
        let Some(active) = self.active.get(id) else {
            return Ok(());
        };
        let ip = active.plan.ip;
        if !matches!(self.request("del", ip), Ok(b'Y')) && present(ip)? {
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
fn clear(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(UNKNOWN.into()),
    }
}
impl Plan {
    pub fn recover(self, dir: &Path) -> Result<()> {
        let path = marker(dir, self.ip);
        if path.try_exists().map_err(|_| UNKNOWN)? {
            if present(self.ip)? {
                return Err(UNKNOWN.into());
            }
            clear(&path)?;
        }
        Ok(())
    }
}
#[cfg(not(any(test, feature = "smoke")))]
fn present(ip: Ipv4Addr) -> Result<bool> {
    let output = std::process::Command::new("/sbin/ifconfig")
        .args(["-a", "inet"])
        .output()
        .map_err(|_| UNKNOWN)?;
    if !output.status.success() {
        return Err(UNKNOWN.into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some("inet") && fields.next().and_then(|s| s.parse().ok()) == Some(ip)
    }))
}
#[cfg(any(test, feature = "smoke"))]
fn present(_: Ipv4Addr) -> Result<bool> {
    Ok(false)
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
