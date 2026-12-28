//! v1 설정 검증과 잔여 표식 재확인만 담당한다. 주소를 할당하거나 삭제하지 않는다.
#[cfg(test)]
#[allow(dead_code)]
mod legacy;

#[cfg(test)]
std::thread_local! {
    pub(crate) static AUTH_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static ADD_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static LISTEN_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
use crate::config::{Result, Set, Vip};
use std::{
    collections::BTreeSet,
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};
pub const RETIRED: &str = "지원이 중단된 Proxy입니다. 기존 설정은 읽기 전용입니다.";
const UNKNOWN: &str = "VIP 소유 상태 확인 필요 · 다른 설정은 삭제하지 않습니다. 주소를 확인한 뒤 해제를 재시도하세요.";

#[derive(Clone, Copy)]
pub struct Plan {
    pub ip: Ipv4Addr,
    #[cfg(test)]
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
            #[cfg(test)]
            port: rule.port,
            target: rule.target,
        })
    }
}

// 조회는 기록을 건드리지 않는다. 구버전 앱을 종료한 뒤 명시적 OFF에서만 부재를 대조한다.
pub fn pending(dir: &Path, retry: bool) -> Result<BTreeSet<Ipv4Addr>> {
    let mut pending = BTreeSet::new();
    for entry in fs::read_dir(dir).map_err(|_| UNKNOWN)? {
        let name = entry.map_err(|_| UNKNOWN)?.file_name();
        let name = name.to_string_lossy();
        if let Some(raw) = name
            .strip_prefix("vip-")
            .and_then(|n| n.strip_suffix(".pending"))
        {
            let ip = raw.parse::<Ipv4Addr>().map_err(|_| UNKNOWN)?;
            if raw != ip.to_string() {
                return Err(UNKNOWN.into());
            }
            if !retry || recover(dir, ip).is_err() {
                pending.insert(ip);
            }
        }
    }
    Ok(pending)
}

pub fn retry(dir: &Path, set: &Set) -> Result<()> {
    if let Ok(plan) = Plan::new(set) {
        recover(dir, plan.ip)?;
    }
    Ok(())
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
