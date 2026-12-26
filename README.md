# DevSwitch

DevSwitch는 macOS 메뉴 막대에서 개발 환경을 전환하는 앱입니다. 설정을 **세트**로 저장해 하나씩 켜고 끄거나, 함께 쓰는 세트를 **프로필**로 묶어 한 번에 전환할 수 있습니다.

<img src="docs/images/manager.png" width="63%" alt="v0.2.0 대시보드에서 로컬 개발 프로필의 로컬 API와 테스트 DB가 켜진 모습"> <img src="docs/images/switcher.png" width="35%" alt="메뉴 막대에서 로컬 개발은 적용됨, QA는 일부 적용으로 표시되고 세트 두 개가 켜진 모습">

위 예시에서 **QA**를 누르면 두 프로필이 공유하는 **테스트 DB**는 계속 켜져 있고, **로컬 API**를 **QA API**로 바꿀지 묻습니다. [프로필 만들기와 전환 예시](docs/USAGE.md#프로필과-중요도-색상)에서 직접 설정하는 방법을 확인하세요.

## 기능

| 기능 | 동작 |
| --- | --- |
| **[프로필](docs/USAGE.md#프로필과-중요도-색상)** | 기본 8색이나 RGB·HEX로 중요도를 표시합니다. **끄기**가 표시된 프로필을 다시 누르면 프로필로 켠 세트만 꺼집니다. |
| **[Hosts](docs/USAGE.md#hosts-전환)** | 도메인이 지정한 IP를 가리키도록 `/etc/hosts`에 매핑을 추가합니다. 끄면 해당 세트의 매핑만 제거합니다. |
| **[Environment](docs/USAGE.md#일반-환경변수)** | 현재 로그인 세션의 환경변수를 설정해 새로 실행하는 앱에 전달합니다. [새 zsh 탭](docs/USAGE.md#terminal을-재시작하지-않고-새-탭에-반영하기)에도 적용할 수 있습니다. |
| **[Proxy](docs/USAGE.md#transparent-proxy--ipv4-vip-전환)** | 프로젝트의 접속 주소를 유지하면서 가상 IP(VIP)의 특정 TCP 포트로 들어오는 연결을 다른 IP와 포트로 중계합니다. |
| **[Keychain](docs/USAGE.md#비밀키-등록과-해제)** | macOS 키체인에 비밀번호와 토큰을 등록합니다. v0.2.1부터 교체와 등록 해제 시 Mac에서 본인 인증을 요청합니다. 필요한 앱이 키체인에서 직접 읽습니다. |

## 설치와 실행

[최신 릴리스](https://github.com/orsay9/dev-switch/releases/latest)에서 Apple Silicon용 DMG를 받아 DevSwitch를 응용 프로그램 폴더로 드래그하세요. Apple 공증을 받지 않아 [보안 경고](https://support.apple.com/ko-kr/102445)가 표시될 수 있습니다.

처음 실행하면 대시보드에서 **＋ 새 세트**로 설정을 저장하세요. 함께 전환할 세트가 있으면 **＋ 새 프로필**로 묶으세요. 프로필이 저장된 설정을 열려면 **v0.2.0 이상**이 필요합니다.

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
