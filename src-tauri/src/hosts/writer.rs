use super::*;
use std::{
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const SCRIPT: &str = include_str!("replace.pl");
const FAILED: &str = "권한 작업 실패 · 시스템 상태를 확인하세요.";
pub(super) const DISCONNECTED: &str =
    "Hosts 인증 연결 종료 · 적용 상태를 확인하고 다시 시도하세요.";

// 한 세션의 Hosts가 보유하므로 창을 닫아도 인증은 유지된다.
#[derive(Clone, Default)]
pub struct Authorization(Arc<Mutex<Option<Helper>>>);

pub(crate) struct Helper {
    socket: UnixStream,
    child: Child,
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
        // 연결을 닫은 뒤 osascript의 정상 종료를 잠시 기다린다.
        if let Ok(None) = self.child.try_wait() {
            for _ in 0..20 {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn reply(socket: &mut UnixStream) -> io::Result<u8> {
    let mut byte = [0];
    socket.read_exact(&mut byte)?;
    Ok(byte[0])
}

fn trusted(socket: &UnixStream) -> bool {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: 연결된 소켓의 유효한 fd와 uid_t/gid_t 출력 버퍼.
    let result = unsafe { libc::getpeereid(socket.as_raw_fd(), &mut uid, &mut gid) };
    #[cfg(any(test, feature = "smoke"))]
    let expected = unsafe { libc::geteuid() };
    #[cfg(not(any(test, feature = "smoke")))]
    let expected = 0;
    result == 0 && uid == expected
}

fn connect(listener: &UnixListener, child: &mut Child) -> Result<UnixStream> {
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        if child.try_wait().map_err(|_| FAILED)?.is_some() {
            let mut output = String::new();
            child
                .stdout
                .take()
                .unwrap()
                .read_to_string(&mut output)
                .map_err(|_| FAILED)?;
            return Err(if output.trim() == "cancel" {
                "관리자 인증을 취소했습니다."
            } else {
                FAILED
            }
            .into());
        }
        if Instant::now() > deadline {
            return Err("관리자 인증 시간이 초과됐습니다.".into());
        }
        match listener.accept() {
            Ok((mut socket, _)) if trusted(&socket) => {
                socket.set_nonblocking(false).map_err(|_| FAILED)?;
                socket
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .map_err(|_| FAILED)?;
                socket
                    .set_write_timeout(Some(Duration::from_secs(10)))
                    .map_err(|_| FAILED)?;
                if reply(&mut socket).ok() == Some(b'R') {
                    return Ok(socket);
                }
                return Err(FAILED.into());
            }
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(40))
            }
            Err(_) => return Err(FAILED.into()),
        }
    }
}

impl Hosts {
    fn start_helper(&self) -> Result<Helper> {
        #[cfg(any(test, feature = "smoke"))]
        let (source, authorization) = {
            // 테스트 바이너리에는 관리자 인증 경로가 없다.
            let dir = self
                .path
                .parent()
                .unwrap()
                .canonicalize()
                .map_err(|_| FAILED)?;
            let path = dir.to_str().ok_or(FAILED)?;
            if !dir.starts_with(std::env::temp_dir().canonicalize().map_err(|_| FAILED)?)
                || path.contains(['\'', '\\', '\n'])
            {
                return Err(FAILED.into());
            }
            (
                SCRIPT
                    .replace("'/private/etc'", &format!("'{path}'"))
                    .replace("$dir/hosts", "$dir/mock-hosts")
                    // 임시 파일 교체까지 완료한 뒤 백업 정리 실패를 재현한다.
                    .replace(
                        r#"unlink("$vault/previous")"#,
                        r#"die if -e "$dir/mock-keep-backup"; unlink("$vault/previous")"#,
                    ),
                "",
            )
        };
        #[cfg(not(any(test, feature = "smoke")))]
        let (source, authorization) = (
            SCRIPT.to_owned(),
            " with administrator privileges with prompt \"DevSwitch: 앱 종료까지 시스템 Hosts 변경 허용\"",
        );
        #[cfg(test)]
        let source = source.replace(
            "my $ok=eval { replace_block(@request); 1 };",
            r#"if (-e "$dir/mock-delay") {
                shutdown($peer,1) or die;
                for (1..500) {
                    last unless -e "$dir/mock-delay";
                    select(undef,undef,undef,0.01);
                }
                die if -e "$dir/mock-delay";
            }
            my $ok=eval { replace_block(@request); 1 };"#,
        );
        Helper::launch(&source, authorization)
    }
}

