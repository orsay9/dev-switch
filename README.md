# DevSwitch

macOS 메뉴 막대에서 Hosts, 환경변수, TCP 프록시를 세트별로 켜고 끕니다. 비밀번호와 토큰은 Keychain에 따로 보관할 수 있습니다.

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

- Hosts와 Proxy는 Mac 전체에 적용되며 관리자 인증이 필요합니다. Proxy에는 다른 용도로 쓰지 않는 전용 VIP만 사용하세요.
- 일반 환경변수는 평문으로 저장되며 명령 인자에도 노출될 수 있습니다. Keychain에 보관한 값은 환경변수로 자동 전달되지 않습니다.
- **종료**하면 Proxy만 꺼집니다. Hosts와 환경변수도 복원하려면 종료 전에 **모두 끄기**를 누르세요.

[사용 가이드](docs/USAGE.md) · [아키텍처](docs/ARCHITECTURE.md) · [개발 및 검증](docs/DEVELOPMENT.md)
