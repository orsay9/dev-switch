# Spring 기동 시 토큰 조회 방식을 선택하는 예제

**사내 검토용 PoC.** 기존 Spring 설정 조회와 로컬 Keychain 공급자 호출을 분리한다. 기본 테스트는 실행 시 만든 가짜 값만 쓴다. 조회할 Account를 명시한 경우에만 앱 JVM에서 macOS Keychain을 직접 읽는다. 샘플은 Vault 서버에 접속하지 않는다. 주소나 실제 자격 증명이 필요 없다.

## 기존 라이브러리에 넣을 최소 변경

[SecretResolver.java](src/main/java/local/secrets/SecretResolver.java) 한 파일만 사용해도 된다. Java 8 표준 API와 Spring Core의 Environment에만 의존한다. 아래 코드는 기존 라이브러리의 postProcessEnvironment 내부에서 토큰을 얻는 한 줄을 바꾸는 예다. Vault 호출과 응답 처리는 그대로 유지한다.

기존 Kotlin:

```kotlin
val token = env.getProperty("vault-config.token")
```

변경 후 Kotlin (keychainProvider는 호출자가 준비한 java.util.function.Supplier<String>):

```kotlin
val token = SecretResolver.resolve(
    env, "vault-config.token",
    env.getProperty("vault-config.token-source", "environment"),
    keychainProvider
)
```

동일한 Java 코드:

```java
String token = SecretResolver.resolve(
    env, "vault-config.token",
    env.getProperty("vault-config.token-source", "environment"),
    keychainProvider);
```

기존 설정은 변경할 필요가 없다. source가 없으면 기존 getProperty를 그대로 호출하며 기존 null·예외 동작도 유지한다. 공급자는 지연 호출해야 한다. 초기 기동 단계이므로 일반 Spring Bean 주입을 가정하지 않는다.

```yaml
vault-config:
  token: ${VAULT_ACCESS_TOKEN}
```

개인 로컬 설정에서만 새 경로를 선택한다. 아래는 **일부 설정**이며 다른 설정을 지울 필요는 없다.

```yaml
vault-config:
  token-source: keychain
```

- keychain: 활성 프로필이 local 하나일 때만 공급자를 호출한다. 기존 token이나 환경변수가 있더라도 조회하지 않는다. 공급자 취소·거부·누락·빈 값·알 수 없는 모드는 실패로 처리한다. 호출자가 이를 잡아 기존 값으로 재시도하면 안 된다.
- 공급자는 한 키에 미리 연결된 콜백이다. 테스트 구현은 [CompatibilityProbe](src/compat/java/example/CompatibilityProbe.java)의 lookup을 참고한다. 실제 연결 시 설정에서 임의 Keychain 계정이나 명령을 받아 실행하지 않는다.
- 공급값은 Spring Environment나 JVM 시스템 속성에 추가되지 않는다. 별도로 기존 환경변수를 등록해 두었다면 그 값은 여전히 노출되므로 제거한다. 다른 코드가 미해결 token placeholder를 읽는다면 로컬에서 해당 설정도 제거하거나 분리한다.
- 프로필과 source는 분기 조건이지 인증 수단이 아니다. 접근 제어는 macOS가 담당하며 Spring 프로젝트별로 분리되지 않을 수 있다. 같은 JVM의 코드·디버거가 토큰을 볼 수 있으므로 로그에 출력하지 않는다. 운영 인증 경로는 바꾸지 않는다.

## macOS에서 직접 읽기

[MacKeychainSupplier](src/main/java/local/secrets/MacKeychainSupplier.java)와 [JNI 소스](src/mac/keychain.m)를 사용한다. DevSwitch 실행, 전역 Gradle 설정, 셸 명령 중계는 필요 없다. JDK 21과 Xcode Command Line Tools로 앱 JVM과 같은 CPU 아키텍처에서 빌드한다.

```sh
./gradlew macKeychain verifyMacReader verifyKeychainIdentity
```

위 명령은 실제 Keychain에 접근하지 않는다. JNI 모의 조회와 같은 JDK로 실행한 서로 다른 Java 진입점의 코드 서명 조건을 검사한다. 실제 조회를 시험하려면 DevSwitch에서 가짜 항목을 새로 등록하고 **조회 정보 → Account**를 복사한다. 아래에는 실제 토큰이 아니라 64자리 계정 식별자만 사용한다.

```sh
./gradlew bootRun -PkeychainAccount=<계정식별자>
```

