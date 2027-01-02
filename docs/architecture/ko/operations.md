# 운영

무엇을 관측하고, 어떤 알림이 누구에게 가고, 운영자가 무엇을 하는지를 다룹니다. 세부 내용은 [관측](../../observability.md), [알림](../../alerts.md), [운영 절차](../../runbooks/README.md), [흐름별 상태](../../flow-states.md), [부하](../../load.md)에 있습니다.

## 현재 구조

```mermaid
flowchart LR
  services[서비스] -->|OTLP로 trace, stdout의 로그| collector[OpenTelemetry Collector]
  collector --> clickhouse[(ClickHouse)]
  services -->|메트릭| prometheus[(Prometheus)]
  prometheus -->|규칙| alertmanager[Alertmanager]
  alertmanager --> channels[Slack과 Discord]
  clickhouse --> grafana[Grafana]
  prometheus --> grafana
  operator[운영자] --> grafana
  operator --> consoles[관리자 콘솔과 정산 사이트]
```

현재 모습입니다.

- **신호**: JSON 로그와 trace는 ClickHouse에 72시간, 메트릭은 클러스터마다 해당 업무 환경의 Prometheus에 보관합니다. 보존 목표는 Local 3일, Dev 7일, Prod 35일입니다. 저장 공간과 증거 확인 방법은 [격리 운영 절차](../../runbooks/observability-isolation.md)에 있습니다. 로그 한 줄에는 그 요청의 trace id가 들어 있습니다. Kubernetes 애플리케이션 trace에는 Pod UID와 Deployment 리비전이 기록됩니다. [Dev 배포 리허설](../../runbooks/rollout-dev.md)에서 입력한 집계값으로 판정을 시험하고 단계 계획과 대조할 수 있습니다. Dev 결제 수집 작업은 준비된 Pod를 IP로 수집하고 리허설용 HTTP 5xx 버짓 소진율을 기록합니다. 리비전별 SLO 검증에는 신뢰할 수 있는 리비전 매핑, 누락 없는 메트릭, 더 긴 보관 기간이 필요합니다. [결제 에러 버짓 보고서](../../runbooks/payment-budget.md)는 입력한 일별 집계로 오프라인에서 두 목표의 잔여 예산을 계산합니다. 실측 집계는 매일 대상 환경이 일치하고 명시된 결제 인스턴스 각각의 관측 기록이 끊기지 않아야 합니다. 선택 검사에서는 두 그룹의 Pod UID별로 입력한 관측 구간과 리비전, 이미지 다이제스트를 대조합니다. Dev 모의 실습에서는 구성 변경이 없는 구간의 Pod와 EndpointSlice 기록을 릴리스 매니페스트 및 Prometheus 원본 표본과 대조합니다.
- **알림**: 모든 규칙에 심각도가 있습니다. `critical`은 돈이 잘못 움직였거나 모두에게 멈췄다는 뜻이고 사람이 바로 움직입니다. `warning`은 사람의 처리를 기다리는 일이 있다는 뜻입니다. Alertmanager는 알림을 묶고, 다른 알림으로 설명되는 것은 누르고, Slack과 Discord로 보냅니다.
- **사람을 기다리는 일**: 스스로 끝나지 않는 흐름은 모두 상태, 화면의 목록, 그리고 누가 왜 어떤 증거로 처리했는지를 남기는 조치를 갖고 있습니다. [운영 절차](../../runbooks/README.md)는 정산, 지급 중지, 원장 대사, 가맹점 대사, 환불 통제, 금액별 승인, 지급 한도, 지급 권한 이관, 복구 뒤의 지급 제어를 다룹니다.
- 지급 한도 변경 사유와 참조 정보를 money-service 데이터베이스에 기록합니다. 새 요청과 승인에는 지급 한도 통제의 적용과 활성 상태인 전체 지급 `STAFF` 중지가 필요합니다. 다음 지급 회차를 결정 중인 대사가 없어야 합니다. [지급 한도 운영 절차](../../runbooks/payout-budget-limits.md)를 참고하세요.
- **상태 확인**: readiness는 PostgreSQL을 따르고 liveness는 따르지 않습니다. 그래서 데이터베이스가 멈추면 pod는 재시작 없이 트래픽에서만 빠집니다.
- **보호**: 서비스는 동시에 64개를 넘는 요청을 거절하고, 연결이나 잠금을 얻지 못한 요청에는 다시 오라고 답합니다.
- **트래픽**: 운영을 뺀 모든 환경에서 생성기가 충전, 송금, 결제를 계속 만들어서 대시보드와 알림이 보여 줄 것이 있습니다.
- **사고 뒤**: `main`에 닿았거나 gate를 통과한 버그는 고치는 pull request에 [회고](../../retrospectives/README.md)를 함께 남깁니다.

