# 검증과 자체 보안 검토

## 실행 명령

```sh
SQLX_OFFLINE=true cargo +1.99.0 clippy --manifest-path apps/indexer/Cargo.toml --locked --all-targets -- -D warnings
SQLX_OFFLINE=true cargo +1.99.0 test --manifest-path apps/indexer/Cargo.toml --locked
bash deploy/scripts/generate-web-contract.sh --check
corepack pnpm --filter @chainproof/web typecheck
corepack pnpm --filter @chainproof/web test
```

PostgreSQL 통합 테스트는 전용 데이터베이스 URL을 `CHAINPROOF_TEST_DATABASE_URL`과 `CHAINPROOF_LEDGER_TEST_DATABASE_URL`로 받는다. 메타데이터를 확인할 때는 마이그레이션된 시험 DB에 `SQLX_OFFLINE=false cargo sqlx prepare --check -- --all-targets --locked`를 실행한다. 작업 위치는 `apps/indexer`다.

## Playwright 기능 검증

GitHub Actions의 `web`과 `oidc` 작업을 PR과 main에서 실행한다. 두 작업 모두 종합 필수 검사인 `gate`에 포함된다. CI는 Next.js 프로덕션 빌드와 전용 PostgreSQL을 사용한다. Localnet 작업은 별도 Keycloak 두 realm과 실제 Solana 로컬 검증기를 띄우고 실행 때마다 시험 계정과 키를 생성한다.

| 기능 | 실행 경로와 확인 항목 |
| --- | --- |
| 모니터링·자금흐름 | 집계와 항목 한도, 차트 기간 좁히기, 항목·계정·연결선 필터, 경보에서 거래 원본 열기, 로딩·오류·재시도·빈 결과, 모바일 화면 |
| 발행·경보·감사 재생 | 시간축 재생·일시 정지·이전·다음, 확정 전후와 거부 후 (집행액·잔액 유지), 발행 승인 및 거부 상세, JSON·CSV 다운로드, Localnet 금고 비교 원본 |
| 실시간 화면 | 브라우저 SSE 재연결과 스냅샷 갱신, 수집 지연 시 재생 전환, 이동하는 자금흐름 점, 데이터 강조, 일시 정지와 시스템 모션 감소 |
| 심사위원 체험 | 별도의 브라우저 세션에서 잔액과 승인 상태 격리, 정상 처리, 실행 대기, 항목 한도 거부, 감사자 취소, 초기화, Devnet 도구와 검토 자료 진입 |
| 공개 콘솔 보안과 증빙 | 응답별 script nonce, 무허가 인라인 스크립트 차단, 브라우저 permissions 정책, 합쳐진 승인 행과 독립 서명자, 변경 없는 heartbeat와 확정 원본 요청 한 번, 모바일 상세 접근 |
| 사용자 멀티시그 | Squads Devnet 설정 검토, 서명자 검증, 지갑 서명 거절, 지갑·임시 생성 키의 두 서명, 전송한 설정과 확정 계정 대조, RPC 제한 후 같은 서명 재확인 |
| 인증·지갑 | 두 실제 realm의 로그인, 세션 쿠키와 로그아웃, 교차 조직 조회·증빙·SSE·감사 거부, CSRF, 임시 SIWS 지갑 연결·해제·nonce 재사용 거부, 시험 키 파일, Wallet Standard 연동 |
| 기관 운영 | 서로 다른 관리자의 팀 등록·구성원·사업 배정·임시 권한 부여·회수, 실효 권한과 감사 이력, 역할 회수 후 화면 상태, 프로젝트 범위 토큰과 중복 기록, 실제 감사자 경보 검토 |
| Localnet 거래 | 서로 다른 브라우저 계정의 기안·결재·집행, 발행 및 지급의 확정 영수증, 청구 대사, 대기 지급 취소와 재집행 거부, 온체인 역할 교체 후 이전 키 거부 |

`console` 프로젝트는 실제 테스트 API와 저장된 재생 자료를 사용한다. 장애·SSE 재접속·Wallet Standard 어댑터·역할 회수 화면의 고정 상태는 제어된 테스트 응답으로 검증한다. 멀티시그는 임시 키의 실제 서명과 Squads 거래 인코딩을 검사하고 Devnet RPC 응답을 브라우저에서 모의한다. `localnet` 프로젝트는 실제 Keycloak·PostgreSQL·Solana 로컬 검증기에서 실행한다. Rust 통합 테스트와 Anchor·Trident는 브라우저와 별도로 원장 및 온체인 불변식을 검사한다.

