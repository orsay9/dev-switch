use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, net::IpAddr, path::Path};

pub type Result<T> = std::result::Result<T, String>;
// Check the opened descriptor, not just the pathname. Never follow a substituted link.
pub(crate) fn read_state(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::{
        io::{self, Read},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let mut file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o022 != 0
        || meta.uid() != unsafe { libc::geteuid() }
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub type Entries = BTreeMap<String, String>;
#[cfg(test)]
const SAMPLE: &str = include_str!("switching/fixture.json");

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    version: u32,
    pub sets: Vec<Set>,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct Set {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub data: Data,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Data {
    Proxy {
        #[serde(default, rename = "allPrograms")]
        all_programs: bool,
        program: String,
        vip: String,
        port: u16,
        target: std::net::SocketAddr,
    },
    // Preserve drafts from the experimental build when unrelated settings are saved.
    #[serde(rename = "tcp")]
    RetiredTcp {
        port: u16,
        target: std::net::SocketAddr,
    },
    Hosts {
        content: String,
    },
    Environment {
        variables: Vec<Variable>,
    },
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "source", rename_all = "lowercase", deny_unknown_fields)]
pub enum Variable {
    Plain {
        key: String,
        value: String,
    },
    Keychain {
        key: String,
        #[serde(rename = "secretRef")]
        secret_ref: String,
    },
}

impl Set {
    pub fn locked(&self) -> bool {
        matches!(&self.data, Data::Environment{variables} if variables.iter().any(|v| matches!(v,Variable::Keychain{..})))
    }

    pub fn entries(&self) -> Result<Entries> {
        let mut entries = Entries::new();
        match &self.data {
            Data::Proxy {
                all_programs,
                program,
                vip,
                port,
                target,
            } => {
                if (*all_programs && !program.is_empty())
                    || (!all_programs && program.trim().is_empty())
                    || program.contains(['*', '?', '/', ':'])
                    || program.chars().any(char::is_control)
                {
                    return Err("대상 프로그램의 정확한 서명 식별자를 입력하세요.".into());
                }
                if *port == 0 || target.port() == 0 {
                    return Err("포트는 1~65535입니다.".into());
                }
                let dest = target.ip().to_canonical();
                if !unicast(dest) {
                    return Err("대상은 단일 호스트 IP로 지정하세요.".into());
                }
                let host = if let Ok(ip) = vip.parse::<IpAddr>() {
                    let ip = ip.to_canonical();
                    if !unicast(ip) || (ip == dest && *port == target.port()) {
                        return Err("원본 VIP와 대상 주소를 확인하세요.".into());
                    }
                    ip.to_string()
                } else {
                    hostname(vip).ok_or("원본 VIP는 IP 또는 도메인으로 입력하세요.")?
                };
                let scope = if *all_programs { "*" } else { program.as_str() };
                entries.insert(format!("proxy:{scope}:{host}:{port}"), target.to_string());
            }
            Data::RetiredTcp { .. } => return Err("지원이 종료된 설정입니다.".into()),
            Data::Environment { variables } => {
                for variable in variables {
                    let (key, value) = match variable {
                        Variable::Plain { key, value } => (key, value.as_str()),
                        Variable::Keychain { key, secret_ref } if !secret_ref.is_empty() => {
                            (key, "")
                        }
                        _ => return Err("인증 정보 참조가 없습니다.".into()),
                    };
                    if key.is_empty()
                        || !key.bytes().enumerate().all(|(i, c)| {
                            c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit())
                        })
                        || value.contains('\0')
                    {
                        return Err("변수 이름은 영문 또는 _로 시작하고 영숫자와 _만 허용합니다. NUL은 사용할 수 없습니다.".into());
                    }
                    if entries.insert(format!("env:{key}"), value.into()).is_some() {
                        return Err("환경변수 키가 중복됩니다.".into());
                    }
                }
            }
            Data::Hosts { content } => {
                for (i, line) in content.lines().enumerate() {
                    let error = |reason: &str| format!("{}행: {reason}", i + 1);
                    if line.contains('\r')
                        || line
                            .split('#')
                            .next()
                            .unwrap()
                            .chars()
                            .any(|c| c.is_whitespace() && !matches!(c, ' ' | '\t'))
                    {
                        return Err(error(
                            "공백과 탭으로 구분하고 LF 또는 CRLF로 줄을 바꾸세요.",
                        ));
                    }
                    let normalized = line
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_ascii_uppercase();
                    if normalized.contains("BEGIN DEVSWITCH")
                        || normalized.contains("END DEVSWITCH")
                        || line.contains('\0')
                    {
                        return Err(error("관리 마커와 NUL은 허용하지 않습니다."));
                    }
                    let mut fields = line
                        .split('#')
                        .next()
                        .unwrap_or_default()
                        .split_whitespace();
                    let Some(address) = fields.next() else {
                        continue;
                    };
                    let ip = address
                        .parse::<IpAddr>()
                        .map_err(|_| error("IP 주소를 확인하세요."))?;
                    if fields.clone().next().is_none() {
                        return Err(error("호스트 이름이 필요합니다."));
                    }
                    for alias in fields {
                        let name =
                            hostname(alias).ok_or_else(|| error("호스트 이름을 확인하세요."))?;
                        if entries
                            .insert(format!("host:{name}"), ip.to_string())
                            .is_some()
                        {
                            return Err(error("중복된 호스트 이름입니다."));
                        }
                    }
                }
            }
        }
        if entries.is_empty() {
            return Err("항목을 하나 이상 입력하세요.".into());
        }
        Ok(entries)
    }
}

fn unicast(ip: IpAddr) -> bool {
    !ip.is_unspecified() && !ip.is_multicast() && !matches!(ip, IpAddr::V4(v) if v.is_broadcast())
}

fn hostname(value: &str) -> Option<String> {
    let name = value
        .strip_suffix('.')
        .unwrap_or(value)
        .to_ascii_lowercase();
    if name.len() > 253
        || name.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        || name.split('.').any(|s| {
            s.is_empty()
                || s.len() > 63
                || s.starts_with('-')
                || s.ends_with('-')
                || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return None;
    }
    Some(name)
}

impl Config {
    // Move only an existing visible set. Keep active IDs and hidden legacy data intact.
    pub fn move_set(&mut self, path: &Path, id: &str, to: &str) -> Result<()> {
        let position = |key: &str| {
            self.sets
                .iter()
                .position(|s| s.id == key && !matches!(s.data, Data::RetiredTcp { .. }))
                .ok_or("세트 목록이 변경됐습니다.")
        };
        let (from, target) = (position(id)?, position(to)?);
        if from == target {
            return Ok(());
        }
        let mut next = self.clone();
        let item = next.sets.remove(from);
        next.sets.insert(target, item);
        if Self::read(path).map_err(|_| "설정 읽기 실패")? != *self {
            return Err("외부에서 설정이 변경됐습니다. 앱을 다시 시작하세요.".into());
        }
        next.store(path)?;
        *self = next;
        Ok(())
    }

    #[cfg(test)]
    pub fn load(path: &Path) -> Result<Self> {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let sample = Self::parse(SAMPLE)?;
                sample.store(path)?;
                return Ok(sample);
            }
            Err(_) => {
                return Err("데모 설정을 읽지 못했습니다. 파일 접근 권한을 확인하세요.".into())
            }
        };
        Self::parse(&raw)
    }

    pub fn read(path: &Path) -> std::io::Result<Self> {
        let raw = read_state(path)?;
        let text = std::str::from_utf8(&raw).map_err(|_| std::io::ErrorKind::InvalidData)?;
        Self::parse(text).map_err(|_| std::io::ErrorKind::InvalidData.into())
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let config: Self = serde_json::from_str(raw)
            .map_err(|_| "설정 형식이 잘못되었습니다. 원본을 확인하세요.")?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.version != 1 {
            return Err("지원하지 않는 설정 버전입니다.".into());
        }
        let mut ids = std::collections::HashSet::new();
        for set in &self.sets {
            if set.id.trim().is_empty() || !ids.insert(&set.id) {
                return Err("세트 ID가 없거나 중복됩니다.".into());
            }
            if set.name.trim().is_empty() {
                return Err("세트 이름을 입력하세요.".into());
            }
            if !matches!(set.data, Data::RetiredTcp { .. }) {
                set.entries()?;
            }
        }
        Ok(())
    }

    pub fn store(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let write = || -> std::io::Result<()> {
            let dir = path.parent().unwrap();
            fs::create_dir_all(dir)?;
            let file = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer_pretty(file.as_file(), self)?;
            file.as_file().sync_all()?;
            file.persist(path)?;
            Ok(())
        };
        write().map_err(|_| "설정을 저장하지 못했습니다. 디스크와 권한을 확인하세요.".into())
    }
}
