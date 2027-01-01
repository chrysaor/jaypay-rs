# 보안

누가 무엇을 할 수 있고, 신뢰가 어디에서 끝나며, 무엇이 공급망을 지키는지를 다룹니다. 세부 내용은 [SECURITY](../../../SECURITY.md), [배포 안내](../../../deploy/README.md)의 Network policy와 Admission policy 절, [변경 기록](../../change-records.md)에 있습니다.

## 현재 구조

```mermaid
flowchart LR
  person[고객, 직원, 파트너] -->|로그인| keycloak[Keycloak]
  person -->|토큰| gateway[게이트웨이: 토큰, 역할, 그룹, 요청 수 제한]
  merchant[가맹점 서버] -->|API 키| gateway
  gateway -->|게이트웨이의 서비스 토큰| service[서비스]
  service -->|service account 토큰| other[다른 서비스]
  service --> db[(자기 데이터베이스)]
  secrets[Secrets Manager 또는 .env] --> service
```

현재 모습입니다.

- **사람**: Keycloak이 realm 셋에 자격 정보를 갖고 있습니다. 게이트웨이는 모든 경로에서 토큰을, 관리자 콘솔에서는 역할을, 정산 사이트에서는 역할과 그룹을 확인합니다. 서비스는 누구도 로그인시키지 않습니다.
- **가맹점**: 가맹점 서버는 API 키로 호출하고, JayPay는 보내는 webhook에 서명합니다.
- **서비스**: Kubernetes에서 서비스는 service account 토큰으로 자기 이름을 증명하고, 받는 쪽은 서명, 대상, 그리고 그 호출자가 그 경로를 불러도 되는지를 확인합니다. NetworkPolicy도 같은 호출만 허용합니다. Compose 스택도 같은 증명을 확인하며, 토큰은 로컬 발급기가 워크로드마다 따로 둔 볼륨에 써 줍니다. [Compose 신원 증명 운영 안내](../../runbooks/compose-identity.md)
- money-service는 banking-service가 직접 보낸 것으로 검증된 요청에만 묶음의 송금 허가를 주고, 은행이 묶음을 처리한 결과도 그 요청으로만 받습니다. 인증 미들웨어는 토큰을 제거하고 검증한 호출자와 수신 서비스만 요청 내부에 남깁니다. 게이트웨이 경유 요청이나 이름만 선언한 요청에는 이 증명이 없습니다.
- 데이터베이스 소유자 함수 `request_payout_batch_limit`과 `approve_payout_batch_limit`을 사용하는 요청자와 승인자는 서로 다른 개인 데이터베이스 로그인으로 접속해야 합니다. 마이그레이션은 이 함수의 실행 권한을 새로 부여하지 않습니다.
- **사람이 하는 돈 관련 조치**: 사람, 사유, 증거와 함께 저장되고, 금액이 일정 이상이면 두 번째 사람을 기다립니다.
- **데이터**: 현재 배포 설정은 Vault의 키로 회원의 이메일을 봉인합니다. AWS 전환을 위한 오프라인 검증에서는 별도로 주입한 키를 기존 서비스가 만든 독립 검증 자료와 대조한 뒤 데이터베이스에 연결합니다. 클러스터 밖의 데이터베이스에는 인증서를 확인하는 TLS로 연결합니다.
- **비밀 값**: 배포 설정은 환경 변수로 비밀 값을 공급하며 Git에는 값을 넣지 않습니다. AWS에서는 External Secrets Operator가 Secrets Manager에서 채웁니다. 선택적으로 활성화하는 회원 키 공급원은 Kubernetes API로 지정된 불변 Secret 하나를 읽고 데이터베이스에 연결하기 전에 승인된 UID와 기존 작성자의 검증 자료를 확인합니다. [0330](../../decisions/0330-membership-reads-one-named-key-at-startup.md)을 참고하세요.
- **Pod**: root가 아닌 숫자 사용자, 권한 상승 없음, digest로 고정한 이미지, 메모리 한도. API 서버가 세 규칙을 확인합니다. 규칙을 어긴 pod를 AWS의 환경에서는 거절하고, 로컬 클러스터에서는 경고합니다.
- **이미지**: 이 저장소의 이미지가 `release.yml`이 서명한 출처 증명을 가졌는지 Kyverno가 확인합니다. AWS의 환경에서는 증명 없는 pod를 거절하고, 로컬 클러스터에서는 경고합니다.
- **공급망**: CodeQL, 파일과 이미지에 대한 Trivy, gitleaks, 의존성 검토, cargo-deny, npm 패키지 규칙, workflow에 대한 zizmor. Dependabot은 새 릴리스를 5일 기다립니다. 릴리스된 이미지는 매일 다시 스캔합니다.

