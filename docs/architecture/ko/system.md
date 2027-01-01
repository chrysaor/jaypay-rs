# 시스템

어떤 서비스가 있고, 경계가 어디이며, 요청이 어떻게 흐르는지를 다룹니다. 세부 내용은 [시스템 참조 문서](../../system-reference.md), [서비스별 설명](../../services.md), [흐름별 상태](../../flow-states.md)에 있습니다.

## 현재 구조

```mermaid
flowchart LR
  browser[브라우저] --> gateway[게이트웨이]
  merchant[가맹점 서버] --> gateway
  gateway --> keycloak[Keycloak]
  gateway --> flows[payment, remittance, money]
  flows -->|요청 id가 붙은 HTTP| parties[membership, banking]
  flows -->|이벤트| kafka[(Kafka)]
  kafka --> readers[money-query, event-flow]
  flows --> db[(PostgreSQL, 서비스마다 데이터베이스 하나)]
```

현재 모습입니다. 모든 호출, 토픽, 저장소를 코드에서 그린 그림은 [시스템 참조 문서](../../system-reference.md)에 있습니다.

- **입구**: 게이트웨이(Envoy Gateway) 하나가 사이트 여섯 개를 각각 다른 포트로 내보내고, `/api/<service>/...`를 서비스로 넘깁니다. 넘기기 전에 토큰과 역할을 확인합니다. 고객, 직원, 파트너의 로그인은 Keycloak이 맡습니다.
- **서비스**: Rust 서비스 아홉 개. 아무것도 저장하지 않는 money-aggregation-service를 빼면 각자 자기 PostgreSQL 데이터베이스를 씁니다.