## 평가

| 능력 | 상태 | 근거와 범위 |
| --- | --- | --- |
| 모든 알림 규칙이 울려야 할 때 울린다 | Verified | `charts` 단계에서 `promtool`이 규칙마다 테스트를 실행합니다 |
| 각 알림에 운영 영역이 하나씩 지정된다 | Verified | `charts` 단계에서 [영역 목록](../../alert-areas.json)과 모든 알림 규칙을 대조합니다. 발송 기준은 기존 심각도를 따릅니다. |
| 검사 결과가 오래되어도 열린 문제는 남는다 | Partial | [오프라인 검증](../../alerts.md#reading-a-series-during-an-outage)에서 열린 문제와 확인 불가 상태가 함께 유지됩니다. 실시간 화면은 아직 연결하지 않았습니다. |
| 알림이 심각도에 따라 전달된다 | Verified | `scripts/verify/check-alert-delivery.sh`가 메시지를 기록하는 로컬 서버를 상대로 확인합니다. 실제 workspace로 보내 보는 검사는 없습니다 |
| 흐름이 멈출 수 있는 모든 상태에 목록과 조치가 있다 | Partial | [흐름별 상태](../../flow-states.md#gaps)의 Gaps 표: 하나가 열려 있습니다. [#425](https://github.com/chrysaor/jaypay-rs/issues/425) |
| money-service를 복구한 뒤 지급 제어를 되살린다 | Partial | 새 incarnation을 받아들이는 요청은 payment-service의 `tests/payout_adoption.rs`에서 실행합니다. 복구한 데이터베이스에서 예행한 적은 없습니다. [#240](https://github.com/chrysaor/jaypay-rs/issues/240) |
| 스택이 초당 충전 300건을 따라간다 | Verified | [부하](../../load.md)의 2026-12-11 측정: 서비스마다 인스턴스 하나, Compose, 컴퓨터 한 대 |
| 데이터베이스가 5초 멈춰도 실패하는 요청이 없다 | Verified | 같은 문서. 초당 충전 160건, 다시 시도하는 호출자 기준 |
| 한 가맹점에 초당 500건 결제 | Partial | 따라가지 못합니다. [#488](https://github.com/chrysaor/jaypay-rs/issues/488) |
| payment-service와 remittance-service가 부하에서 메모리 한도 안에 머문다 | Partial | 재시작합니다. [#449](https://github.com/chrysaor/jaypay-rs/issues/449) |
| 데이터를 잃은 뒤 복구한다 | Planned | [#240](https://github.com/chrysaor/jaypay-rs/issues/240). 지금은 데이터 볼륨을 복사하는 것이 없습니다 |
| 흐름 id에서 그 로그와 trace로 이어진다 | Planned | [#211](https://github.com/chrysaor/jaypay-rs/issues/211) |
| 72시간을 넘는 로그 보관 정책이 있다 | Planned | [#145](https://github.com/chrysaor/jaypay-rs/issues/145) |
| 가용성이나 지연 시간의 목표를 정하고 잰다 | Planned | [#788](https://github.com/chrysaor/jaypay-rs/issues/788) |
| 당번이 있다 | Not Implemented | 관리자가 한 명입니다 |

## 목표 구조

- 특정 시점으로의 복구를 실제로 해 보고, 그 뒤에 돈을 확인합니다. [#240](https://github.com/chrysaor/jaypay-rs/issues/240)
- 흐름 id에서 그 로그와 trace로 이어지고([#211](https://github.com/chrysaor/jaypay-rs/issues/211)), 모든 로그 호출의 수준을 검토합니다([#144](https://github.com/chrysaor/jaypay-rs/issues/144)).
- 서비스 사이의 호출에 circuit breaker를 둡니다. [#220](https://github.com/chrysaor/jaypay-rs/issues/220)
- 릴리스 전에 스택을 느리게, 재시작과 튀는 시계를 섞어 돌려 보는 검사를 둡니다. [#344](https://github.com/chrysaor/jaypay-rs/issues/344)
- 초기 목표를 기준으로 실측한 뒤 알림에 적용합니다.

## 변화 이력

| 릴리스 | 변경 | 기록 |
| --- | --- | --- |
| 0.10.0 | stdout의 JSON 로그, OTLP trace, 컨테이너 로그 파일을 읽는 Collector | [0003](../../decisions/archive/0.10.0/0003-logs-on-stdout-traces-over-otlp.md), [0004](../../decisions/archive/0.10.0/0004-collector-reads-the-stdout-of-rust-services.md) |
| 0.12.0 | readiness는 PostgreSQL을 따르고 liveness는 따르지 않음 | [0026](../../decisions/archive/0.12.0/0026-readiness-follows-postgresql-and-liveness-does-not.md) |
| 0.12.0 | 운영을 뺀 모든 환경에서 트래픽 생성기가 돎 | [0031](../../decisions/archive/0.12.0/0031-a-traffic-generator-runs-in-every-environment-but-production.md) |
| 0.14.0 | worker가 panic 뒤에도 살아남고 그 횟수를 셈 | [0059](../../decisions/archive/0.14.0/0059-a-worker-outlives-a-panic-and-counts-it.md) |
| 0.15.0 | 알림이 Alertmanager를 거쳐 심각도별로 Slack과 Discord에 감 | [0081](../../decisions/archive/0.15.0/0081-alerts-reach-slack-and-discord-through-alertmanager-by-severity.md) |
| 0.15.0 | 연결 풀 10개, 잠금 대기 1초 | [0098](../../decisions/archive/0.15.0/0098-a-pool-of-ten-connections-per-service-and-a-wait-of-three-seconds.md), [0100](../../decisions/archive/0.15.0/0100-a-wait-of-one-second-for-a-lock-and-ten-for-an-idle-transaction.md) |
| 0.17.0 | 서비스가 동시에 64개 요청을 처리하고, 문장은 길어야 10초 실행 | [0125](../../decisions/archive/0.17.0/0125-a-service-works-on-64-requests-at-once-and-refuses-the-rest.md), [0123](../../decisions/archive/0.17.0/0123-a-statement-runs-for-ten-seconds-at-most.md) |

## 다음 단계

- [#449](https://github.com/chrysaor/jaypay-rs/issues/449), [#488](https://github.com/chrysaor/jaypay-rs/issues/488): 부하에서의 메모리와 잔액 행.
- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): 복구 훈련.
- [#211](https://github.com/chrysaor/jaypay-rs/issues/211), [#144](https://github.com/chrysaor/jaypay-rs/issues/144), [#145](https://github.com/chrysaor/jaypay-rs/issues/145): 로그.
- [#344](https://github.com/chrysaor/jaypay-rs/issues/344): 릴리스 전의 느린 스택.
- [#425](https://github.com/chrysaor/jaypay-rs/issues/425): 받을 돈보다 줄 돈이 많은 가맹점.