[이미지 대조 실습](../../runbooks/runtime-image-inventory.md)은 증거가 부족하거나 여러 릴리스에 해당하는 건수를 표시합니다. 오프라인 보고서 명령은 제공된 Trivy 결과를 확인하고 평가일 기준으로 저장소의 예외 정책을 적용합니다.

## 평가

| 능력 | 상태 | 근거와 범위 |
| --- | --- | --- |
| 서비스는 이름을 증명하지 못한 호출자를 거절한다 | Verified | 로컬 클러스터의 `make k8s-smoke`가 거절돼야 하는 토큰을 보내 봅니다. `make smoke`는 Compose에서 서비스가 토큰 없는 호출, 토큰 없이 게이트웨이 이름만 보낸 호출, 게이트웨이 토큰에 다른 이름을 붙인 호출을 거절하는지 확인합니다 |
| 코드가 허용한 호출자와 네트워크가 허용한 호출자가 같다 | Verified | `charts` 단계가 `callers.json`과 NetworkPolicy를 비교합니다 |
| 허용되지 않은 호출을 네트워크가 막는다 | Partial | 로컬 클러스터는 막습니다. EKS는 막지 않습니다. [#202](https://github.com/chrysaor/jaypay-rs/issues/202) |
| 규칙을 어긴 pod를 거절한다 | Implemented | `make deploy-dev`와 `make promote-prod`가 환경 저장소에 거절을 쓰고, 로컬 클러스터는 경고하며, `charts` 단계가 둘 다 렌더합니다. [0165](../../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md). AWS에서는 아직 돌지 않았습니다 |
| 비밀 값이 git에 들어가지 않는다 | Implemented | 모든 pull request의 commit에 gitleaks를 돌리고, 비밀처럼 읽히는 이름에는 literal을 넣지 않습니다 |
| 알려진 취약점이 빌드나 매일의 스캔을 실패시킨다 | Implemented | [SECURITY](../../../SECURITY.md#automated-checks)의 검사들. 외부 이미지에 열린 발견이 하나 있습니다. [#479](https://github.com/chrysaor/jaypay-rs/issues/479) |
| 이미지가 자신을 빌드한 것을 밝힌다 | Implemented | 증명 없는 digest는 `make deploy-dev`와 `make promote-prod`가 거절합니다. [0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md). 첫 실행은 0.19.0의 후보입니다 |
| 출처 증명 없는 이미지를 클러스터가 거절한다 | Implemented | AWS에서는 Kyverno가 거절하고 로컬 클러스터에서는 경고하며, `make k8s-admission-check`가 증명이 있는 pod와 없는 pod를 보냅니다. [0154](../../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md). AWS에서는 아직 돌지 않았습니다 |
| 직원이 두 번째 인증 수단으로 로그인한다 | Partial | 제공하지만 강제하지 않습니다 |
| 서비스 사이의 트래픽을 암호화한다 | Planned | [#306](https://github.com/chrysaor/jaypay-rs/issues/306) |
| 서비스마다 데이터베이스 역할이 따로 있고, Kafka가 접속자를 확인한다 | Planned | [#19](https://github.com/chrysaor/jaypay-rs/issues/19) |
| money-service는 아무것도 소유하지 않는 역할로 접속하고, 그보다 많이 가지면 시작하지 않는다 | Verified | money-service의 `tests/privileges.rs`와 `tests/start_checks.rs`, [0194](../../decisions/archive/0.21.0/0194-money-service-signs-in-with-a-role-that-owns-nothing.md), [0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md). 다른 서비스는 관리자로 접속한다, [#19](https://github.com/chrysaor/jaypay-rs/issues/19) |
| 실행 중인 스택을 바깥에서 스캔한다 | Partial | OWASP ZAP baseline scan이 `main`과 release 브랜치의 smoke 뒤에 여섯 사이트의 응답을 읽고, [SECURITY](../../../SECURITY.md#stack-findings)가 받아들이지 않은 발견이 있으면 실패합니다. 공격은 보내지 않습니다, [#30](https://github.com/chrysaor/jaypay-rs/issues/30) |
| 이상해 보이는 거래를 보류한다 | Planned | [#241](https://github.com/chrysaor/jaypay-rs/issues/241) |
| 카드 데이터를 다룬다 | Not Implemented | 카드 번호는 시스템에 들어오지 않습니다. [#237](https://github.com/chrysaor/jaypay-rs/issues/237)이 PCI DSS 환경 연습으로 카드 충전을 계획하고 있습니다 |

## 목표 구조

- AWS의 환경이 NetworkPolicy를 실제로 적용합니다. [#202](https://github.com/chrysaor/jaypay-rs/issues/202)
- 제안 단계이고 결정되지 않은 것: service mesh로 서비스 사이에 상호 TLS([#306](https://github.com/chrysaor/jaypay-rs/issues/306)), 서비스별 데이터베이스 역할과 Kafka 인증([#19](https://github.com/chrysaor/jaypay-rs/issues/19)), PCI DSS를 따르는 카드 환경([#237](https://github.com/chrysaor/jaypay-rs/issues/237)).

## 변화 이력

| 릴리스 | 변경 | 기록 |
| --- | --- | --- |
| 0.10.0 | membership-service가 이메일을 봉인 | [0009](../../decisions/archive/0.10.0/0009-membership-service-seals-emails-with-aes-gcm.md) |
| 0.11.0 | cargo-deny가 Rust 의존성을 검사 | [0021](../../decisions/archive/0.11.0/0021-cargo-deny-checks-the-rust-dependencies.md) |
| 0.13.0 | 클러스터 밖 데이터베이스에 검증된 TLS로 연결하고, GitHub Actions가 수명이 짧은 자격으로 Terraform을 적용 | [0037](../../decisions/archive/0.13.0/0037-a-service-connects-to-a-database-outside-the-cluster-over-verified-tls.md), [0038](../../decisions/archive/0.13.0/0038-github-actions-applies-terraform-with-short-lived-credentials-after-an-approval.md) |
| 0.14.0 | External Secrets Operator가 Secret을 채우고, 회원·키·계좌를 누가 바꿨는지 기록 | [0040](../../decisions/archive/0.14.0/0040-external-secrets-operator-fills-the-secrets-of-a-cluster-on-aws-from-secrets-manager.md), [0069](../../decisions/archive/0.14.0/0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md) |
| 0.15.0 | 서비스가 service account 토큰으로 이름을 증명 | [0076](../../decisions/archive/0.15.0/0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md) |
| 0.15.0 | 돈 관련 조치가 금액에 따라 승인을 기다리고, API 서버가 모든 pod를 확인 | [0077](../../decisions/archive/0.15.0/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md), [0097](../../decisions/archive/0.15.0/0097-the-api-server-checks-every-pod-of-an-environment-against-three-rules.md) |
| 0.19.0 | npm이 설치 스크립트를 실행하지 않고, 이미지가 출처 증명을 가지며, ZAP이 실행 중인 스택의 사이트를 스캔 | [0131](../../decisions/archive/0.19.0/0131-npm-runs-no-install-script-and-waits-for-a-new-release.md), [0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md), [0145](../../decisions/archive/0.19.0/0145-the-zap-baseline-scan-fails-on-every-finding-it-does-not-accept-with-a-reason.md) |
| 0.20.0 | pod를 만들 때 Kyverno가 이미지의 출처 증명을 확인하고, AWS의 환경이 규칙을 어긴 pod를 거절 | [0154](../../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md), [0165](../../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md) |
| 0.21.0 | money-service가 아무것도 소유하지 않는 역할로 접속하고, 마이그레이션이 서비스보다 먼저 실행됨 | [0194](../../decisions/archive/0.21.0/0194-money-service-signs-in-with-a-role-that-owns-nothing.md), [0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) |

## 다음 단계

- [#30](https://github.com/chrysaor/jaypay-rs/issues/30): 실행 중인 스택을 공격하는 스캔.
- [#202](https://github.com/chrysaor/jaypay-rs/issues/202): AWS의 네트워크 규칙.
- [#479](https://github.com/chrysaor/jaypay-rs/issues/479): 매일 스캔의 열린 발견.
- [#19](https://github.com/chrysaor/jaypay-rs/issues/19), [#306](https://github.com/chrysaor/jaypay-rs/issues/306): 서비스 사이의 신뢰.
