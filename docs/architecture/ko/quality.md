# 품질

무엇을 어떻게 시험하고, 어떤 주장에 어떤 근거가 있는지를 다룹니다. 세부 내용은 [테스트](../../testing.md), [부하](../../load.md), [트래픽](../../traffic.md), [CONTRIBUTING](../../../CONTRIBUTING.md#the-gate)의 The gate 절에 있습니다.

## 현재 구조

```mermaid
flowchart TB
  unit[domain의 단위 테스트] --> integration[컨테이너의 PostgreSQL과 Kafka를 상대로 한 서비스 테스트]
  integration --> fault[멈춤 지점 테스트와, 이벤트 순서를 바꿔 보는 속성 테스트]
  fault --> smoke[Compose와 로컬 클러스터에서 전체 스택 smoke 시험]
  smoke --> traffic[은행 장애를 섞은 트래픽과 돈 확인]
  traffic --> load[기준선과 비교하는 부하 측정]
```

현재 모습입니다. 아래로 갈수록 돌리는 비용이 크고 덜 자주 돕니다.

- **돈의 불변식**: 모든 이동은 한 번만 일어나고, 원장은 대차가 맞고, 지갑과 원장과 상대편 장부가 일치합니다. 테스트는 이것을 예시가 아니라 매 사례 뒤의 확인으로 적습니다.
- **일부러 내는 장애**: 모든 쓰기와 호출의 앞뒤에서 프로세스를 멈추고, 네트워크가 응답을 잃거나 늦추고, 요청이 임의의 순서로 또 동시에 도착합니다.
- **응답**: 서비스는 응답마다 상태와 본문을 파일과 비교합니다. 응답을 바꾸면 그 파일이 바뀝니다.
- **계약**: 이벤트는 스키마와 맞춰 보고, [API 계약](../../api-contract.md)의 endpoint 목록은 코드에서 씁니다.
- **gate**: `make verify`가 모든 검사를 돌리고, selftest가 검사마다 결함을 심어 실패하는지 확인합니다.
- **규칙**: 실패하는 테스트를 먼저 쓰고, 시간에 기대는 테스트는 push 전에 다섯 번 이상 돌립니다.
- **부하**: 도구가 초당 충전, 결제, 송금 수를 재고, 어떤 컴퓨터에서 잰 것인지 적힌 기준선과 비교합니다.

## 평가

| 장애 또는 주장 | 상태 | 근거와 범위 |
| --- | --- | --- |
| 두 쓰기 사이나 호출 앞뒤에서 프로세스가 죽는다 | Verified | money-service, remittance-service, payment-service, banking-service의 `tests/failpoints.rs` |
| 요청, 반복, 백그라운드 작업이 임의의 순서로 온다 | Verified | 세 서비스의 `tests/orders_of_events.rs`. 사례마다 이벤트 30개까지 |
| 네트워크가 은행의 응답을 잃거나 늦추거나 끊는다 | Verified | money-service의 `tests/network_faults.rs` |
| 풀의 연결이 모두 쓰이고 있거나 잠금이 잡혀 있다 | Verified | 공용 라이브러리의 `tests/database_pool.rs`와 `tests/database_locks.rs`, 그리고 [테스트](../../testing.md)에 적힌 서비스별 테스트 |
| Kafka가 레코드를 다시 보내거나 읽을 수 없는 레코드를 보낸다 | Verified | 두 독자의 `tests/kafka.rs` |
| 은행 장애를 섞은 트래픽 아래의 전체 스택 | Partial | `make traffic`이 돈을 확인합니다. 사람이 시작하고, 이를 돌리는 workflow는 없습니다 |
| 두 트랜잭션이 교착한다 | Partial | 세고 응답합니다. money-service의 `tests/lock_order.rs`가 지갑과 잔액 행의 잠금 순서를 확인하고, 그 밖의 잠금 순서를 확인하는 것은 없습니다 |
| 정지, 해제, 은행으로의 두 번째 시도의 단계가 어떤 순서로든 온다 | Partial | `models` 단계는 [테스트](../../testing.md#models)에 설명된 정산 규칙을 검사합니다. 모델은 코드와 따로이고, 코드의 테스트는 [#729](https://github.com/chrysaor/jaypay-rs/issues/729), [#730](https://github.com/chrysaor/jaypay-rs/issues/730), [#731](https://github.com/chrysaor/jaypay-rs/issues/731)에서 더합니다 |
| 백엔드 변경이 없어도 CI가 오프라인 지식 검색을 검사한다 | Verified | 독립된 `knowledge` 작업이 에이전트의 잠금 파일로 `make knowledge`를 실행합니다. |
| 스택을 느리게, 재시작과 튀는 시계를 섞어 돌린다 | Planned | [#344](https://github.com/chrysaor/jaypay-rs/issues/344) |
| 사이트가 브라우저에서 동작한다 | Planned | [#343](https://github.com/chrysaor/jaypay-rs/issues/343) |
| PostgreSQL이 장애 조치되거나 볼륨을 잃는다 | Not Implemented | [#240](https://github.com/chrysaor/jaypay-rs/issues/240)이 훈련을 계획합니다 |
| 영역 하나나 클러스터 전체를 잃는다 | Not Implemented | 아직 이슈가 없습니다 |
| 지연 시간이나 처리량의 목표가 정해져 있다 | Not Implemented | 기준선은 스택이 하는 만큼을 말할 뿐, 해야 하는 만큼을 말하지 않습니다 |

## 목표 구조

- 릴리스마다 그 전에 스택을 느리게, 재시작과 튀는 시계를 섞어 돌리는 검사. [#344](https://github.com/chrysaor/jaypay-rs/issues/344)
- 브라우저 테스트가 정산 사이트, 승인, 환불, 가맹점 콘솔, 상점을 덮습니다. [#343](https://github.com/chrysaor/jaypay-rs/issues/343)
- 모든 서비스가 endpoint를 OpenAPI로 설명합니다. [#245](https://github.com/chrysaor/jaypay-rs/issues/245)
- 제안 단계이고 결정되지 않은 것: 릴리스를 재는 기준이 되는 지연 시간과 처리량의 목표.

## 변화 이력

| 릴리스 | 변경 | 기록 |
| --- | --- | --- |
| 0.11.0 | cargo-deny가 gate에서 돎 | [0021](../../decisions/archive/0.11.0/0021-cargo-deny-checks-the-rust-dependencies.md) |
| 0.16.0 | 검사가 바뀔 수 있을 때 CI가 gate의 selftest를 돌림 | [0105](../../decisions/archive/0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) |
| 0.16.0 | 이벤트 스키마가 파일이 되고 gate가 코드와 맞춰 봄 | [0109](../../decisions/archive/0.16.0/0109-the-schemas-of-the-events-are-files-in-the-repository-and-no-registry-server-runs.md) |
| 0.17.0 | 원장이 낸 사실의 전달을 이벤트 id로 확인 | [0116](../../decisions/archive/0.17.0/0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md) |
| 0.19.0 | 테스트가 Java 릴리스 없이 각 서비스를 자기 기준으로 설명 | [#410](https://github.com/chrysaor/jaypay-rs/issues/410) |

버그가 gate를 통과한 뒤 더한 테스트는 [회고](../../retrospectives/README.md)에 적혀 있습니다.

## 다음 단계

- [#344](https://github.com/chrysaor/jaypay-rs/issues/344): 느린 스택.
- [#343](https://github.com/chrysaor/jaypay-rs/issues/343): 브라우저 테스트.
- [#245](https://github.com/chrysaor/jaypay-rs/issues/245): OpenAPI.
