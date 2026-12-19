// launchctl 출력에는 미등록과 빈 값의 구분에 필요한 마지막 개행이 있다.
use crate::config::Result;

pub trait Environment {
    fn session(&self) -> Result<String>;
    fn read(&self, key: &str) -> Result<Option<String>>;
    fn write(&self, key: &str, value: Option<&str>) -> Result<()>;
}

#[cfg(any(not(feature = "smoke"), test))]
pub use mac::Launchctl;

#[cfg(any(not(feature = "smoke"), test))]
mod mac {
    use super::*;
    use std::process::Command;
    #[derive(Default)]
    pub struct Launchctl {
        _private: (),
    }

    fn output(bin: &str, args: &[&str]) -> Result<Vec<u8>> {
        let out = Command::new(bin)
            .args(args)
            .output()
            .map_err(|_| "세션 명령 실행 실패")?;
        if !out.status.success() || !out.stderr.is_empty() {
            return Err("세션 명령 실패 · 접근 권한을 확인하세요.".into());
        }
        Ok(out.stdout)
    }

    fn decode(mut bytes: Vec<u8>) -> Result<Option<String>> {
        if bytes.is_empty() {
            return Ok(None);
        }
        if bytes.pop() != Some(b'\n') {
            return Err("환경변수 응답을 구분할 수 없습니다.".into());
        }
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| "기존 값의 형식을 보호할 수 없습니다.".into())
    }

    #[link(name = "Security", kind = "framework")]
    extern "C" {
        fn SessionGetInfo(caller: u32, session: *mut u32, attributes: *mut u32) -> i32;
    }

    impl Environment for Launchctl {
        fn session(&self) -> Result<String> {
            let mut id = 0;
            let mut flags = 0;
            // Security/AuthSession.h: callerSecuritySession과 유효한 두 출력 포인터.
            let status = unsafe { SessionGetInfo(u32::MAX, &mut id, &mut flags) };
            if status != 0
                || id == 0
                || flags & 0x10 == 0
                || output("/bin/launchctl", &["managername"])? != b"Aqua\n"
            {
                return Err("Mac 로그인 세션을 확인하지 못했습니다.".into());
            }
            let boot = decode(output("/usr/sbin/sysctl", &["-n", "kern.bootsessionuuid"])?)?
                .filter(|s| s.len() == 36)
                .ok_or("부팅 세션을 확인하지 못했습니다.")?;
            Ok(format!("{boot}:{id}"))
        }
        fn read(&self, key: &str) -> Result<Option<String>> {
            decode(output("/bin/launchctl", &["getenv", key])?)
        }
        fn write(&self, key: &str, value: Option<&str>) -> Result<()> {
            match value {
                Some(v) => output("/bin/launchctl", &["setenv", key, v])?,
                None => output("/bin/launchctl", &["unsetenv", key])?,
            };
            Ok(())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn byte_exact() {
            assert_eq!(decode(vec![]).unwrap(), None);
            assert_eq!(decode(vec![10]).unwrap(), Some(String::new()));
            assert_eq!(decode(b" x $1 \n\n".to_vec()).unwrap().unwrap(), " x $1 \n");
            assert!(decode(b"invalid".to_vec()).is_err());
        }
    }
}