| 서비스 | 맡은 것 |
| --- | --- |
| membership-service | 회원과 Keycloak의 회원 계정 |
| banking-service | 등록된 은행 계좌와 은행으로 가는 모든 이체. 은행은 대역입니다 |
| money-service | 지갑과 복식부기 원장. 넘겨주기 전에 시작한 충전의 코드는 없고, 은퇴 기록만 0.25.0까지 남습니다 |
| wallet-service | 자기 데이터베이스 위의 충전 saga. gateway가 고객의 충전을 이 서비스로 보내고, 이 서비스가 그 단계를 원장에 보내며, money-service가 시작한 충전과 함께 한 목록으로 보여 줍니다. 이 서비스의 충전 가운데 사람을 기다리는 건은 직원이 이 서비스에서 처리합니다. [#360](https://github.com/chrysaor/jaypay-rs/issues/360) |
| remittance-service | 회원 또는 은행 계좌로 보내는 송금 |
| payment-service | 결제, 가맹점, 환불, 정산과 지급 |
| money-aggregation-service | 한 주소에 있는 지갑들의 합. 요청 때 계산합니다 |
| money-query-service | 주소별 충전 합계. 이벤트를 읽어 만듭니다 |
| event-flow-service | 흐름마다의 단계. 관리자 콘솔용입니다 |

- **호출**: 돈을 움직이는 흐름은 다른 서비스를 HTTP로 부르고, 무언가를 바꾸는 호출에는 요청 id가 붙습니다. 그래서 같은 호출이 다시 와도 아무것도 바뀌지 않습니다. 호출하는 동안에는 트랜잭션을 열어 두지 않습니다.
- **이벤트**: Kafka는 일어난 일을 자기 테이블을 만드는 독자에게 전합니다. 명령은 싣지 않습니다.
- **서비스 내부**: `domain` ← `application` ← `adapter`. `domain`은 다른 둘을 가져다 쓰지 않고, `application`은 port를 통해서만 바깥과 닿습니다.
- **payment-service 내부**: 결제, 가맹점, 정산, 원장 대조 검사가 데이터베이스 하나를 함께 쓰는 네 경계입니다. 테이블마다 쓰는 경계가 하나이고, `payment`와 `merchant`는 열마다 주인이 있습니다. 결정 [0334](../../decisions/0334-each-table-of-payment-service-has-one-boundary-that-writes-it-and-a-test-reads-the-sql.md).
- **모든 서비스의 한도**: 동시에 64개 요청, 연결 풀 10개, 잠금 대기 1초, 문장 실행 10초. 한도를 넘은 요청은 503과 `Retry-After`로 답합니다.
- **서비스의 프로세스**: wallet-service, remittance-service, payment-service는 원장 대조 검사를 두 번째 프로세스에서 돌립니다. 같은 이미지를 `jobs` 명령으로 띄운 것이고, 연결 풀은 2개이며 요청을 받는 포트가 없습니다. 별도의 서비스가 아닙니다. 서비스의 데이터베이스와 마이그레이션, 신원을 함께 쓰고, 검사에 관한 요청은 모두 서비스가 답합니다. 결정 [0267](../../decisions/archive/0.23.0/0267-the-checks-against-the-ledger-run-in-a-process-of-their-own.md). money-service에도 이런 프로세스가 있고, 지급 묶음의 결제를 원장에 적습니다. [0291](../../decisions/archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md). 가맹점에 지급하는 작업은 payment-service 안에서 돌고, 자리를 하나로 정할 때까지는 설정으로 두 번째 프로세스에 옮길 수 있습니다. [0336](../../decisions/0336-one-setting-says-which-process-pays-the-merchants-until-it-was-measured.md). 작업 하나는 CronJob이 시작합니다. 매시간 money-query-service 이미지의 pod가 `forget-handled-recharges`를 연결 1개로 한 번 돌리고 끝나며, CronJob이 없는 곳에서는 서비스가 그 작업을 직접 시작합니다. 결정 [0268](../../decisions/archive/0.23.0/0268-one-scheduled-job-is-started-by-a-cronjob-and-a-service-without-one-starts-it-itself.md).

## 평가

| 능력 | 상태 | 근거와 범위 |
| --- | --- | --- |
| 문서가 코드에 있는 호출, 토픽, 저장소를 그대로 적고 있다 | Verified | `make verify`의 `docs` 단계가 Compose, 호출 목록, 코드에서 그림을 그리고, 다르면 실패합니다 |
| 다시 보낸 요청은 돈을 한 번만 움직인다 | Verified | money-service의 `tests/repeated_requests.rs`, remittance-service와 payment-service의 `tests/first_request.rs`. [테스트 문서](../../testing.md) 참고 |
| 두 쓰기 사이나 호출 앞뒤에서 프로세스가 죽어도 흐름은 원래 끝났을 모습으로 끝난다 | Verified | 네 서비스의 `tests/failpoints.rs`. 멈추는 지점은 [테스트 문서](../../testing.md)에 있습니다 |
| 서비스는 한도를 넘는 일을 쥐고 있지 않고 거절한다 | Verified | [부하 문서](../../load.md)의 2026-12-11 측정: Compose에서 서비스마다 인스턴스 하나 |
| 한 서비스의 인스턴스 여러 개가 동시에 돈다 | Implemented | 코드의 lease, advisory lock, `SKIP LOCKED`, 그리고 worker를 동시에 돌리는 테스트. 부하 측정은 모두 인스턴스 하나로 했습니다 |
| 서비스 내부의 의존 방향 | Implemented | 이것을 잡는 검사는 없습니다. [#506](https://github.com/chrysaor/jaypay-rs/issues/506)에서 점검합니다 |
| 실패하는 서비스를 호출자가 그만 부른다 | Planned | [#220](https://github.com/chrysaor/jaypay-rs/issues/220) |
| 지급 정지가 지급을 기록하는 곳과 보내는 곳에서 지켜진다 | Verified | money-service가 판단합니다. 정지 중에는 새 지급을 기록하지 않고 [`recording.rs`](../../../backend/services/money-service/tests/payout_batches/recording.rs), 묶음의 송금도 허가하지 않습니다 [`grants.rs`](../../../backend/services/money-service/tests/payout_batches/grants.rs). 정지 전에 허가가 커밋된 묶음은 나갈 수 있습니다 |
| payment-service가 결제, 가맹점, 정산을 한 서비스에 담고 있다 | Partial | 동작하지만 큽니다. 무엇을 떼어낼지는 [#483](https://github.com/chrysaor/jaypay-rs/issues/483)에서 정합니다 |
| payment-service의 경계는 자기 테이블과 열에만 쓴다 | Partial | [`architecture.rs`](../../../backend/services/payment-service/tests/architecture.rs)가 소스에서 쓰기 문장을 모두 읽고, 경계를 넘는 쓰기가 새로 생기거나, 주인 없는 테이블이 있거나, 읽지 못하는 문장이 있으면 실패합니다. 아직 경계를 넘는 문장은 거기에 적혀 있습니다. 읽기는 나누지 않았습니다 |

## 목표 구조

[0087](../../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md)에서 결정했습니다. 원장이 중심입니다. 흐름은 명령의 식별자를 붙여 HTTP로 원장에 요청하고, 원장은 같은 명령에 같은 결과를 답하며, 기록한 것을 사실로 발행해 독립된 독자들이 따라갑니다. [개발의 목표 구조](README.md#개발의-목표-구조)의 중심입니다.

- money-service는 원장 서비스가 됩니다. 충전 saga는 wallet-service로 옮겼습니다. [#360](https://github.com/chrysaor/jaypay-rs/issues/360)
- 원장에 쓰는 길은 서비스의 기록 함수 하나뿐이고, 이 함수는 검사를 거친 항목만 받습니다. [#357](https://github.com/chrysaor/jaypay-rs/issues/357)
- hold가 돈을 확정하거나 풀기 전에 따로 잡아 둡니다. [#358](https://github.com/chrysaor/jaypay-rs/issues/358)
- money-service는 원장의 지급 기록에서 한 번, 송신 허가에서 다시 한 번 지급을 허가합니다. banking-service는 그 허가가 있을 때만 보내고, 은행이 답하지 않은 지급은 다시 보내지 않습니다. [0172](../../decisions/archive/0.21.0/0172-money-service-permits-a-payout-twice-and-a-payout-the-bank-did-not-answer-for-is-not-sent-again.md)
- 제안 단계이고 결정되지 않은 것: payment-service에서 무엇을 떼어낼지([#483](https://github.com/chrysaor/jaypay-rs/issues/483)), 읽기 서비스 둘을 보고 서비스 하나로 합칠지([#25](https://github.com/chrysaor/jaypay-rs/issues/25)).

## 변화 이력

| 릴리스 | 변경 | 기록 |
| --- | --- | --- |
| 0.10.0 | 모든 서비스가 Rust 이미지로 돌고, Axon Server와 DynamoDB Local이 없어짐 | [0015](../../decisions/archive/0.10.0/0015-the-stack-runs-every-service-from-the-rust-images.md) |
| 0.10.0 | saga의 단계가 다른 서비스를 HTTP로 부름 | [0010](../../decisions/archive/0.10.0/0010-saga-steps-call-other-services-over-http.md) |
| 0.14.0 | 가맹점이 checkout session과 API 키로 결제를 받음 | [0044](../../decisions/archive/0.14.0/0044-a-merchant-takes-a-payment-through-a-checkout-session.md) |
| 0.15.0 | 정산이 자기 사이트에서 돌아감 | [0075](../../decisions/archive/0.15.0/0075-settlement-runs-on-a-site-of-its-own-whose-views-open-by-role-and-group.md) |
| 0.16.0 | money-service가 원장이 되고, 분개장이 기준이 됨 | [0087](../../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) |
| 0.17.0 | 서비스가 동시에 64개 요청만 처리하고 나머지는 거절함 | [0125](../../decisions/archive/0.17.0/0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md) |
| 0.24.0 (unreleased) | payment-service의 테이블마다 쓰는 경계가 하나로 정해짐 | [0334](../../decisions/0334-each-table-of-payment-service-has-one-boundary-that-writes-it-and-a-test-reads-the-sql.md) |
| 0.24.0 (unreleased) | 두 자리를 모두 잴 때까지 payment-service의 어느 프로세스가 가맹점에 지급할지를 설정으로 정함 | [0336](../../decisions/0336-one-setting-says-which-process-pays-the-merchants-until-it-was-measured.md) |

## 다음 단계

- [#357](https://github.com/chrysaor/jaypay-rs/issues/357), [#358](https://github.com/chrysaor/jaypay-rs/issues/358), [#359](https://github.com/chrysaor/jaypay-rs/issues/359), [#360](https://github.com/chrysaor/jaypay-rs/issues/360): 원장 서비스로 가는 단계들.
- [#275](https://github.com/chrysaor/jaypay-rs/issues/275): 결제, 송금, 은행 이체도 충전 saga와 같은 라이브러리 위에서 돕니다.
- [#220](https://github.com/chrysaor/jaypay-rs/issues/220): circuit breaker와 진행 중인 호출 수의 한도.
- [#506](https://github.com/chrysaor/jaypay-rs/issues/506): 0.19.0의 리팩토링. 서비스 내부의 층도 점검합니다.
- 0.21.0의 [#728](https://github.com/chrysaor/jaypay-rs/issues/728), [#729](https://github.com/chrysaor/jaypay-rs/issues/729), [#730](https://github.com/chrysaor/jaypay-rs/issues/730), 이어서 0.22.0의 [#731](https://github.com/chrysaor/jaypay-rs/issues/731)부터 [#735](https://github.com/chrysaor/jaypay-rs/issues/735)까지: 결정 0172의 정산 관문.
- [#483](https://github.com/chrysaor/jaypay-rs/issues/483): payment-service에 대한 결정.
