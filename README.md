# DevSwitch

DevSwitch는 개발용 설정을 세트로 저장하고 macOS 메뉴 막대에서 필요한 세트만 켜고 끄는 앱입니다. 예를 들어 `api.example.test`를 `127.0.0.1`에 연결해 두고, 로컬 API를 테스트할 때만 해당 매핑을 켤 수 있습니다.

## 기능

| 기능 | 동작 |
| --- | --- |
| **[프로필](docs/USAGE.md#프로필과-중요도-색상)** | 함께 쓰는 세트를 묶어 메뉴 막대에서 한 번에 전환합니다. 기본 8색이나 직접 입력한 RGB·HEX로 프로필을 구분합니다. |
| **Hosts** | 도메인이 지정한 IP를 가리키도록 `/etc/hosts`에 매핑을 추가합니다. 끄면 해당 세트의 매핑만 제거합니다. |
| **Environment** | 현재 로그인 세션의 환경변수를 설정해 새로 실행하는 앱에 전달합니다. 새 zsh 탭에도 적용할 수 있습니다. |
| **Proxy** | 프로젝트의 접속 주소를 유지하면서 가상 IP(VIP)의 특정 TCP 포트로 들어오는 연결을 다른 IP와 포트로 중계합니다. |
| **Keychain** | macOS 키체인에 비밀번호와 토큰을 등록하고 교체하거나 삭제합니다. 필요한 앱이 키체인에서 직접 읽습니다. |

<img src="docs/images/manager.png" width="63%" alt="DevSwitch 대시보드"> <img src="docs/images/switcher.png" width="35%" alt="메뉴 막대 전환 창">

## 설치와 실행

[최신 릴리스](https://github.com/orsay9/dev-switch/releases/latest)에서 Apple Silicon용 DMG를 받아 DevSwitch를 응용 프로그램 폴더로 드래그하세요. Apple 공증을 받지 않아 [보안 경고](https://support.apple.com/ko-kr/102445)가 표시될 수 있습니다.

**직접 빌드**하려면 Xcode Command Line Tools, Rust stable과 Cargo, Node.js 22.12 이상과 npm을 설치한 뒤 저장소 루트에서 실행하세요.

```sh
npm ci && npm run build:mac
```

**이 Mac에서 계속 사용하는 경우** 아래 명령으로 복사하고 실행하세요. 기존 앱이 있다면 먼저 메뉴 막대에서 **종료**한 뒤 다른 폴더로 옮겨 두세요.

```sh
ditto src-tauri/target/release/bundle/macos/DevSwitch.app /Applications/DevSwitch.app &&
  open /Applications/DevSwitch.app
```

설치 후 `npm run clean`으로 [빌드 산출물과 캐시](docs/DEVELOPMENT.md#빌드-산출물-정리)를 지울 수 있습니다. 설치한 앱과 설정은 유지됩니다.

## 사용 전 확인

- Hosts와 Proxy는 Mac 전체에 적용되며 관리자 인증이 필요합니다. Proxy를 켜면 VIP 전체가 로컬 주소가 되므로 전용 IPv4 주소만 사용하세요.
- 일반 환경변수는 평문으로 저장되며 명령 인자에도 노출될 수 있습니다. Keychain에 보관한 값은 환경변수로 자동 전달되지 않습니다.
- **종료**하면 Proxy만 꺼집니다. Hosts와 환경변수도 복원하려면 종료 전에 **모두 끄기**를 누르세요.

[사용 가이드](docs/USAGE.md) · [아키텍처](docs/ARCHITECTURE.md) · [개발 및 검증](docs/DEVELOPMENT.md)
