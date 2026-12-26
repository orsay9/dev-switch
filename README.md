# DevSwitch

macOS 메뉴 막대에서 개발용 Hosts, 환경변수, TCP 프록시 설정을 전환하고 Keychain 항목을 관리하는 앱입니다.

<img src="docs/images/manager.png" width="63%" alt="DevSwitch 대시보드"> <img src="docs/images/switcher.png" width="35%" alt="메뉴 막대 전환 창">

## 기능

대시보드에서 설정을 세트로 저장하고 메뉴 막대에서 개별 세트를 켜거나 끕니다.

| 기능 | 동작 |
| --- | --- |
| Hosts | `/etc/hosts`의 DevSwitch 관리 구간에 도메인과 IP 매핑을 추가하거나 제거합니다. |
| Environment | `launchctl`로 현재 로그인 세션의 환경변수를 설정합니다. 새 zsh 탭 연동은 선택 사항입니다. |
| Proxy | 루프백 인터페이스에 임시 IPv4 주소를 추가하고 지정한 TCP 포트의 연결을 다른 IP와 포트로 중계합니다. |
| Keychain | 비밀값을 등록·교체·삭제합니다. 별도 스위치는 없으며, 필요한 앱이 키체인에서 직접 읽습니다. |

**Proxy는 다른 용도로 쓰지 않는 전용 VIP에만 사용해야 합니다.** 원본 포트는 1024 이상이어야 합니다. 중계 대상은 TCP 포트 하나지만 원본 IP 전체가 로컬 주소가 되므로 다른 앱과 포트, UDP 통신에도 영향을 줄 수 있습니다.

## 설치와 실행

빌드 환경: macOS, Xcode Command Line Tools, Rust stable, Cargo, Node.js 22.12 이상, npm

```sh
npm ci
npm run build:mac
open src-tauri/target/release/bundle/macos/DevSwitch.app
```

`build:mac`은 로컬용 앱 번들에 ad-hoc 서명하고 무결성을 검증합니다. Apple 공증은 포함하지 않습니다.

**이 Mac에서 계속 사용하는 경우** 신뢰하는 버전의 소스로 위 명령을 실행하면 매번 DMG를 내려받을 필요가 없습니다. 기존 앱을 교체하려면 편집 내용을 저장하고 메뉴 막대에서 **종료**한 뒤 Finder에서 `src-tauri/target/release/bundle/macos/DevSwitch.app`만 응용 프로그램 폴더에 복사합니다. 설정 폴더는 그대로 둡니다. 종료 시 Proxy 연결이 끊기므로 필요한 세트는 다시 켜 주세요.

**GitHub에서 설치하는 경우** [릴리스](https://github.com/orsay9/dev-switch/releases)의 Apple Silicon용 DMG를 사용합니다. 공증되지 않은 다운로드에는 [macOS 보안 경고](https://support.apple.com/ko-kr/102445)가 표시될 수 있습니다. 로컬 빌드도 모든 보안 확인을 면제받지는 않습니다.

## 권한과 데이터

- Hosts와 Proxy는 Mac 전체에 적용되며, 앱 실행 후 각각 처음 변경할 때 관리자 인증이 필요합니다.
- **종료**하면 Proxy만 해제됩니다. Hosts와 환경변수까지 복원하려면 종료 전에 **모두 끄기**를 사용합니다. Keychain 항목은 두 경우 모두 유지됩니다.
- 일반 환경변수와 네트워크 설정은 로컬 JSON에 평문으로 저장됩니다. Environment는 키 이름이나 값으로 인증 정보를 판별하지 않습니다. 적용할 때 값이 명령 인자에도 노출될 수 있어 토큰과 비밀번호는 Keychain 보관을 권장합니다.

## 구현

Tauri 2와 TypeScript로 구성한 대시보드와 메뉴 막대 창이 하나의 Rust 세션을 공유합니다. Rust는 변경 요청을 순서대로 처리하고, 적용 결과를 확인해 두 화면을 갱신합니다. TCP 중계에는 Tokio를 사용합니다.

[사용 가이드](docs/USAGE.md) · [아키텍처](docs/ARCHITECTURE.md) · [개발 및 검증](docs/DEVELOPMENT.md)
