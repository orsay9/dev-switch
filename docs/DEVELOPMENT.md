# 개발 및 검증

[프로젝트 소개](../README.md) · [사용 가이드](USAGE.md) · [구현 구조](ARCHITECTURE.md)

## 개발 환경

저장소 루트에서 실행한다. macOS, Xcode Command Line Tools, stable Rust(Cargo), Node.js 22.12 이상과 npm이 필요하다. v0.2.0 화면을 확인한 빌드 환경은 macOS 27.3 arm64, Rust 1.100.1, Node 26.5.0, npm 11.17.0이다.

```sh
npm ci
npm run tauri -- dev
```

개발 서버 없이 실행하려면 아래처럼 로컬 디버그 앱을 만든다. 두 방식을 동시에 실행하지 않는다.

```sh
npm run tauri -- build --debug --bundles app
open src-tauri/target/debug/bundle/macos/DevSwitch.app
```

개발 모드와 일반 디버그 앱은 **실제 사용자 설정**을 공유한다. 코드 수정 후 실제 시스템에 적용하지 않고 확인하려면 아래의 격리 검사를 사용한다.

## 빌드 산출물 정리

저장소 루트에서 빌드와 개발 서버를 중지한 뒤 실행한다. 아래 디렉터리의 **내용 전체**가 지워지므로 사용자 파일을 두지 않는다.

- `npm run clean:rust`는 `src-tauri/target`만 제거한다. 이 안의 앱 번들과 DMG도 포함한다.
- `npm run clean`은 위 경로에 더해 `dist`, `src-tauri/gen/schemas`, `node_modules/.vite`, `node_modules/.vite-temp`를 제거한다. 나머지 의존성은 유지한다.

정리 스크립트는 Cargo를 호출하지 않는다. `CARGO_TARGET_DIR`, `CARGO_BUILD_BUILD_DIR` 및 Cargo 설정에서 지정한 다른 위치는 그대로 둔다. 지정 경로나 프로젝트 안의 상위 경로가 심볼릭 링크이거나 디렉터리가 아니면 삭제 전에 중단한다. `npm run test:clean`은 임시 프로젝트와 가짜 공유 경로에서 두 명령을 검증한다.

## 기본 검사

v0.2.5는 [릴리스 검증 기록](releases/v0.2.5.md)을 기준으로 한다. 아래 검사는 임시 홈·파일, 모의 환경·Keychain·인증, 로컬 소켓만 사용한다. umask는 별도 프로세스에서 바꿔 실행한다.

```sh
npm ci
npm run test:clean
npm run test:search
npm run build
(
  cd src-tauri &&
  cargo fmt --check &&
  (umask 0022 && cargo test --locked -- --test-threads=1) &&
  (umask 0002 && cargo test --locked -- --test-threads=1) &&
  cargo clippy --locked --all-targets --all-features -- -D warnings &&
  cargo clippy --locked -- -D warnings
)
git diff --check
```

[검색 검사](../scripts/search.test.mjs)는 TypeScript를 Node에서 직접 불러와 한글 정규화, 이름과 별칭, 일반 키와 검색 제외 필드를 확인한다. [종료 검사](../src-tauri/src/session/tests/quit.rs)는 임시 Hosts와 모의 환경으로 기본 유지, 선택 복원, 인증 취소, 일부 실패, 외부 변경, 중단 기록, VIP 확인 순서와 재시작을 검사한다.

일반 테스트는 실제 로그인 세션에 쓰는 두 검사를 제외한다. [Keychain 쿼리 검사](../src-tauri/tests/keychain_queries.m)는 네이티브 입력창, LocalAuthentication과 키체인 호출을 모의 구현으로 대체한다. 등록·조회 시 인증 생략, 교체·해제 시 요청별 인증, 취소·실패·사용 불가와 대상 변경 시 쓰기 차단을 검사한다.

```sh
(
  cd src-tauri &&
  clang -fobjc-arc -Wall -Werror -framework AppKit -framework Security -framework LocalAuthentication tests/keychain_queries.m -o target/keychain-queries &&
  target/keychain-queries
)
```