- `corepack pnpm --filter @chainproof/web test`로 콘솔을 실행한다. 기본 테스트 API는 `127.0.0.1:8080`이다.
- `CHAINPROOF_OPERATOR_SMOKE=1 bash deploy/scripts/smoke-local-identity.sh`로 Localnet을 실행한다. CI와 동일한 SBF 빌드, 수집기 빌드, Next.js 프로덕션 빌드가 필요하다. Localnet 프로젝트에 시험 파일이나 인증 환경변수가 누락되면 실패한다.
- Actions는 `playwright-console`과 `playwright-localnet`에 JUnit 결과를 보관한다. 로그인·키를 사용하는 Localnet에서는 브라우저 trace, 스크린샷, 비디오 녹화를 끈다.

## 검토한 불변식

| 검증 단위 | 확인 내용 |
| --- | --- |
| Anchor와 SPL Token | 프로젝트, 승인 및 금고 PDA의 seed와 소유자, 지갑별 signer, 민팅 권한과 금고 권한 분리, 두 mint·decimals, 고정 수취 계정, 발행과 지급의 원자성, 같은 승인 PDA의 재사용 및 자기 결재 실패. |
| Trident | 계정 치환, 승인 재사용, signer 조건과 한도 회귀를 실행하고 실제 토큰 잔액과 사용량 불변식을 검사한다. |
| 원장 | 실패한 CPI를 확정 합계에 넣지 않는다. 중복 수신과 커서 경합, 확정 재조회 및 재시작에서 원장을 한 번만 반영한다. 원본 RPC와 청구 변경 이력을 보존한다. |
| 기관 API | 서비스가 조직 및 프로젝트를 확인하고, 보호 SSE는 연결 후에도 세션과 현재 권한을 재검사한다. CSRF Origin 및 토큰, 일회성 SIWS, 웹 세션·CLI 회수와 다른 기관 접근 차단을 검증한다. |
| 배포 | 검증된 main의 이미지 digest 두 개만 승격한다. 로컬과 공개 환경에서 동일 출처의 프록시를 거쳐 SSE 초기 이벤트를 확인한다. |

코드 검토에서 확인한 수정은 단일 승인 안에서의 발행량 검증, 승인 처리 시점과 방식의 분리, 조직별 CLI 범위, 재생만 존재하는 배포의 초기 선택, 실제 Keycloak 프로필 필드 초기화를 포함한다. 공개 환경의 검증 증빙은 배포를 실행한 뒤 대상 URL·프로그램 ID·서명을 포함해 기록한다.

## 로컬 실행으로 확인한 결과

- LiteSVM 세 테스트, 실제 `solana-test-validator`의 발행·집행·권한 교체·경합, Trident 1,000회 실행을 통과했다. Anchor에서 다시 생성한 IDL은 저장소의 IDL과 바이트 단위로 일치했다.
- 실제 로컬 RPC 캡처는 입금 20,000, 설치비 집행 12,000, 계측비 3,000의 확인 중·확정 전환, 추가 500 거부를 재현한다. 거부 뒤 확정 집행 15,000과 금고 5,000을 유지한다. [캡처 원본](../demo/fixtures/busan-localnet-rpc.json)
- 로컬 Keycloak의 두 realm에서 실제 브라우저 로그인과 교차 조직의 읽기 범위, 로그아웃 후 폐기 세션을 확인했다. 별도 브라우저 운영 테스트에서 다른 계정의 기안·결재가 같은 발행 승인 PDA로 확정됐다.
- 설치비 결재 이후 독립된 집행 계정의 거래가 로컬 슬롯 2205에서 확정됐다. 금고 20,000→8,000, 수취 계정 0→12,000, 청구서 v1 대사와 세 확정 영수증을 확인했다.
- 해당 지급 환경을 새 PostgreSQL 데이터베이스에 복원했다. 대사 원시 금액 1,200,000, 원장 이벤트 4건, 경보 3건, 성공 영수증 3건과 네 수집 소스의 서명·확정 슬롯이 원본과 일치했다.
