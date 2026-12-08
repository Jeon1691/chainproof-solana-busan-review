# ChainProof for Solana RWA

## 부산 블록체인 해커톤 2026 제출용 소스

**트랙:** Secure the Chain · **네트워크:** Solana Devnet (테스트 자산 및 데이터만 사용)

ChainProof는 부산 물류센터 설비 투자를 가정한 시연에서 승인 한도·수취인 조건을 벗어난 RWA 자금 집행을 거부하고, 승인 내용과 확정 거래를 감사 증빙으로 연결합니다.

- [검증 기록](docs/verification.md) · [시연 절차](docs/demo.md) · [자체 보안 검토](docs/judge-audit.txt)
- [정상 설치비 지급 12,000 TEST-USD](https://explorer.solana.com/tx/3nrKpyNLNxGdQ4eziMnFebrMYBkQ3csp3CDg4GuYYERHodqJsMHepPYEuyCgPpayJnbfm7pAi6J9nCJFyZxHvVG9?cluster=devnet)
- [한도 초과 추가 500 TEST-USD 거부](https://explorer.solana.com/tx/5ovGN8z6ekaxMsStQfEUAPLSwD5RpouTQQe1kNGtM4zHpLKpGdicR2S4kkYi3otjRQJPTkdbYXxHsNJZZwE1zDDY?cluster=devnet)
- 프로그램은 업그레이드 가능하며, Squads v4의 2-of-3 및 24시간 실행 대기 정책으로 제어합니다.

이 레포는 승인된 심사용 배포 커밋 `79649e08b42aa0d8f585c3b3cf67e21260aa09d1`에서 선별한 소스의 스냅샷입니다. 비공개 작업 이력, 운영 비밀, 실제 지갑 키는 포함하지 않습니다. Devnet의 실험 결과이며 운영 보안 보증이나 외부 감사 보고서가 아닙니다.



부산 물류센터의 에너지 절감 설비를 예로, RWA 테스트 토큰 발행과 TEST-USD 금고 집행을 Solana에서 통제한다. 발행 승인, 청구 기록, 원본 거래를 연결하고 PostgreSQL의 같은 원장에서 모니터링·자금흐름·증빙을 제공한다. [Notion 제품 명세](https://app.notion.com/p/422844bd3a7d817bb758d4df5dde6d69)

## 로컬 실행

Docker Compose, Node.js 22.23.2, Corepack, Rust 1.99.0을 사용한다. 공개 화면은 기본 제공 재생 데이터로 실행할 수 있다.

```sh
python3 deploy/scripts/prepare-demo.py
docker compose -f deploy/compose.yaml -f deploy/compose.local.yaml up -d --build --wait
docker compose -f deploy/compose.yaml -f deploy/compose.local.yaml exec -T postgres \
  psql -v ON_ERROR_STOP=1 -U postgres -d chainproof < .deploy-secrets/identity.sql
```

브라우저에서 [모니터링](http://localhost:3000)과 [운영 콘솔](http://localhost:3000/operations)을 연다. 재생 축에서 설치비 지급 직후, 계측비 확인 중, 계측비 확정, 추가 500 거부를 선택할 수 있다. 기본 자료는 합성 시나리오다. 로컬 검증기의 실제 원본은 [별도 재생 자료](demo/fixtures/busan-localnet-rpc.json)에 있다. 조직별 테스트 계정은 로컬 `.deploy-secrets/demo-accounts.json`에 생성된다. `requester`, `approver`, `executor`, `auditor`로 로그인할 수 있다. `admin`과 `review-admin`은 권한 변경을 각각 요청하고 승인한다.

기동 검사를 실행한다.

```sh
bash deploy/scripts/probe.sh http://localhost:3000
node deploy/scripts/oidc-smoke.mjs
```

Playwright Chromium이 필요하다. 시스템 Chrome을 사용할 때는 `PLAYWRIGHT_CHANNEL=chrome`을 지정한다. `deploy/compose.local.yaml`은 웹·API·Keycloak·PostgreSQL 포트를 루프백에 연다. 홈랩에서는 기본 Compose만 사용한다.

## 거래 생성과 재현

`programs/rwa-control`은 Anchor 0.32.1을, 로컬 검증기는 Agave 2.3.13을 사용한다. 세 가지 코드 생성 계약은 [검증 명령](docs/verification.md)에 있다.

```sh
corepack pnpm install --frozen-lockfile
cargo build-sbf --tools-version v1.57 -- --locked
corepack pnpm --filter @chainproof/program-tests test
bash tests/program/run-local-validator.sh
bash deploy/scripts/fuzz-ci.sh 50
```

캡처용 검증기를 별도 터미널에서 기동하고 다른 터미널에서 실행한다.

```sh
solana-test-validator --bind-address 127.0.0.1 --rpc-port 18899 \
  --ledger /tmp/chainproof-local-ledger \
  --bpf-program 4oi131hax2xQt7scxER246reP4rrGHCwAh42w5oWV4mJ target/deploy/rwa_control.so
corepack pnpm --filter @chainproof/demo capture local-output
cargo +1.99.0 run --manifest-path apps/indexer/Cargo.toml --locked -- \
  replay-check demo/local-output/replay.json
```

캡처 디렉터리의 `live.json`은 주소와 시드 서명 및 청구 대사 설정을, `replay.json`은 확인 중·확정 원본 RPC 응답을 담는다. 역할 키는 테스트 기기에서만 관리한다. 실행기에서 만들거나 격리된 외부 키 파일을 지정할 수 있다. `capture` 명령 뒤에 `--setup-only`를 더하면 사업비와 청구만 준비해 운영 화면에서 처음부터 실행할 수 있다. 데모 역할 계정으로 로그인하고 해당 역할의 `.local-keypair.json`을 브라우저에서만 읽은 뒤 SIWS로 연결한다. 브라우저에서 만든 임시 지갑을 쓸 때는 탭을 열어 둔 상태에서 공개 주소를 운영자에게 전달한다. 현재 운영자의 별도 기안·결재·대기가 포함된 온체인 역할 교체가 확정되면 그 주소로 서명할 수 있다.

Devnet 캡처는 `CHAINPROOF_CAPTURE_CLUSTER=devnet`, `SOLANA_RPC_URL`, `CHAINPROOF_CAPTURE_PAYER`를 지정한다. 실행기는 devnet의 genesis hash와 배포 프로그램을 검사한다. 지급은 결재 후 150 슬롯을 기다린다. Devnet 시연에서 설치비와 계측비는 결재부터 집행까지 각각 37초가 걸렸다. 키 파일과 RPC 자격 증명은 `.deploy-secrets` 또는 운영자 보관소에 둔다. [Solana devnet](https://solana.com/docs/references/clusters)

## 위협 모델

| 구분 | 범위 |
| --- | --- |
| 거래 시점 통제 | 초과·중복 발행, 승인 재사용·만료, 수취 토큰 계정·금액·항목 치환, 기안자 자기 결재, 키 하나의 금고 출금을 거부한다. 두 승인 키가 있어도 항목별 고정 수취 계정과 잔여 한도가 유지되고, 실행 대기 중 결재자나 감사 키가 취소할 수 있다. |
| 감시와 기록 | 발행·지급 거부, 실행 대기, 역할 교체, 관련 SetAuthority 및 업그레이드 시도, 미대사 출금, 수집 누락을 확인한다. 온체인 거부와 사전 확인은 출처가 구분된다. |
| 신뢰 경계 | 현 Devnet 프로그램의 업그레이드 권한은 Squads v4 Vault가 보유한다. 이전 시 3명 중 2명 승인과 24시간 실행 대기를 확인했다. 서명자의 독립성, Squads 프로그램과 Devnet 확정 상태, 공동 결재자가 확인한 청구서, 초기 allowlist와 한도를 신뢰한다. 온체인 전송은 은행 지급, 설치·가동 또는 에너지 절감의 증빙과 별도로 관리한다. |

[심사위원 체험](https://chain-proof-solana.develicit.dev/judge)에서 각 탭에 독립된 모의 금고를 초기화하고 기안·결재·실행 대기·한도 거부·감사자 취소를 실습할 수 있다. [멀티시그 만들기](https://chain-proof-solana.develicit.dev/governance)에서는 서명자 2~6명, 정족수 2명 이상, 실행 대기를 구성하고 내 Phantom Devnet 지갑으로 Squads 생성 거래에 서명한다. 생성 결과에서 멀티시그 주소, 인덱스 0 Vault와 확정 거래를 확인한다.

[자체 보안 검증](docs/verification.md) · [심사위원용 감사 기록](docs/judge-audit.txt) · [Devnet 권한 이전 증빙](demo/fixtures/devnet-governance.json) · [홈랩 배포와 복구](deploy/README.md) · [시연 순서](docs/demo.md)
