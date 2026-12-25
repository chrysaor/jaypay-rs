# 위험

알려진 한계, 열려 있는 것, 그리고 각각을 닫을 이슈를 다룹니다. 세부 내용은 [한계](../../limitations.md), [흐름별 상태](../../flow-states.md#gaps)와 [클러스터 상태](../../cluster-state.md#gaps)의 Gaps 표, [회고](../../retrospectives/README.md)에 있습니다.

## 현재 구조

JayPay는 실제 돈으로 운영하기에 안전하지 않습니다. 은행은 banking-service 안의 대역이고, 어떤 은행이나 카드망과도 연결돼 있지 않습니다. 아래는 그 점이 바뀐다면 가장 먼저 문제가 될 위험들입니다.

| 위험 | 일어나는 일 | 추적하는 곳 |
| --- | --- | --- |
| PostgreSQL의 데이터 볼륨을 복사하지 않는다 | 볼륨과 함께 모든 행과 모든 계정을 잃습니다 | [#240](https://github.com/chrysaor/jaypay-rs/issues/240) |
| 발행됐지만 읽히지 않은 레코드가 Kafka 볼륨과 함께 사라진다 | 조회 모델에 빠진 것이 생기고 아무것도 알려 주지 않습니다 | [#453](https://github.com/chrysaor/jaypay-rs/issues/453) |
| EKS가 NetworkPolicy를 적용하지 않는다 | pod가 정책이 금지한 서비스에 닿습니다. 서비스 토큰은 여전히 거절합니다 | [#202](https://github.com/chrysaor/jaypay-rs/issues/202) |
| 규칙을 어긴 pod의 거절이 AWS에서 아직 돌지 않았다 | 그 전까지는 digest가 없는 이미지나 root 사용자가 거기서 시작될 수 있습니다 | [#386](https://github.com/chrysaor/jaypay-rs/issues/386) |
| payment-service와 remittance-service가 부하에서 메모리 한도에 닿는다 | 재시작합니다 | [#449](https://github.com/chrysaor/jaypay-rs/issues/449) |
| 한 가맹점에 대한 결제가 그 잔액 행을 기다린다 | 초당 500건을 따라가지 못합니다 | [#488](https://github.com/chrysaor/jaypay-rs/issues/488) |
| 비교 작업이 실행할 때마다 테이블 전체를 읽는다 | 원장이 커질수록 느려지고, 한 번은 outbox를 멈췄습니다 | [#457](https://github.com/chrysaor/jaypay-rs/issues/457), [#465](https://github.com/chrysaor/jaypay-rs/issues/465) |
| 흐름 단계는 최선을 다해 보낼 뿐이다 | Kafka가 내려가 있는 동안 Event flow 화면에 단계가 빠집니다. 돈은 여기에 기대지 않습니다 | [#38](https://github.com/chrysaor/jaypay-rs/issues/38) |
| 가맹점이 받을 돈보다 줄 돈이 많다 | 새 매출을 기다릴 뿐, 받아내거나 손실 처리할 조치가 없습니다 | [#425](https://github.com/chrysaor/jaypay-rs/issues/425) |
| 지급 권한 이관은 되돌릴 수 없다 | 이관 뒤의 결함은 앞으로 고치고, 그 전 릴리스는 다시 배포하지 않습니다 | [0175](../../decisions/archive/0.21.0/0175-the-stops-of-the-payouts-are-handed-to-money-service-once-and-never-back.md) |
| 중지 전에 검사를 통과한 지급은 은행까지 간다 | 중지는 새 지급의 시작만 막고, 이미 나간 것은 되돌리지 않습니다 | [#731](https://github.com/chrysaor/jaypay-rs/issues/731) |
| 원장이 증명하지 못하는 옛 지급이 있는 결제의 환불은 사람을 기다린다 | 원장은 추측해야 하는 쪽으로 기록하지 않고, 결제자는 기다립니다 | [0177](../../decisions/archive/0.21.0/0177-the-ledger-decides-whether-a-refund-is-before-or-after-the-payout-behind-a-switch-that-is-turned-on-once.md) |
| payment-service가 세 가지 일을 맡고 있다 | 하나를 바꾸면 수천 줄짜리 파일들을 건드립니다 | [#483](https://github.com/chrysaor/jaypay-rs/issues/483), [#506](https://github.com/chrysaor/jaypay-rs/issues/506) |
| 릴리스 workflow가 릴리스 브랜치에서만 돈다 | 고친 내용이 다음 릴리스 때 처음 실행됩니다 | 아직 이슈가 없습니다 |
| 외부 이미지에 열린 발견이 있다 | 매일의 스캔이 실패합니다 | [#479](https://github.com/chrysaor/jaypay-rs/issues/479) |
| 환경 하나, 관리자 한 명 | 운영과 같은 곳에서 시험해 보지 못하고, 당번이 없습니다 | 아직 이슈가 없습니다 |

## 평가

| 능력 | 상태 | 근거와 범위 |
| --- | --- | --- |
| 실행 중인 서비스의 한계가 적혀 있다 | Implemented | [한계](../../limitations.md). 대상별, 서비스별로 적혀 있습니다 |
| 흐름이 멈출 수 있는 모든 상태가 빠진 것과 함께 나열돼 있다 | Implemented | [흐름별 상태](../../flow-states.md#gaps)의 Gaps 표 |
| 볼륨마다 그것과 함께 무엇을 잃는지 적혀 있다 | Verified | 행이 없는 볼륨이 있으면 `docs` 단계가 실패합니다 |
| gate를 통과한 버그는 기록과 테스트를 남긴다 | Implemented | [회고](../../retrospectives/README.md) |
| 위험마다 가능성, 영향, 담당자가 있다 | Not Implemented | 위의 표는 순서를 매기지 않습니다 |
| 스캔에서 받아들인 발견에는 만료일이 있다 | Implemented | 이미지 스캔의 예외에는 날짜가 붙습니다. [SECURITY](../../../SECURITY.md#image-findings) 참고 |

## 목표 구조

- 위 표의 모든 행에 이슈가 있고, 이슈가 닫히고 그 능력을 맡은 관점 문서가 Verified라고 적으면 행이 빠집니다.
- 제안 단계이고 결정되지 않은 것: 가능성과 영향으로 위험의 순서를 매기고 릴리스마다 검토하는 것.

## 변화 이력

이 관점은 여덟 관점 문서를 들여오는 릴리스에서 시작합니다. 그 전에는 한계를 [한계](../../limitations.md)와 Gaps 표 둘에 적어 두었고, 그 이력은 변경 기록에 있습니다. 그보다 앞선 것은 여기서 다시 짜 맞추지 않습니다.

## 다음 단계

- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): 데이터.
- [#202](https://github.com/chrysaor/jaypay-rs/issues/202), [#386](https://github.com/chrysaor/jaypay-rs/issues/386): AWS의 클러스터.
- [#449](https://github.com/chrysaor/jaypay-rs/issues/449), [#488](https://github.com/chrysaor/jaypay-rs/issues/488), [#457](https://github.com/chrysaor/jaypay-rs/issues/457), [#465](https://github.com/chrysaor/jaypay-rs/issues/465): 부하.
- [#483](https://github.com/chrysaor/jaypay-rs/issues/483), [#506](https://github.com/chrysaor/jaypay-rs/issues/506): payment-service의 크기.