[충돌 전환 테스트](../src-tauri/src/session/tests/replacement.rs)는 임시 설정과 모의 환경에서 다중 충돌, 외부 편집, 인증 취소, 부분 해제, 실패 복원과 재시작을 검사한다. 구형 Proxy만 참조하는 전환 중단 경고와 VIP 복구 기록이 독립적으로 유지되는지도 확인한다.

[세션 이전 검사](../src-tauri/src/session/migration.rs)는 가짜 Application Support에 두 버전의 설정·잠금·복구 기록을 넣고 폴더 교환 전후 중단, 재시작, 외부 편집과 zsh 해제 순서를 검사한다. [zsh 검사](../src-tauri/src/session/zsh/install.rs)는 설치 도중 두 지점과 해제 도중 네 지점에서 중단 후 모두 끄기와 재시도를 검증한다. [세션 검사](../src-tauri/src/session/tests.rs)는 Hosts와 환경변수 전환을 100회 반복한다. [Hosts 검사](../src-tauri/src/hosts/tests.rs)는 무응답 후 프로세스 생존·종료, 늦은 교체, 외부 편집과 권한·백업 검증 실패를 다룬다.

[Keychain 전환 검사](../src-tauri/src/session/tests/keychain.rs)와 네이티브 모의 검사에서 기존·신규 주소 공존, 짧은 계정, 전환 취소, 참조 선저장, 같은 주소의 외부 항목, 등록 경쟁과 재시도를 확인한다. 모의 로그인 이름 `devuser`와 직접 지정한 계정을 확인한다. v0.2.4의 `DevSwitch` 계정은 재시작과 교체 후에도 유지한다. 이전 항목의 누락·소유자 변경·인증 중 참조 교체 시 새 항목 해제를 거부한다. 이전 버전의 계정 생략·지정·전환 중단 표본을 재시작하고 세트 이름 변경과 교체 후 원래 주소를 대조한다. 보안 입력창의 본문 전체와 등록 해제 확인창의 주소를 각각 검사한다. 모의 소비자는 단일 표본에서 Service, Service와 Account, Label로 각각 동일한 항목을 찾는다.

[프로필 테스트](../src-tauri/src/session/tests/profiles.rs)는 v1 설정과 공유 참조, 수동 전환, 외부 변경과 실패 시 복원을 검사한다. 격리 UI에서 두 창의 색상·순서·적용 개수를 비교한다. 인증을 지연해 토글의 즉시 반응과 버튼 위치, 프로필 진행 표시와 다른 창의 대기 요청을 확인하고, 인증 취소와 프로필 전환을 검증한다.

프로필을 끌 때는 수동으로 켠 구성 세트 유지, 다른 창의 오래된 끄기 요청 거부, 인증 취소 후의 복원을 검사한다. 격리 UI에서는 프로필 드래그 정렬과 재시작 후 순서, 메뉴 막대의 그룹 간격과 접힘 유지, 부분 적용과 일괄 끄기, 성공 안내의 자동 닫기를 확인한다.

## 격리된 UI 검사

Keychain 교체와 등록 해제 중 모의 인증을 지연한다. 두 창이 응답하고 추가 변경 요청을 거부하는지, 인증 취소 후 등록 상태와 설정이 유지되고 다시 시도할 수 있는지 확인한다.

메뉴 막대에서 충돌 전환을 취소한 뒤 승인하고 대시보드에서 원래 세트로 전환한다. 중단 기록을 넣어 두 창과 메뉴 막대 경고를 확인하고 설정 관리에서 알림을 지운다.

메뉴 막대는 실제 앱의 상태 막대 버튼에서 툴팁과 템플릿 여부를 읽는다. 켜짐·복원 경고·모두 꺼짐, 세트가 없는 Hosts·VIP 경고와 Keychain 등록·누락을 확인한다. 밝은 메뉴 막대와 어두운 메뉴 막대에서의 시인성은 별도 육안 검사 대상이다.

```sh
APPLE_SIGNING_IDENTITY=- npm run tauri -- build --bundles app --features smoke --config '{"productName":"DevSwitchSmoke"}'
./src-tauri/target/release/bundle/macos/DevSwitchSmoke.app/Contents/MacOS/devswitch
```