꺾쇠까지 포함한 자리표시자를 교체한다. 이 예제 폴더의 Git 제외 파일 `keychain.account`에 계정 식별자 한 줄만 저장하면 이후 `./gradlew bootRun`으로 실행할 수 있다. `build`, `directRun`, `compatibility`는 계속 모의 검증만 한다. IntelliJ는 boot35 클래스패스의 example.CompatibilityProbe를 실행하고 VM 옵션에 `-Djava.library.path=/절대경로/build/native -Dprobe.account=계정식별자`를 지정한다. 성공 여부만 출력한다. 빌드 산출물의 네이티브 라이브러리는 신뢰하는 경로에서만 로드한다.

사내 처리기에서는 위 Kotlin 예제의 keychainProvider를 다음처럼 지연 생성한다. 본인의 신뢰하는 로컬 설정에 조회 주소만 지정한다. 예제 실행용 Gradle 속성은 사내 앱에 필요 없다. 해당 JVM이 빌드한 liblocalkeychain.dylib를 찾도록 네이티브 경로를 한 번 설정한다.

```kotlin
val keychainProvider = java.util.function.Supplier {
    MacKeychainSupplier(
        "app.devswitch.demo.secret.v1",
        env.getRequiredProperty("vault-config.keychain-account")
    ).get()
}
```

같은 항목을 요청하는 다른 프로젝트까지 허용할 수 있으므로 **한 번 허용**을 권장한다. 항상 허용 해제는 키체인 접근 → 로그인 → 해당 암호의 접근 제어 → 접근 허용 전 확인 → 항상 허용 목록에서 java만 제거(−) → 변경 사항 저장 순서다. 암호 자체는 삭제하지 않는다. 값은 앱 JVM의 String으로 남을 수 있다. 네이티브 라이브러리 부재, 권한 거부, 항목 누락은 실패로 처리한다. 소스 공유본에는 네이티브 바이너리가 포함되지 않는다.

## 재현과 호환성

Gradle Wrapper 9.2.1 실행과 컴파일에는 JDK 21을 사용한다. **공통 JAR은 --release 8로 빌드**한다. Java 8만 설치한 환경에서 이 Wrapper를 실행한다는 뜻은 아니다. 전체 검증에는 JDK 8·17·21·25가 필요하다. 최초 실행 시 Maven Central과 Gradle 배포 서버에 접근한다.

```sh
./gradlew boot35                  # JDK 21만으로 두 조회 경로 확인
./gradlew compatibility           # 아래 다섯 조합 실행
./gradlew clean build directRun   # 기존 범위 한정 방식 회귀 검증
./gradlew reviewZip               # build/distributions 아래 공유본 생성
```

| 개별 작업 | 앱 JVM | Spring Boot |
| --- | --- | --- |
| boot20 | 8 | 2.0.9.RELEASE |
| boot27 | 8 | 2.7.18 |
| boot30 | 17 | 3.0.13 |
| boot35 | 21 | 3.5.9 |
| boot40 | 25 | 4.0.11 |

각 작업은 같은 JAR을 사용해 실제 SpringApplication을 시작한다. 가짜 시스템 소스와 로컬 YAML로 기존 경로, 공급자 단독, 두 값이 모두 있는 경우를 검사한다. 거부·잘못된 모드·프로필·임시 소스 정리도 확인한다. 출력은 값 대신 PASS 여부다. 구버전은 호환성 테스트용이지 신규 배포 권장 버전이 아니다.

이미 사내 처리기가 있다면 추가 등록하지 않는다. 테스트는 Boot 2·3의 [기존 등록 예](src/classic/resources/META-INF/spring.factories)와 Boot 4의 [새 등록 예](src/modern/resources/META-INF/spring.factories)를 구분한다. 공통 JAR에는 처리기나 자동 등록 파일이 없다.

## 기존 라이브러리를 수정할 수 없는 경우

[ScopedSecretPropertySource](src/main/java/local/secrets/ScopedSecretPropertySource.java)는 별도 대안이다. 임시 소스를 열고 기존 조회를 거친 뒤 제거한다. [Probe](src/probe/java/example/Probe.java)에서 직접 감싸는 방식과 별도 처리기를 앞뒤로 배치하는 방식을 비교한다. 별도 방식은 중간에 기동이 실패하면 정리 처리기가 실행되지 않을 수 있다. 직접 수정이 가능하다면 위 SecretResolver가 더 단순하고 노출 범위가 작다.

계정 식별자를 지정하지 않은 `./gradlew bootRun`은 Boot 3.5.9의 이 대안만 검증한다. IntelliJ에서는 probe 클래스패스의 example.Probe.main을 실행할 수 있다. 실제 사내 라이브러리와 IDE 실행은 별도 검증 대상이다.
