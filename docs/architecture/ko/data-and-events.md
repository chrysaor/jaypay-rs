# 데이터와 이벤트

돈의 기록이 어디에 있고, 누가 어떤 데이터를 갖고, 메시지가 무엇을 보장하는지를 다룹니다. 세부 내용은 [메시지 보장](../../message-guarantees.md), [이벤트](../../events.md), [변경 기록](../../change-records.md), [흐름별 상태](../../flow-states.md#ledger)의 Ledger 절에 있습니다.

## 현재 구조

```mermaid
flowchart LR
  request[id가 붙은 요청] --> tx[한 트랜잭션: 상태, 원장 기록, 메시지]
  tx --> outbox[(PostgreSQL의 outbox와 이벤트)]
  outbox -->|적어도 한 번| kafka[(Kafka)]
  kafka --> inbox[inbox가 있는 독자]
  inbox --> readmodel[(조회 모델)]
  tx -.->|최선을 다해| steps[관리자 콘솔용 흐름 단계]
```

현재 모습입니다.

- **소유**: 서비스는 자기 데이터베이스만 읽고 씁니다. 다른 서비스는 HTTP로 묻거나 이벤트를 따라갑니다.
- **원장**: money-service가 복식부기 분개장을 갖고 있고, 모든 잔액의 기준은 분개장입니다. 지갑은 잔액이 바뀐 이유마다 이벤트도 남깁니다. hold는 분개 없이 지갑의 금액을 따로 잡아 두고, 차감은 잔액에서 잡아 둔 금액을 뺀 만큼만 가져갑니다. hold의 확정은 hold를 끝내는 거래 안에서 분개를 기록합니다. 기한까지 아무도 끝내지 않은 hold는 money-service의 주기 작업이 만료시키고, 잡아 둔 금액을 다시 쓸 수 있게 돌려놓습니다.
- **변경의 식별자**: 돈을 바꾸는 모든 변경에는 요청 id가 있고, 이 id는 행을 지우지 않는 테이블의 키입니다. 그래서 얼마나 오래 뒤에 다시 와도 아무것도 움직이지 않습니다. 원장에 보낸 명령은 내용의 지문과 함께 저장되고, 같은 id에 다른 내용이 오면 거절합니다.
- **원장의 사실**: 기록된 분개마다 그 사실 `ledger.entry-posted`를 같은 트랜잭션에서 outbox에 쓰고 이벤트 id를 남기며, 사실은 적어도 한 번 `jaypay.ledger.entries`에 도착합니다. 명령의 답을 잃은 호출자는 명령의 식별자로 원장에 결과를 묻습니다. wallet-service가 사실의 첫 독자입니다: 충전 saga는 credit, hold, release의 사실을 inbox로 받아 답과 같은 전이로 넘기고, 둘 중 먼저 온 것이 충전을 진행시킵니다.
- **두 가지 보장**: 잃으면 돈이 달라지는 메시지는 같은 트랜잭션에서 쓴 테이블에서 기다리다가 적어도 한 번 보내집니다. 흐름 단계는 일어난 일을 보여 줄 뿐이어서 Kafka가 받지 않으면 버립니다.
- **독자**: 독자는 inbox로 두 번째 사본을 거절하고, 읽을 수 없는 레코드는 테이블에 따로 세워 두고 계속 갑니다.
- **이벤트**: 버전이 있는 봉투 하나를 씁니다. 스키마는 이 저장소의 파일이고, 레지스트리 서버는 없습니다.
- **스키마**: 변경은 앞으로만 가고, 이전 릴리스가 새 릴리스가 남긴 스키마에서 돌아야 합니다. 규칙은 모두 서비스 코드에 있고 트리거는 없습니다.
- **누가 바꿨는가**: 사람이 한 변경은 그 변경의 트랜잭션 안에서 사람, 사유, 증거와 함께 저장됩니다.
- **지급 중지**: 새 지급을 시작할지 어느 서비스가 정하는지는 payment-service의 한 행이 말하고, 그 상태는 payment-service에서 멈춤을 거쳐 money-service로 앞으로만 갑니다. payment-service는 그 행이 money-service를 가리킬 때만 새 지급을 시작하고, 다른 상태에서는 모두 닫힙니다. money-service는 제어 행 하나와 원인마다 차단 하나를 갖고, 새 지급 전표는 모두 자기 트랜잭션에서 그 제어 행을 읽습니다. [0174](../../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md)와 [0175](../../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md)를 보세요. 아무도 쓴 적 없는 데이터베이스는 money-service에서 시작합니다. 마이그레이션이 제어를 강제 상태로 만들고, payment-service는 첫 지급 전에 그 제어를 한 번 채택합니다. [0210](../../decisions/archive/0.22.0/0210-a-new-database-starts-with-the-payout-control-enforced-and-payment-service-adopts-it-once.md)을 보세요. 이미 쓰던 환경은 따로 결정해 0.21.0으로 이관하며, 그 전에는 payment-service가 시작하지 않습니다. [0211](../../decisions/archive/0.22.0/0211-payment-service-does-not-start-on-payout-stops-that-were-not-handed-over.md)을 보세요.
- **지급의 견적**: payment-service는 지급의 견적마다 세대와 수수료를 보관하고, 원장의 답은 요청한 세대에 대해서만 받아들입니다. 그래서 앞선 견적에 대한 답은 아무것도 바꾸지 않고, 원장이 기록됐다고 답하지 않은 견적으로는 송금을 요청하지 않습니다. [0176](../../decisions/archive/0.21.0/0176-a-payout-is-asked-by-the-generation-of-its-quote.md)을 보세요.
- **환불의 쪽**: 환불이 그 결제의 지급 전인지 후인지는 money-service가 debit의 잠금 아래에서 판정하고 payment-service는 그 답을 따릅니다. 환불마다 처음 물은 쪽을 행에 남깁니다. [0177](../../decisions/archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md)을 봅니다. 환불을 한 번도 보낸 적 없는 데이터베이스는 이 방식으로 시작합니다. 보낸 적이 있는 데이터베이스는 0.21.0으로 전환하며, 그 전에는 payment-service가 시작하지 않습니다. [0214](../../decisions/archive/0.22.0/0214-payment-service-sends-a-refund-only-by-the-ledger-and-does-not-start-on-a-database-that-was-not-turned-to-it.md)를 봅니다.
- **옛 충전**: wallet-service가 충전을 넘겨받기 전에 money-service가 시작한 충전은 아무것도 바꾸지 않는 행 하나 아래에서 한 번 은퇴합니다. [0170](../../decisions/archive/0.20.0/0170-money-service-retires-its-old-top-ups-once-under-a-record-and-wallet-service-certifies-its-copy-against-it.md)을 봅니다. money-service가 충전을 한 번도 시작한 적 없는 데이터베이스는 은퇴한 채로 시작합니다. 마이그레이션이 admission을 닫고 그 행을 씁니다. 옛 충전이 하나라도 있는 데이터베이스는 0.21.0으로 은퇴하며, 그 전에는 money-service가 시작하지 않습니다. [0233](../../decisions/archive/0.22.0/0233-a-new-database-starts-with-the-old-top-ups-retired-and-money-service-does-not-start-on-one-that-is-not.md)를 봅니다. 그 뒤의 릴리스도 그런 데이터베이스에서는 시작하지 않습니다. wallet-service는 이제 아무것도 복사하거나 비교하지 않습니다. 복사된 `top_up` 행이 목록과 반복 요청에 답하고, 새 `requestId`는 은행에 묻기 전에 원장이 그 쓰임을 알려 줍니다. 데이터베이스에 남는 인증은 0.22.0이 그 위에서 충전을 시작할 수 있게 하는 용도뿐입니다.
- **충전 요청 번호 선점**: wallet-service가 은행 출금을 요청하기 전에 money-service가 요청 번호를 선점한다. 선점과 잔액 변경에 원장의 같은 고유 제약이 적용된다. 선점은 분개하지 않는다. [흐름 상태](../../flow-states.md#how-wallet-service-does-it)를 참고한다.
- **보관 기간**: 끝난 saga와 처리한 메시지 30일, 브로커 7일, 금융 명령의 식별자는 그 기록이 남아 있는 동안.
- **가맹점 미수금 손실 처리**. 분개장은 해당 가맹점의 `MERCHANT_WRITE_OFF_EXPENSE`를 차변에, 같은 금액의 `MERCHANT_RECEIVABLES`를 대변에 기록합니다. 비용은 원장 대사에 반영됩니다. 회수와 손실 처리는 비활성 상태이며 격리된 모의 증빙으로 검증합니다. [원장 운영 절차](../../runbooks/ledger-reconciliation.md#read-the-runs)를 참고하세요.

## 평가

| 능력 | 상태 | 근거와 범위 |
| --- | --- | --- |
| 요청, 반복, 백그라운드 작업이 어떤 순서로 와도 잔액, 원장, 상대편 장부가 맞는다 | Verified | money-service, remittance-service, payment-service의 `tests/orders_of_events.rs`: PostgreSQL과 다른 서비스의 대역을 상대로 한 속성 테스트 |
| 반복된 메시지는 얼마나 오래됐든 돈을 움직이지 않는다 | Verified | [메시지 보장](../../message-guarantees.md)에 적힌 테스트. 행을 지우기도 하는 수신자에 대한 것입니다 |
| 장부와 원장이 어긋난 가맹점만 지급이 멈춘다 | Verified | payment-service의 `tests/merchant_reconciliation.rs`와 `tests/settlement.rs` |
| inbox는 브로커가 레코드를 보관하는 기간보다 오래 메시지를 기억한다 | Verified | 브로커에 보관 기간이 없거나 그 기간이 더 짧지 않으면 gate가 실패합니다 |
| 이벤트 스키마가 발행자가 쓰는 내용과 맞는다 | Verified | `tests/event_schemas.rs`, `tests/shapes.rs`, 그리고 `docs` 단계의 `scripts/verify/events.py` |
| 매분 모든 인스턴스를 통틀어 한 번의 실행이 원장을 대사하고, 끝나지 않은 실행은 통과하지 않는다 | Verified | money-service의 `tests/reconciliation_runs.rs`, [0163](../../decisions/archive/0.20.0/0163-a-reconciliation-of-the-ledger-is-a-kept-run-that-one-instance-claims-for-each-minute.md) |
| 지급 중지와 새 지급 전표는 한 행으로 순서가 정해지고, 차단은 그 원인이 허용하는 방법으로만 풀린다 | Verified | money-service의 `tests/payout_control.rs`와 `tests/reconciliation_runs.rs`, [0174](../../decisions/archive/0.21.0/0174-a-new-payout-entry-reads-one-control-row-and-a-block-of-the-payouts-has-one-cause.md) |
| 0.21.0으로 이관한 뒤에는 money-service의 제어만 새 지급을 정하고, payment-service에 남은 중지는 이력이다 | Verified | 0.21.0의 이관이 남긴 행으로 실행하는 payment-service의 `tests/payout_authority.rs`와, money-service를 자기 데이터베이스에서 실행하는 `tests/payout_control_of_money.rs`, [0175](../../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md)와 [0213](../../decisions/archive/0.22.0/0213-payment-service-starts-a-payout-only-by-the-payout-control-of-money-service.md). 아직 이관한 환경은 없습니다 |
| 옛 충전이 없는 데이터베이스는 은퇴한 채로 시작하고, 옛 충전의 흔적이 하나라도 있는 데이터베이스는 그대로 남으며, money-service는 은퇴한 데이터베이스에서만 시작한다 | Verified | saga의 끝마다 남는 행으로 실행하는 money-service의 `tests/top_ups_of_a_new_database.rs`, 마이그레이션이 도는 동안 시작되는 충전과 동시에 도는 두 마이그레이션 포함, 그리고 바이너리를 실행하는 `tests/start_before_the_retirement.rs`, [0233](../../decisions/archive/0.22.0/0233-a-new-database-starts-with-the-old-top-ups-retired-and-money-service-does-not-start-on-one-that-is-not.md). 이 마이그레이션이 은퇴시킨 데이터베이스에서 0.21.0의 코드를 손으로 한 번 실행했고, 남겨 둔 테스트가 이를 반복하지는 않습니다 |
| 새 `requestId`는 다른 흐름이 쓰지 않았다고 원장이 답한 뒤에만 충전을 시작하고, 복사된 옛 충전은 다시 청구되지 않으며, wallet-service 0.22.0은 이 릴리스가 만든 데이터베이스에서 충전을 시작한다 | Verified | 로컬 서버가 money-service 역할을 하는 wallet-service의 `tests/top_up_saga.rs`: 목록과 반복 요청에서의 0.21.0 사본 행, 아무도 인증하지 않은 사본, 원장이 알려 주는 쓰임 각각. 그리고 0.22.0의 문장으로 인증을 읽는 `tests/rollback_to_0_22_0.rs`. 0.22.0의 바이너리를 실행하는 테스트는 없습니다 |
| 통화마다 그 통화의 줄만으로 합이 0이 되고, 줄이 없는 entry와 모르는 account type의 줄을 찾아내며, 모든 account type이 자기 통제를 밝힌다 | Verified | money-service의 `tests/reconciliation_invariants.rs`, [0164](../../decisions/archive/0.20.0/0164-the-reconciliation-of-the-ledger-checks-each-currency-by-itself-and-every-account-type-states-its-control.md) |
| 원장을 은행 잔액과 비교한다 | Implemented | [0080](../../decisions/archive/0.15.0/0080-money-service-compares-the-bank-account-of-the-ledger-with-the-balance-of-the-bank.md). 하루치 비교는 전날 저장한 합계 뒤의 기록만 읽습니다. [0121](../../decisions/archive/0.17.0/0121-the-comparison-of-the-bank-balance-keeps-its-sums-and-reads-what-came-since.md). 큰 원장에서 부하를 준 속도는 다시 재지 않았습니다. [#457](https://github.com/chrysaor/jaypay-rs/issues/457) |
| 모든 이벤트가 봉투에 담겨 쓰인다 | Partial | 독자는 두 모양을 모두 읽습니다. 발행자가 어디까지 왔는지는 [이벤트](../../events.md)에 있습니다. [#413](https://github.com/chrysaor/jaypay-rs/issues/413) |
| 릴리스된 마이그레이션은 바뀌지 않는다 | Verified | gate의 `migrations` 단계 |
| money-service는 자신이 만들어진 마이그레이션 위에서만 서비스한다 | Verified | money-service의 `tests/start_checks.rs`, [0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) |
| 이전 릴리스가 새 스키마에서 돈다 | Implemented | [CONTRIBUTING](../../../CONTRIBUTING.md#schema-changes)의 규칙입니다. 이전 이미지를 새 스키마에서 띄워 보는 검사는 없습니다 |
| 원장의 답과 분개의 사실 중 무엇이 먼저 오든 충전은 한 번만 진행되고, 같은 사실이 다시 와도 아무것도 바꾸지 않는다 | Verified | PostgreSQL에서 도는 wallet-service의 `tests/top_up_saga.rs`, 레코드는 money-service가 쓰는 타입으로 만든다 |
| wallet-service의 충전 가운데 아직 바뀔 수 있거나 열린 finding이 있는 것마다 원장이 가진 기록과 비교하고, 지난 바퀴 뒤에 분개장에 들어온 충전 분개마다 충전과 비교한다. 한 바퀴는 매시간 시작하고 여러 인스턴스가 이어 간다 | Partial | PostgreSQL과 money-service의 경로를 상대로 도는 wallet-service의 `tests/ledger_pass.rs`와 `tests/old_top_ups_read_again.rs`. 한 바퀴에는 공통 기준 시점이 없고, 일치했고 더 움직이지 않는 충전과 옛 분개는 [#899](https://github.com/chrysaor/jaypay-rs/issues/899)의 lap이 거기에 이를 때에만 다시 읽으며 그 시간은 재지 않았고, 원장의 복원은 watermark가 뒤로 가거나 walk가 거절되거나 incarnation이 다를 때만 알아챕니다. [한계](../../limitations.md#wallet-service) 참고. [0208](../../decisions/archive/0.22.0/0208-a-top-up-is-compared-with-the-ledger-only-when-it-did-not-move-between-two-reads.md), [0209](../../decisions/archive/0.22.0/0209-a-pass-over-the-top-ups-goes-on-across-instances-and-a-finding-is-cleared-only-when-seen-mended.md), [0257](../../decisions/0257-a-pass-over-the-top-ups-reads-the-new-entries-the-listed-top-ups-and-the-open-findings.md), [0258](../../decisions/0258-the-old-top-ups-and-the-old-entries-are-read-again-in-a-lap-that-begins-anew-when-the-ledger-went-back.md)에서 결정. [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| remittance-service의 목록에 있는 송금마다 그 상태가 요구하는 분개와 분개 하나씩 비교하고, 지난 바퀴 뒤에 분개장에 들어온 송금 분개마다 송금과 비교한다. 한 바퀴는 매시간 시작하고 여러 인스턴스가 이어 간다 | Partial | PostgreSQL과 money-service의 경로를 상대로 도는 remittance-service의 `tests/ledger_pass.rs`, `tests/old_remittances_read_again.rs`, `tests/old_entries_read_again.rs`, `tests/scheduled_job.rs`, `tests/ledger_findings.rs`, 그리고 `alerts.test.yml`의 경보 둘. 한 바퀴에는 공통 기준 시점이 없고, 일치했고 더 움직이지 않는 송금은 [#899](https://github.com/chrysaor/jaypay-rs/issues/899)의 lap이 거기에 이를 때에만 다시 읽으며 그 시간은 재지 않았고, 어느 송금도 가리키지 않는 분개장의 옛 분개는 그 lap이 거기에 이를 때에만 찾으며, 은행에 대해서는 아무것도 말하지 않고, 검사를 멈추거나 실행을 요청하는 경로가 아직 없습니다. [한계](../../limitations.md#remittance-service) 참고. [0259](../../decisions/0259-a-remittance-is-judged-against-the-entries-its-state-asks-for-and-stays-listed-until-both-rest.md), [0260](../../decisions/0260-a-scheduled-job-starts-once-in-a-slot-and-a-pause-ends-its-open-run-incomplete.md), [0262](../../decisions/0262-a-pass-over-the-remittances-walks-the-new-entries-compares-the-listed-remittances-and-looks-again-at-those-that-moved.md), [0263](../../decisions/0263-a-finding-of-a-remittance-is-accepted-as-it-is-shown-and-an-entry-alone-only-after-the-ledger-was-asked.md), [0265](../../decisions/0265-the-old-remittances-are-read-again-in-a-lap-and-what-it-finds-is-listed.md), [0264](../../decisions/0264-the-lap-over-the-remittances-reads-the-whole-journal-by-key-and-keeps-only-entries-alone-that-are-new.md)에서 결정, [#899](https://github.com/chrysaor/jaypay-rs/issues/899) |
| payment-service의 결제마다 원장이 가진 차감 기록과 지급 기록을 한 번 비교하고, 열려 있거나 어긋난 동안은 다시 비교하며, 옛 결제도 한 바퀴가 끝날 때마다 조금씩 차례로 다시 비교하고, 분개장에 새로 생긴 결제와 환불의 분개마다 결제와 환불과 비교하고, 환불마다 원장이 기록한 것과 비교한다. 한 바퀴는 매시간 시작하고 여러 인스턴스가 이어 간다 | Partial | PostgreSQL에서 money-service와 함께 도는 payment-service의 `tests/ledger_pass.rs`, `tests/ledger_walk.rs`, `tests/payouts_against_the_ledger.rs`, `tests/old_payments_read_again.rs`, `tests/refunds_against_the_ledger.rs`, `tests/refund_entries.rs`. 한 바퀴의 결과는 그 바퀴가 읽은 결제와 환불과 분개만 말하고, dump로 다른 서버에 옮긴 뒤에는 한동안 분개장을 훑을 수 없습니다. [한계](../../limitations.md#payment-service) 참고. [0215](../../decisions/archive/0.22.0/0215-the-check-of-the-payments-reads-what-is-new-and-a-pass-speaks-only-for-what-it-read.md), [0216](../../decisions/archive/0.22.0/0216-a-place-in-the-journal-is-given-up-for-good-and-an-entry-without-a-payment-is-asked-for-again.md), [0218](../../decisions/archive/0.22.0/0218-the-refunds-are-checked-by-the-pass-over-the-payments-and-a-phase-clears-only-what-it-judged.md)에서 결정. [#688](https://github.com/chrysaor/jaypay-rs/issues/688) |
| 원장이 발행한 이벤트를 독자가 빠짐없이 반영했다 | Planned | [0116](../../decisions/archive/0.17.0/0116-the-delivery-of-the-facts-of-the-ledger-is-checked-by-the-ids-of-the-events-not-by-their-count.md)에서 결정. [#453](https://github.com/chrysaor/jaypay-rs/issues/453) |
| 데이터베이스를 특정 시점으로 복구한다 | Planned | [#240](https://github.com/chrysaor/jaypay-rs/issues/240). 지금은 데이터 볼륨을 복사하는 것이 없습니다. [클러스터 상태](../../cluster-state.md#gaps) 참고 |

## 목표 구조

- 원장은 기록한 것을 사실로 발행하고, 명령의 결과를 그 식별자로 답합니다. [#359](https://github.com/chrysaor/jaypay-rs/issues/359)
- money-service는 은행 거래를 예상 자금 이동과 원장 행에 연결하는 불변 배분 기록을 저장할 수 있습니다. 배분 경로는 테스트에서 검증합니다. [0200](../../decisions/archive/0.22.0/0200-cash-reconciliation-allocates-each-movement-once.md)
- banking-service는 은행이 발행했다고 말한 명세서 목록을 받은 명세서와 따로 보관하고, 둘 다 money-service가 읽을 수 있게 엽니다. money-service는 1분마다 둘을 읽어 날마다 따로, 목록에 있는 그 명세서인지와 합이 맞는지 확인하고 `cash_statement_pin`에 고정합니다. 확인하지 못한 날은 그 날만 멈추고, 전날 마감 잔액으로 시작하지 않는 첫 날부터는 합계만 기다립니다. [0224](../../decisions/archive/0.22.0/0224-a-day-the-pass-cannot-verify-holds-only-itself.md) 각 줄은 같은 요청을 가리키는 원장 분개와 짝짓고, 짝이 없는 것은 `cash_item`에 열린 채로 남깁니다. 예약된 지급의 분개는 영수증의 은행 거래 번호를 가진 줄과만 짝짓습니다. [0230](../../decisions/archive/0.22.0/0230-a-reserved-payout-is-matched-only-with-the-line-its-receipt-names.md) 회원 간 송금의 두 분개처럼 은행에 반대쪽이 없는 한 업무의 두 항목은, 그 업무의 기록이 끝났다고 말할 때 `cash_internal_pair`에 한 쌍으로 닫습니다. [0223](../../decisions/archive/0.22.0/0223-two-items-the-bank-has-no-other-side-of-are-closed-by-the-records-of-their-business.md) 한 번 살펴본 끝에는 날마다, 시작 이후 원장과 은행이 열린 항목만큼만 다르게 움직였는지를 따져 그 결과를 `cash_bridge_result`에 덧붙이고, 앞선 결과는 고치지 않습니다. [0227](../../decisions/archive/0.22.0/0227-each-day-of-the-matching-has-a-result-that-is-added-to-and-never-changed.md) 조회 둘이 결과와 열린 항목을 보여 줍니다. 판정은 여전히 날마다 하는 잔액 비교가 합니다. [#687](https://github.com/chrysaor/jaypay-rs/issues/687)
- money-service의 테스트는 첫 지급 시도에 PostgreSQL 공유 한도를 적용합니다. 각 예약은 통화와 가맹점의 한도 안에서 지급 의무와 시도를 한 번만 기록합니다. [0203](../../decisions/archive/0.22.0/0203-payout-reservations-share-a-durable-budget.md)
- money-service 데이터베이스에서 승인하면 [0203](../../decisions/archive/0.22.0/0203-payout-reservations-share-a-durable-budget.md)의 한도 잠금 아래 전체 KRW 한도와 가맹점 한 곳의 KRW 한도를 함께 변경합니다. 같은 트랜잭션에서 수정할 수 없는 승인 기록을 남깁니다. 승인 응답에는 두 한도의 변경 전후 값이 포함되며, 기존 승인자가 재시도하면 같은 결과를 반환합니다. 기존 사용량은 유지됩니다.
- money-service는 묶음용 지급을 기록하고, 자기 행으로 가맹점과 지급일마다 묶음 하나를 만들며, 사용량 한 행에 맞춰 송금을 허가할 수 있습니다. 전체 한도와 묶음 최대 금액이 이를 제한합니다. 가맹점 잠금이 묶음 만들기, 허가, 닫기의 순서를 정하고 사용량 행은 마지막에 잠급니다. 이 경로는 꺼져 있으며, 아직 묶음을 보내거나 닫는 코드는 없습니다. [묶음](../../flow-states.md#batches-of-the-payouts)과 [0291](../../decisions/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md)을 참고하세요.
- 정기 대사에서 지급 회차를 확정하는 기능은 기본적으로 꺼져 있습니다. 이 기능을 켜면 검증하는 동안 새 지급 분개와 최초 송금 허가를 보류합니다. 유효한 검증 결과에 불일치가 없으면 통화와 가맹점의 회차를 함께 넘깁니다. [지급 보류](../../flow-states.md#blocks-of-the-payouts)를 참고하세요.
- banking-service 테스트는 첫 지급 시도에 가맹점의 수취 계좌 등록 ID를 변경할 수 없는 참조로 기록합니다. 재시도는 처음 기록한 수취 계좌를 유지합니다. [0204](../../decisions/archive/0.22.0/0204-banking-keeps-the-first-payout-attempt.md)
- 은행 서비스는 모의은행에서 확정한 취소 증거를 자금 이동 증거와 별도로 전달합니다. 원장은 미해결 사용량만 한 번 돌려주고 원래 회차의 사용량을 유지합니다. 상충하는 증거가 들어오면 예약을 다시 보류합니다. [0245](../../decisions/0245-release-unresolved-usage-on-a-proven-cancellation.md) 원장은 은행의 확정된 거절도 같은 방식으로 받고, 둘 중 무엇이 예약을 닫았는지 기록합니다. [0284](../../decisions/0284-the-ledger-closes-a-reservation-on-a-proven-refusal-and-records-how-it-closed.md) 은행 서비스는 거절도 취소와 같은 방식으로 증명한 뒤에 전달하고, 은행의 답은 바로 앞의 답과 다를 때만 남깁니다. [0285](../../decisions/0285-banking-service-delivers-a-proven-refusal-and-records-an-answer-of-the-bank-only-when-it-changes.md)
- `failpoints` 빌드의 격리 시험에서 모의 은행의 검증된 자금 이동을 확정합니다. 원장은 증거와 분개를 함께 기록하고 미확정 지급 한도를 한 번 해제합니다. 원래 회차의 사용량은 유지됩니다. [시험](../../testing.md#models)을 참고하세요.
- 원장은 예약된 지급 시도에 대해 인증된 지급 증거를 받습니다. 은행 거래 번호, 확정 명령, 순지급액 분개를 함께 기록합니다. 같은 증거를 다시 받아도 한 번만 기록합니다. 일반 빌드에서는 자금 이동이 확정되어 기록되면 미확정 지급 한도에 여유가 생깁니다. 원장에 보류가 기록되면 회차가 바뀌어도 해당 예약은 미확정 지급 한도에 포함됩니다. 최초 회차의 사용량에는 지급액이 계속 포함됩니다.
- 은행 조회 결과와 증거 전달 작업을 함께 저장합니다. 임대가 만료되면 다른 인스턴스가 같은 증거만 다시 보낼 수 있습니다. 증거가 충돌하면 검토 대상으로 남깁니다. 지급 확정 뒤에도 보류가 도착할 수 있습니다. 원장에 보류가 기록된 시점부터 한도에 다시 포함하며 기존 허가는 유지합니다. 증거와 보류 전달, 신규 송금은 꺼 둡니다.
- 은행 서비스는 요청 번호가 같은 일반 이체와 지급 시도를 순서대로 처리합니다. 두 기록이 이미 겹치면 일반 조회와 취소를 차단합니다. 구버전의 쓰기 권한은 별도로 차단해야 합니다.
- 지급 준비와 모의 송금은 기본적으로 꺼져 있습니다. 검증된 결제 서비스의 요청에 허가가 있고, 키 잠금 아래에서 그 키의 은행 기록, 증거, 전달, 보류 기록이 없음을 확인한 트랜잭션에서만 모의은행에 한 번 송금합니다. 확정된 지급과 일치하는 전액 반환은 한 번만 역분개합니다. 이때 일반 송금은 송금 서비스가 요청한 승인 건으로 제한합니다. 은행은 첫 준비 요청의 제어 값을 지급 시도와 함께 저장합니다. 원장은 첫 허가와 한도 차감을 한 트랜잭션으로 기록합니다. 다시 온 준비 요청은 은행에 그 키의 기록이 없으면 요청이 가져온 제어 값으로 원장에 다시 묻고, 기록이 있으면 은행에 조회만 합니다. 송금을 기록하는 트랜잭션이 예약의 제어 리비전을 시도에 적습니다. [0272](../../decisions/0272-an-open-reservation-is-granted-again-and-a-key-is-sent-only-while-the-bank-has-no-record-of-it.md)를 참고하세요.
- 결제 서비스는 원장에 결과가 나타날 때까지 준비를 맡긴 결제의 준비 요청을 실행마다 방금 읽은 제어 리비전으로 다시 보냅니다. 원장 증거가 지급 요청과 일치할 때 한 번만 정산을 완료합니다. 첫 조회에서 전액 반환까지 확인된 경우에도 정산 기록을 유지하고 반환을 별도로 표시합니다. 나중에 생긴 반환은 결제 서비스가 자기 자리 뒤로 분개장에 새로 적힌 분개를 읽어 알게 되고, 그 분개가 가리키는 지급만 원장에 묻습니다. [0290](../../decisions/0290-settlement-reads-the-journal-of-the-ledger-from-its-own-place-to-hear-of-a-return.md)
- 이 제한이 적용된 일반 송금 요청이 처음 들어오면 은행 서비스는 송금 서비스에서 출금이 확정되고 상태가 `TRANSFERRING`인지 확인합니다. 승인과 송금 요청, 전송 허가를 한 트랜잭션에 기록합니다.
- `failpoints` 빌드의 격리 시험에서 모의 은행의 전액 반환을 지급 확정 분개의 역분개로 기록합니다. 역분개로 원래 지급의 정산 대기 잔액이 다시 생기며, 기존 지급 확정 기록과 회차 사용량은 유지됩니다. [시험](../../testing.md#models)을 참고하세요.
- banking-service 테스트는 각 조회 결과를 원래 지급 시도에 추가로 기록합니다. 원장에서 자금 이동을 확정하거나 미확정 지급 한도를 해제하려면 별도로 검증한 증거가 필요합니다. [0206](../../decisions/archive/0.22.0/0206-recover-a-prepared-payout-without-repeating-permission-to-send.md)
- banking-service 시험은 보류된 지급 시도의 최초 사유, 담당자와 검토 기한을 보존합니다. 저장된 보류 기록은 새 허가 요청과 증거 조회를 차단하며 은행 조회 결과는 계속 기록할 수 있습니다. [시험](../../testing.md#models)을 참고하세요.
- 격리 시험은 최초 지급 허가와 같은 잠금을 사용해 은행의 보류 건을 원장에 반영합니다. 원장에 보류가 커밋되면 신규 허가와 지급 처리가 차단됩니다. 먼저 커밋된 허가는 한도 사용량을 유지하며 조회만 허용합니다. [시험](../../testing.md#models)을 참고하세요.
- projection runner가 위치 하나, lease, 중단 없는 재구축으로 이벤트를 따라가고([#219](https://github.com/chrysaor/jaypay-rs/issues/219)), 회원은 자기 돈을 움직인 모든 것을 그 조회 모델에서 한 목록으로 봅니다([#218](https://github.com/chrysaor/jaypay-rs/issues/218)).
- 원장이 발행한 id와 각 독자가 반영한 id를 비교하는 검사를 둡니다. [#453](https://github.com/chrysaor/jaypay-rs/issues/453)
- 제안 단계이고 결정되지 않은 것: 메시지를 outbox worker가 나를지 change data capture가 나를지. [#417](https://github.com/chrysaor/jaypay-rs/issues/417)

## 변화 이력

| 릴리스 | 변경 | 기록 |
| --- | --- | --- |
| 0.10.0 | 입금된 충전이 outbox를 거쳐 적어도 한 번 Kafka에 닿고, 독자는 inbox로 한 번만 셈 | [0013](../../decisions/archive/0.10.0/0013-a-credited-top-up-goes-to-kafka-through-the-outbox.md), [0014](../../decisions/archive/0.10.0/0014-money-query-service-counts-region-totals-in-postgres-from-zero.md) |
| 0.13.0 | 상태를 이벤트로 저장하고, 이벤트 저장소는 PostgreSQL 위에 직접 만듦 | [0034](../../decisions/archive/0.13.0/0034-state-is-event-sourced-on-a-store-of-our-own.md) |
| 0.16.0 | 원장의 분개장이 기준이 됨 | [0087](../../decisions/archive/0.16.0/0087-money-service-becomes-the-ledger-and-the-journal-is-the-authority.md) |
| 0.16.0 | 버전이 있는 봉투 하나, 파일로 둔 스키마, 따로 세워 두는 레코드, 보관 기간 검사 | [0108](../../decisions/archive/0.16.0/0108-every-event-has-one-envelope-with-a-version-and-readers-learn-it-a-release-before-producers-write-it.md), [0109](../../decisions/archive/0.16.0/0109-the-schemas-of-the-events-are-files-in-the-repository-and-no-registry-server-runs.md), [0106](../../decisions/archive/0.16.0/0106-a-reader-parks-a-record-it-does-not-take-in-a-table-of-its-own-database.md), [0107](../../decisions/archive/0.16.0/0107-the-broker-names-how-long-it-keeps-a-record-and-a-check-compares-it-with-the-inbox.md) |
| 0.17.0 | 서비스의 독자들이 Kafka consumer group이 됨 | [0114](../../decisions/archive/0.17.0/0114-the-readers-of-a-service-are-a-kafka-consumer-group-and-the-broker-holds-their-offsets.md) |
| 0.17.0 | 금융 명령의 식별자와 결과를 기록이 남아 있는 동안 보관함 | [0118](../../decisions/archive/0.17.0/0118-the-identity-and-the-result-of-a-financial-command-are-kept-as-long-as-the-financial-record.md) |
| 0.18.0 | 원장에 보낸 명령에 지문이 붙고, 가맹점의 잔액 행을 코드가 관리함 | [0128](../../decisions/archive/0.18.0/0128-a-command-to-the-ledger-is-recorded-with-a-fingerprint-of-its-payload.md), [0129](../../decisions/archive/0.18.0/0129-the-code-of-the-ledger-keeps-the-balance-row-of-a-merchant-and-no-trigger-does.md) |
| 0.19.0 | 원장의 코드가 항목을 기록하기 전에 검사함 | [0138](../../decisions/archive/0.19.0/0138-the-code-of-the-ledger-checks-an-entry-before-it-is-recorded-and-no-function-or-trigger-of-the-database-does.md) |
| 0.19.0 | hold가 지갑의 돈을 따로 잡아 두고, 차감은 그 돈을 건드리지 않음 | [0140](../../decisions/archive/0.19.0/0140-a-hold-sets-money-of-a-wallet-aside-and-names-where-its-capture-goes.md), [0142](../../decisions/archive/0.19.0/0142-a-hold-on-what-a-merchant-is-owed-is-released-or-expires-and-is-never-captured.md) |
| 0.19.0 | 원장이 기록한 분개마다 outbox로 사실 하나를 알림 | [0143](../../decisions/archive/0.19.0/0143-each-posted-entry-of-the-ledger-is-told-as-one-fact-through-the-outbox.md) |

## 다음 단계

- [#357](https://github.com/chrysaor/jaypay-rs/issues/357), [#358](https://github.com/chrysaor/jaypay-rs/issues/358), [#359](https://github.com/chrysaor/jaypay-rs/issues/359), [#453](https://github.com/chrysaor/jaypay-rs/issues/453): 0.19.0의 원장 단계들.
- [#413](https://github.com/chrysaor/jaypay-rs/issues/413): 발행자가 봉투를 씁니다.
- [#219](https://github.com/chrysaor/jaypay-rs/issues/219), [#218](https://github.com/chrysaor/jaypay-rs/issues/218): projection runner와 회원의 목록.
- [#465](https://github.com/chrysaor/jaypay-rs/issues/465): 실행할 때마다 테이블 전체를 읽는 비교 작업.
- [#457](https://github.com/chrysaor/jaypay-rs/issues/457): 기록이 300,000건인 원장에서 부하 테스트의 속도를 다시 재지 않았습니다.
- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): 복구를 실제로 해 보고, 그 뒤에 돈을 확인합니다.