#[cfg(test)]
impl Helper {
    pub(crate) fn finish_requests(&self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Write);
    }

    pub(crate) fn exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    #[cfg(test)]
    pub(crate) fn delayed_alias(delay: &str) -> Result<Self> {
        let helper = Self::launch(
            &include_str!("../proxy/alias.pl").replace("# COMMANDS", delay),
            "",
        )?;
        helper
            .socket
            .set_read_timeout(Some(Duration::from_millis(80)))
            .unwrap();
        Ok(helper)
    }

    pub(crate) fn alias_helper() -> Result<Self> {
        crate::proxy::AUTH_CALLS.set(crate::proxy::AUTH_CALLS.get() + 1);
        let (commands, auth) = (
            "my %fake; sub present { $fake{$_[0]} // 0 } sub change { $fake{$_[0]}=$_[1]; }",
            "",
        );
        let source = include_str!("../proxy/alias.pl").replace("# COMMANDS", commands);
        Self::launch(&source, auth)
    }

    pub(crate) fn request(&self, line: &str) -> io::Result<u8> {
        let mut socket = &self.socket;
        socket.write_all(line.as_bytes())?;
        let mut byte = [0];
        socket.read_exact(&mut byte)?;
        Ok(byte[0])
    }
}
impl Helper {
    fn launch(source: &str, authorization: &str) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("devswitch-")
            .rand_bytes(20)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .map_err(|_| FAILED)?;
        let path = dir.path().join("ipc");
        let listener = UnixListener::bind(&path).map_err(|_| FAILED)?;
        listener.set_nonblocking(true).map_err(|_| FAILED)?;
        // 셸에는 내장 프로그램과 임시 소켓 위치, 앱 PID만 전달한다.
        let literal = source
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\" & linefeed & \"");
        let script = format!(
            r#"set programText to "{literal}"
set cmd to "/usr/bin/perl -T -e " & quoted form of programText & " -- " & quoted form of "{}" & " {}"
try
    do shell script cmd{authorization}
    return "ok"
on error number codeNumber
    if codeNumber is -128 then return "cancel"
    return "failed"
end try"#,
            path.display(),
            std::process::id()
        );
        let mut child = Command::new("/usr/bin/osascript")
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| FAILED)?;
        let result = child
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .map_err(|_| FAILED.to_string());
        match result.and_then(|_| connect(&listener, &mut child)) {
            Ok(socket) => Ok(Helper { socket, child }),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    }
}

impl Hosts {
    pub(super) fn permissions(&self) -> Result<(i32, [u8; 32])> {
        let mut data = [0; 36];
        self.exchange("permissions\n", &mut data)?;
        let pid = i32::from_be_bytes(data[..4].try_into().unwrap());
        if pid <= 1 {
            return Err(FAILED.into());
        }
        Ok((pid, data[4..].try_into().unwrap()))
    }

    pub(super) fn verify(&self, before: &[u8], permissions: Option<&[u8; 32]>) -> Result<()> {
        let expected = permissions.map_or_else(|| "legacy".into(), |hash| hex(hash));
        self.exchange(&format!("verify {} {expected}\n", digest(before)), &mut [])
            .map_err(|reason| format!("{reason} · {VERIFY}"))
    }