로그인한 macOS 데스크톱에서 실행한다. 검색창의 입력 포커스, 필터와 순서 변경, 값·Keychain 제외, 창 닫기와 정상 종료를 확인한다. 선택 복원은 모의 인증을 취소해 안내와 원본을 확인한 뒤 메뉴에서 재시도하고 부모 프로세스가 임시 Hosts 내용을 검증한다.

[smoke 테스트](../src-tauri/src/smoke.rs)는 임시 홈과 모의 저장소를 사용하고 앱 자체에 합성 클릭을 보낸다. 창 전환, Hosts·일반 변수·Keychain 관리, 순서 저장, 종료와 재시작 후 복원을 검사한다. 구형 Proxy와 혼합 프로필, 기존 Keychain 참조가 있는 설정으로 재시작해 두 창의 직접 요청 거부와 참조 제거 후 전환 버튼 활성화를 확인한다. 제거 후 실제 ON/OFF는 Rust의 세션 이전 검사에서 검증한다. 미해결 VIP로 종료가 거부되면 포커스 변경 없이 두 창의 개수와 트레이 경고를 대조한다. 모의 일반 변수로 이름·값에 따른 차단 없이 저장하고 두 창의 기본 응답에 값이 없는지 검사한다. 관리 창에서만 개별 열람·수정이 가능하고 활성 상태에서는 값의 수정이 제한되는지 확인한다. Keychain 행과 복제본의 계정 기본값, 직접 지정한 계정, 등록 후 읽기 전용 상태를 확인한다. 이전 항목이 누락되거나 확인 불가이면 새 항목의 해제 버튼이 없어야 한다. 종료 시 인증 취소 후 확인 필요 필터를 검사한다. 모의 Keychain을 등록됨·항목 없음·조회 불가로 바꾸고 창을 다시 열어 미저장 이름과 추가·삭제한 행, 작업 버튼, 저장·취소를 검사한다. 모의 인증을 대기시킨 동안 두 창에서 16회씩 조회한다. 전체 응답 4초를 기준으로 종료 요청 거부, 인증 취소 후 대기 중인 변경 완료도 확인한다. 실제 관리자 인증이나 IDE에서의 전달을 검증하지는 않는다.

전환 창은 클릭 전 아이콘 위치를 기준으로 검사한다. 창이 열렸을 때 AppKit의 활성 Space와 실제 노출 상태를 확인하고, 닫혔을 때 부모 패널이 분리됐는지 검사한다. 기본 smoke 검사는 다른 앱을 전체 화면으로 만들지 않는다. 별도 전체 화면 검사에서는 관리 창을 열어 둔 경우와 닫은 경우를 모두 확인한다. 다른 앱을 전체 화면으로 전환한 뒤 메뉴 막대 아이콘을 눌러 원래 화면이 유지되고 같은 모니터의 아이콘 아래에 전환 창이 보이는지 확인한다. 다시 클릭하거나 Escape로 닫은 뒤 일반 데스크톱에서도 반복한다.

세트 복제 검사는 원본의 미저장 편집 경고, 켜진 일반 변수 세트의 복제, Keychain 등록 정보 제외를 다룬다. 복제 초안에서 `.env` 미리보기·취소·중복 검사를 거쳐 저장한다. 전환 창을 다시 열어 원본과 복사본의 상태를 대조하고 재시작 후 한글·이모지·공백이 있는 값과 원본의 미열람 값을 확인한다.

### 배포 전 문서와 화면 확인

- 화면이나 사용 순서가 달라졌다면 [README](../README.md)와 [사용 가이드](USAGE.md)의 버튼 이름, 예시, 설정 호환성을 배포할 버전과 대조한다.
- [대시보드](images/manager.png)와 [메뉴 막대](images/switcher.png)는 같은 모의 데이터와 적용 상태로 캡처한다. [프로필 편집](images/profile-editor.png)과 [전환 확인](images/profile-switch.png)도 해당 예시의 구성과 일치하는지 확인한다. 실제 사용자 설정이나 비밀값은 사용하지 않는다.
- GitHub에서 이미지와 상대 링크가 열리는지, 안내한 순서대로 전환하면 예시와 같은 세트가 유지되거나 해제되는지 확인한다.

