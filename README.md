# DevSwitch

DevSwitch는 macOS 메뉴 막대에서 개발 환경을 전환하는 앱입니다. 설정을 **세트**로 저장해 하나씩 켜고 끄거나, 함께 쓰는 세트를 **프로필**로 묶어 한 번에 전환할 수 있습니다.

**v0.2.1 이하에서 업데이트하기 전** 연결된 클라이언트를 종료하고 구버전에서 Proxy를 끈 뒤 잔여 VIP와 복원 경고를 확인하세요. 구버전 앱을 완전히 종료하고 설정과 복구 기록을 함께 백업하세요. v0.2.2부터 [기존 Proxy를 읽기 전용으로 보존](docs/USAGE.md#기존-proxy와-업데이트)합니다.

## 기능

| 기능 | 동작 |
| --- | --- |
| **[검색](docs/USAGE.md#대시보드와-메뉴-막대)** | 대시보드에서 세트·프로필 이름, Hosts 도메인과 별칭, 일반 환경변수 키로 검색합니다. |
| **[프로필](docs/USAGE.md#프로필과-중요도-색상)** | 기본 8색이나 RGB·HEX로 중요도를 표시합니다. **끄기**가 표시된 프로필을 다시 누르면 프로필로 켠 세트만 꺼집니다. |
| **[Hosts](docs/USAGE.md#hosts-전환)** | 도메인이 지정한 IP를 가리키도록 `/etc/hosts`에 매핑을 추가합니다. 끄면 해당 세트의 매핑만 제거합니다. |
| **[Environment](docs/USAGE.md#일반-환경변수)** | 현재 로그인 세션의 환경변수를 설정해 새로 실행하는 앱에 전달합니다. [새 zsh 탭](docs/USAGE.md#terminal을-재시작하지-않고-새-탭에-반영하기)에도 적용할 수 있습니다. |
| **[Keychain](docs/USAGE.md#비밀키-등록과-해제)** | 키 이름을 이름과 위치로 사용합니다. 계정에는 Mac 계정 이름이 자동 입력되며 등록 전에 바꿀 수 있습니다. 기존 항목은 원래 주소를 유지합니다. |

[프로필 전환 예시](docs/USAGE.md#프로필과-중요도-색상) · [설정 폴더 이전과 복구](docs/USAGE.md#데이터-저장과-삭제) · [v0.2.5 개발 및 검증 범위](docs/releases/v0.2.5.md)

## 설치와 실행

[최신 릴리스](https://github.com/orsay9/dev-switch/releases/latest)에서 Apple Silicon용 DMG를 받아 DevSwitch를 응용 프로그램 폴더로 드래그하세요. Apple 공증을 받지 않아 [보안 경고](https://support.apple.com/ko-kr/102445)가 표시될 수 있습니다.

처음 실행하면 대시보드에서 **＋ 새 세트**로 설정을 저장하세요. 함께 전환할 세트가 있으면 **＋ 새 프로필**로 묶으세요.

v0.2.2~v0.2.4에서 업데이트하면 기존 설정과 zsh 연동을 그대로 사용합니다. v0.2.4에서 등록한 키는 `DevSwitch` 계정을 유지합니다. 외부 앱이 다른 계정을 요구하면 [등록 해제 전 주의사항](docs/USAGE.md#기존-형식에서-전환하기)을 확인하세요. **이전 보류**가 표시되면 [이전 절차](docs/USAGE.md#데이터-저장과-삭제)를 따르세요. v0.2.2로 돌아가려면 먼저 모든 세트에서 **앱 종료 시 이 세트 끄기**를 해제하고 저장하세요. 새 Keychain 주소를 저장한 설정은 v0.2.1 이하에서 열지 마세요.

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

- Hosts는 Mac 전체에 적용되며 관리자 인증이 필요합니다. 소유권을 모르는 VIP를 강제로 삭제하지 마세요.
- 일반 환경변수는 평문으로 저장되며 명령 인자에도 노출될 수 있습니다. Keychain에 보관한 값은 환경변수로 자동 전달되지 않습니다.
- 기본적으로 **종료** 후에도 Hosts와 환경변수는 유지됩니다. [앱 종료 시 이 세트 끄기](docs/USAGE.md#앱-종료-시-선택-복원)를 선택해 저장한 세트만 정상 종료 때 복원합니다. 복원에 실패하면 앱이 열린 채로 남습니다.
- 전체 복원에는 **모두 끄기**를 사용하세요. Keychain 등록과 zsh 연동은 별도로 해제합니다.

[사용 가이드](docs/USAGE.md) · [아키텍처](docs/ARCHITECTURE.md) · [개발 및 검증](docs/DEVELOPMENT.md)