    pub(super) fn write(
        &self,
        before: &[u8],
        range: Range<usize>,
        block: &str,
        ticket: &(i32, [u8; 32]),
    ) -> Result<()> {
        let request = format!(
            "{} {} {} {} {} {}\n",
            ticket.0,
            digest(before),
            hex(&ticket.1),
            range.start,
            range.len(),
            hex(block.as_bytes())
        );
        self.exchange(&request, &mut [])
    }

    fn exchange(&self, request: &str, payload: &mut [u8]) -> Result<()> {
        #[cfg(test)]
        self.requests.set(self.requests.get() + 1);
        #[cfg(feature = "smoke")]
        crate::smoke::mock_authorization(self.path.parent().unwrap())?;
        let mut slot = self.auth.0.lock().map_err(|_| DISCONNECTED)?;
        // 쓰기 전만 재연결한다. 결과가 불명확한 변경을 자동 재전송하지 않는다.
        if let Some(helper) = slot.as_mut() {
            if helper
                .socket
                .write_all(b"ping\n")
                .and_then(|_| reply(&mut helper.socket))
                .ok()
                != Some(b'R')
            {
                *slot = None;
            }
        }
        if slot.is_none() {
            #[cfg(test)]
            if self.cancel {
                return Err("인증 취소".into());
            }
            *slot = Some(self.start_helper()?);
        }
        let socket = &mut slot.as_mut().unwrap().socket;
        match socket
            .write_all(request.as_bytes())
            .and_then(|_| reply(socket))
        {
            Ok(b'Y') if socket.read_exact(payload).is_ok() => Ok(()),
            Ok(b'N') => Err(FAILED.into()),
            _ => {
                *slot = None;
                Err(DISCONNECTED.into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helper_rejects_invalid_bodies_before_backup() {
        let dir = tempfile::tempdir().unwrap();
        let h = Hosts::open(dir.path()).unwrap();
        let original = h.read().unwrap();
        for body in [
            "bad ip",
            "127.0.0.1 bad/host",
            "# END DEVSWITCH\n# BEGIN DEVSWITCH",
        ] {
            let block = format!("\n{BEGIN}{body}\n{END}");
            assert!(h
                .write(
                    &original,
                    original.len()..original.len(),
                    &block,
                    &h.permissions().unwrap()
                )
                .is_err());
            assert_eq!(h.read().unwrap(), original);
            assert!(!dir.path().join(".devswitch-backup").exists());
        }
    }

    #[test]
    fn vip_helper_limits_addresses_and_operations() {
        for invalid in [
            "add 127.0.0.1",
            "add 169.254.1.2",
            "add 192.0.2.256",
            "add 192.0.2.01",
            "add 192.0.2.1 extra",
            "flush",
        ] {
            let helper = Helper::alias_helper().unwrap();
            assert!(helper.request(&format!("{invalid}\n")).is_err());
        }
        let helper = Helper::alias_helper().unwrap();
        assert_eq!(helper.request("check 192.0.2.1\n").unwrap(), b'N');
        assert_eq!(helper.request("add 192.0.2.1\n").unwrap(), b'Y');
        assert_eq!(helper.request("del 192.0.2.1\n").unwrap(), b'Y');
    }

    #[test]
    fn connection_loss_exits_helper_and_requires_new_authorization() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = Hosts::open(dir.path()).unwrap();
        let mut helper = h.start_helper().unwrap();
        helper.socket.shutdown(std::net::Shutdown::Both).unwrap();
        let deadline = Instant::now() + Duration::from_secs(4);
        while helper.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(20));
        }
        *h.auth.0.lock().unwrap() = Some(helper);
        h.cancel = true;
        let original = h.read().unwrap();
        assert!(h
            .write(&original, original.len()..original.len(), "", &(2, [0; 32]))
            .unwrap_err()
            .contains("취소"));
        assert_eq!(h.read().unwrap(), original);
    }
}
