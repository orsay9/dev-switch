use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, net::IpAddr, path::Path};

// 정상 표본은 umask와 무관하게 소유자만 쓰게 만든다. 기존 파일 모드는 바꾸지 않는다.
#[cfg(any(test, feature = "smoke"))]
pub(crate) fn write_fixture(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    fs::File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?
        .write_all(bytes.as_ref())
}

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

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    version: u32,
    pub sets: Vec<Set>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<Profile>,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub set_ids: Vec<String>,
    pub color: Option<String>,
}

impl Profile {
    fn validate(&self, config: &Config) -> Result<()> {
        if self.name.trim().is_empty() || self.id.trim().is_empty() || self.set_ids.is_empty() {
            return Err("프로필 이름과 세트를 하나 이상 지정하세요.".into());
        }
        if let Some(color) = &self.color {
            if color.len() != 7
                || !color.starts_with('#')
                || !color[1..].bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err("색상은 #RRGGBB 형식으로 입력하세요.".into());
            }
        }
        let mut ids = std::collections::HashSet::new();
        let mut hosts = std::collections::HashSet::new();
        let mut keys = std::collections::HashSet::new();
        let mut proxies = Vec::new();
        for id in &self.set_ids {
            if !ids.insert(id) {
                return Err("프로필에 같은 세트를 두 번 넣을 수 없습니다.".into());
            }
            let set = config.sets.iter().find(|s| s.id == *id).ok_or_else(|| {
                format!("‘{}’ 프로필에서 참조 중인 세트를 확인하세요.", self.name)
            })?;
            let conflict = match &set.data {
                Data::Hosts { .. } => set.host_aliases()?.into_keys().any(|k| !hosts.insert(k)),
                Data::Environment { .. } if !set.locked() => {
                    set.variables()?.into_keys().any(|k| !keys.insert(k))
                }
                Data::Proxy { .. } => {
                    let plan = crate::proxy::Plan::new(set)?;
                    let overlap = proxies.iter().any(|other| plan.overlaps(*other));
                    proxies.push(plan);
                    overlap
                }
                _ => return Err("관리 전용 세트는 프로필에 포함할 수 없습니다.".into()),
            };
            if conflict {
                return Err(format!(
                    "‘{}’ 프로필 안에서 ‘{}’ 세트가 다른 세트와 충돌합니다.",
                    self.name, set.name
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct Set {
    #[serde(
        default,
        rename = "restoreOnQuit",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub restore_on_quit: bool,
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
    // 편집 요청 전용. 수정·복제할 원본 세트의 평문을 Rust에서 채운 뒤 검증한다.
    #[serde(rename = "keepPlain", skip_serializing)]
    KeepPlain {
        key: String,
    },
    Keychain(Secret),
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Secret {
    pub key: String,
    pub secret_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    // 필드가 없는 등록은 v0.2.1의 고정 서비스 주소다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<SecretFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_ref: Option<String>,
}
#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretFormat {
    Named,
}

pub fn valid_metadata(value: &str) -> bool {
    !value.trim().is_empty()
        && !value.chars().any(|c| {
            c.is_control()
                || matches!(c,'\u{2028}'|'\u{2029}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}

#[derive(Debug, PartialEq)]
pub enum Vip {
    Ip(IpAddr),
    Domain(String),
}

#[derive(Debug, PartialEq)]
pub struct ProxyRule<'a> {
    pub program: Option<&'a str>,
    pub vip: Vip,
    pub port: u16,
    pub target: std::net::SocketAddr,
}

pub fn valid_variable_name(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .enumerate()
            .all(|(i, c)| c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
}

impl Set {
    pub fn locked(&self) -> bool {
        matches!(&self.data, Data::Environment{variables} if variables.iter().any(|v| matches!(v,Variable::Keychain(_))))
    }

    pub fn proxy_rule(&self) -> Result<ProxyRule<'_>> {
        let Data::Proxy {
            all_programs,
            program,
            vip,
            port,
            target,
        } = &self.data
        else {
            return Err("이전 프로그램 한정 규칙은 저장만 가능합니다.".into());
        };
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
        let vip = if let Ok(ip) = vip.parse::<IpAddr>() {
            let canonical = ip.to_canonical();
            if !unicast(canonical) || (canonical == dest && *port == target.port()) {
                return Err("원본 VIP와 대상 주소를 확인하세요.".into());
            }
            // IPv4로 매핑된 IPv6 원본도 저장 전용이다.
            Vip::Ip(ip)
        } else {
            Vip::Domain(hostname(vip).ok_or("원본 VIP는 IP 또는 도메인으로 입력하세요.")?)
        };
        Ok(ProxyRule {
            program: (!all_programs).then_some(program.as_str()),
            vip,
            port: *port,
            target: std::net::SocketAddr::new(dest, target.port()),
        })
    }

    pub fn plain_value(&self, key: &str) -> Result<&str> {
        if let Data::Environment { variables } = &self.data {
            for v in variables {
                if let Variable::Plain { key: saved, value } = v {
                    if key == saved {
                        return Ok(value);
                    }
                }
            }
        }
        Err("저장된 일반 변수를 찾을 수 없습니다.".into())
    }

    pub fn variables(&self) -> Result<BTreeMap<&str, &Variable>> {
        let Data::Environment { variables } = &self.data else {
            return Err("Mac 세션은 일반 환경변수만 지원합니다.".into());
        };
        let mut entries = BTreeMap::new();
        for variable in variables {
            let (key, value) = match variable {
                Variable::Plain { key, value } => (key, value.as_str()),
                Variable::Keychain(s) if !s.secret_ref.is_empty() => {
                    if !valid_metadata(&s.key) {
                        return Err(
                            "비밀키 이름에 공백만 입력하거나 제어 문자를 사용할 수 없습니다."
                                .into(),
                        );
                    }
                    if s.account.as_deref().is_some_and(|a| !valid_metadata(a)) {
                        return Err("저장된 Keychain 계정 정보를 확인하세요.".into());
                    }
                    (&s.key, "")
                }
                Variable::KeepPlain { .. } => return Err("일반 변수 값이 없습니다.".into()),
                _ => return Err("인증 정보 참조가 없습니다.".into()),
            };
            if (matches!(variable, Variable::Plain { .. }) && !valid_variable_name(key))
                || value.contains('\0')
            {
                return Err("변수 이름은 영문 또는 _로 시작하고 영숫자와 _만 허용합니다. NUL은 사용할 수 없습니다.".into());
            }
            if entries.insert(key.as_str(), variable).is_some() {
                return Err("환경변수 키가 중복됩니다.".into());
            }
        }
        if entries.is_empty() {
            return Err("항목을 하나 이상 입력하세요.".into());
        }
        Ok(entries)
    }

    pub fn host_aliases(&self) -> Result<BTreeMap<String, IpAddr>> {
        let Data::Hosts { content } = &self.data else {
            return Err("Hosts 세트를 선택하세요.".into());
        };
        let mut entries = BTreeMap::new();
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
                let name = hostname(alias).ok_or_else(|| error("호스트 이름을 확인하세요."))?;
                if entries.insert(name, ip).is_some() {
                    return Err(error("중복된 호스트 이름입니다."));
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
            if set.restore_on_quit
                && (set.locked()
                    || !matches!(set.data, Data::Hosts { .. } | Data::Environment { .. }))
            {
                return Err(
                    "종료 시 복원은 Hosts와 일반 환경변수 세트만 선택할 수 있습니다.".into(),
                );
            }
            match set.data {
                Data::Proxy { .. } => {
                    set.proxy_rule()?;
                }
                Data::Environment { .. } => {
                    set.variables()?;
                }
                Data::Hosts { .. } => {
                    set.host_aliases()?;
                }
                Data::RetiredTcp { .. } => {}
            }
        }
        let mut profile_names = std::collections::HashSet::new();
        for profile in &self.profiles {
            if !ids.insert(&profile.id) || !profile_names.insert(profile.name.trim()) {
                return Err("프로필 이름이나 ID가 중복됩니다.".into());
            }
            profile.validate(self)?;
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