## 개인용 빌드와 macOS 배포

격리 UI 검사 후에는 일반 앱을 다시 빌드한다. 개인용은 `npm run build:mac`, 배포용 DMG까지 필요하면 `npm run package:mac`을 사용한다. 둘 다 Cargo 잠금 파일을 유지하고 ad-hoc 서명한 앱을 `codesign --verify --deep --strict`로 검사한다. 설치한 앱을 자동으로 교체하지 않는다. [설치 안내](../README.md#설치와-실행)를 참고한다.

구버전에서 연결된 클라이언트를 종료하고 Proxy를 끈 뒤 VIP 잔여 여부를 확인한다. 구버전 앱을 종료하고 설정과 복구 기록을 함께 보관한다. `ditto`가 이전 파일과 새 파일을 섞지 않도록 기존 앱 번들을 먼저 다른 폴더로 옮긴다. 설치 없이 일반 앱을 실행할 때도 같은 준비가 필요하다. `open src-tauri/target/release/bundle/macos/DevSwitch.app`으로 실행하면 실제 설정을 사용한다.

Apple Silicon에서 배포할 DMG와 체크섬을 준비한다. 다운로드한 폴더에서 바로 검증할 수 있도록 최종 파일명으로 체크섬을 생성한다.

```sh
(
  set -e
  npm run package:mac
  version=$(node -p "require('./package.json').version")
  dmg="DevSwitch-v${version}-macos-arm64.dmg"
  out=$(mktemp -d)
  cp "src-tauri/target/release/bundle/dmg/DevSwitch_${version}_aarch64.dmg" "$out/$dmg"
  cd "$out"
  hdiutil verify "$dmg"
  shasum -a 256 "$dmg" > "$dmg.sha256"
  shasum -a 256 -c "$dmg.sha256"
  pwd
)
```

DMG를 읽기 전용으로 열어 일반 앱과 응용 프로그램 바로가기를 확인한다. 앱의 버전·식별자·아키텍처·서명을 빌드 결과와 대조한 뒤 분리한다.

GitHub Release에는 위에서 출력한 폴더의 **DMG와 `.dmg.sha256` 두 파일**을 첨부한다. 본문에는 두 파일의 링크, 실제 파일명을 넣은 `shasum -a 256 -c` 명령과 서명·공증 상태를 적는다. 게시 후 두 파일을 같은 폴더에 다시 내려받아 안내한 명령으로 `OK`를 확인한다. 별도 앱 ZIP은 올리지 않는다.

ad-hoc 서명 검증은 [Gatekeeper](https://support.apple.com/guide/security/gatekeeper-and-runtime-protection-sec5599b66df/web)가 다운로드한 앱의 개발자를 확인하는 절차와 별개다. 다른 Mac에도 배포하면서 미확인 개발자 경고를 줄이려면 [Developer ID Application 서명과 Apple 공증](https://v2.tauri.app/distribute/sign/macos/)을 준비하고 ad-hoc 서명을 지정하는 위 명령을 변경해야 한다. 첫 실행 확인이나 Hosts 관리자 인증은 여전히 나타날 수 있다.

## 실제 Mac 연동 검사

아래 검사는 시스템 상태를 바꾼다. 별도 허가 후 격리된 테스트 계정에서 대상·변경 전 상태·원복 절차를 기록하고 진행한다. 사용자 설정이나 실제 토큰을 쓰지 않는다.

### Keychain 본인 인증

검사용 새 세트와 일회용 값만 사용한다. 미등록 상태에서 등록하고 조회 정보를 확인한다. 교체와 등록 해제 시 각각 macOS 인증창에서 본인 인증을 완료한다. 교체 후 Account가 유지되고 등록 해제 후 키체인 항목이 사라지는지 확인한다. 중단했다면 검사용 항목만 등록 해제하고 검사용 세트를 지운다. 실제 비밀값이나 Mac 로그인 암호를 테스트 코드와 로그에 남기지 않는다.

### 구버전 Keychain과 외부 앱

1. v0.2.1에서 만든 일회용 Generic Password를 준비하고 기존 Service·Account와 서명을 확인한다. 새 앱의 `CFBundleIdentifier`가 `io.github.orsay9.devswitch`, 표시 이름이 `DevSwitch`인지 확인한다. 기존 등록 상태와 주소가 유지돼야 한다. 번들 ID와 서명이 바뀌면 macOS의 접근 승인 여부를 다시 확인한다.
2. 새 키 `test`의 Label과 Service가 `test`이고 Account가 현재 Mac 계정 이름인지 확인한다. 다른 테스트 세트에서 같은 키에 계정을 직접 지정해 각각 조회한다. v0.2.4의 `DevSwitch` 계정과 v0.2.3의 키 이름 계정 및 별도 계정 `dev-user`는 원래 주소를 유지해야 한다. **새 형식으로 등록…**에서 취소와 인증 실패 후 기존 주소가 유지되는지 검사한다. 실제 전환 후에는 두 주소 모두 확인한다. 기존 주소의 해제는 연동 확인 후 별도로 인증한다.
3. Spring 등 실제 소비자의 로그인 사용자·실행 파일·키체인 검색 범위·항목 클래스·Service·Account·Label 조건을 대조한다. 우선 메타데이터만 조회해 후보 수를 확인한다. `errSecItemNotFound`는 해당 범위에서 일치 항목이 없다는 뜻이다. 키체인 접근에서 보이더라도 검색 범위와 필터가 다를 수 있다. 인증 실패·취소·상호작용 불가 등은 별도로 기록한다. [Apple의 macOS Keychain 구현 설명](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains)을 참고한다.
4. 읽기 권한은 일회용 표본에서만 한 번 승인하고 소비자 내부에서 성공 여부만 확인한다. 값·해시·원시 응답·JVM 인자·환경변수는 출력하지 않는다. 자동 허용이나 ACL 완화를 설정하지 않는다. 같은 Service에 여러 Account가 있으면 Service만으로 하나를 고르지 않는다. 테스트 후 직접 만든 항목만 제거한다.

### 로그인 세션과 새 zsh 탭

[두 테스트](../src-tauri/src/session/tests.rs)는 현재 로그인 세션에 미등록 상태인 무작위 환경변수 키 3개를 임시로 쓰고 검사 후 제거한다. zsh는 임시 홈과 일반 디버그 앱의 실행 파일을 사용하며 사용자 시작 파일은 수정하지 않는다.

```sh
npm run tauri -- build --debug --bundles app
(cd src-tauri && cargo test --locked session::tests::mac_ -- --ignored --test-threads=1)
```

### Hosts와 업그레이드

별도 검증 환경에서 Hosts의 원본 지문·소유자·권한·ACL·기존 백업 유무를 확인한다. 인증 취소, 응답 유실과 늦은 교체 후 종료 여부를 대조한다. 검증이 끝날 때까지 복구 기록을 지우지 않는다. 수동 행과 원래 개행이 보존되는지 확인한다. 시스템 파일 전체를 백업으로 덮어쓰지 않는다.

구버전 zsh 연동이 남은 상태에서 기존 경로 선택, 사용자 동의 후 해제, 재시작 후 폴더 이전, 선택적 재연동 순서를 확인한다. 최종적으로 모두 끄기, zsh 해제, 테스트 키 해제 후 원상 복구를 대조한다. 앱 제거 안내의 실제 폴더를 확인한다.

Proxy는 정식 지원이 중단됐다. 일반·디버그·smoke 앱에서 VIP를 등록하거나 TCP를 중계하는 검사를 실행하지 않는다. 미확인 주소는 강제로 삭제하지 않는다.

## 문제를 보고할 때

macOS 버전·칩 종류, 실행 방식, 재현 순서, 기대 결과와 실제 결과를 기록한다. 실제 설정 파일이나 복원 기록을 첨부하지 않는다. 스크린샷과 로그에서 토큰, 사내 주소, 계정 이름을 가리고 재현에는 가상 데이터를 사용한다.
