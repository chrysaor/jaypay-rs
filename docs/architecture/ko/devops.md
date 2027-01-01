# DevOps

변경이 어떻게 검사되고, 빌드되고, 릴리스되고, 배포되고, 되돌려지는지를 다룹니다. 세부 내용은 [CONTRIBUTING](../../../CONTRIBUTING.md), [배포 안내](../../../deploy/README.md), [SECURITY](../../../SECURITY.md#automated-checks)의 자동 검사 절에 있습니다. 환경이 지금 무엇을 실행 중인지와 배포 이력은 여기가 아니라 비공개 환경 저장소에 있습니다.

## 현재 구조

```mermaid
flowchart LR
  pr[Pull request] -->|gate와 보안 검사| main
  main -->|전체 스택 smoke 시험| release[release/X.Y.Z]
  release -->|한 번 빌드, 스캔, 게시| candidate[후보 이미지와 차트]
  candidate -->|태그: 같은 digest에 새 이름| version[vX.Y.Z]
  version -->|환경 저장소의 pull request| argo[Argo CD]
  argo --> cluster[클러스터]
```

현재 모습입니다.

| 단계 | 실행되는 것 | 막는 것 |
| --- | --- | --- |
| 개발자 컴퓨터 | `make verify`. 모든 검사를 명령 하나로 | 개발자와 CI가 서로 다른 것을 검사하는 일 |
| Pull request | `ci.yml`이 gate의 모든 단계를(백엔드 테스트는 변경이 영향을 주는 crate만), `security.yml`이 보안 job들을 검사 하나 뒤에서 실행하고, `pull-request-labels.yml`이 바뀐 파일에 따라 `schema`, `contract`, `workload`, `gate` 라벨을 붙임 | 깨진 코드, 취약한 의존성, 커밋된 비밀 값 |
| `main`에 push | `smoke.yml`이 모든 이미지를 빌드하고 Compose로 스택을 띄워 시나리오를 실행 | 따로는 통과하고 함께는 실패하는 조합 |
| `release/**`에 push | `release.yml`이 두 플랫폼을 병렬로 빌드하고 스캔합니다. amd64 이미지로 smoke 시험을 실행하고 별도의 게시 작업이 이미지 아카이브를 검증합니다. 같은 푸시의 CI와 Security가 통과해야 후보를 게시합니다 | 검사하지 않은 이미지 |
| 태그 `vX.Y.Z` | 후보의 digest에 버전 이름을 붙일 뿐 빌드하지 않음. 릴리스 브랜치의 끝이 아니거나, 태그 메시지가 그 후보의 digest 목록을 가리키지 않으면 실패 | 검사한 것과 다른 릴리스 |
| 매일 | `images.yml`이 `main`이나 최신 릴리스가 쓰는 외부 이미지와 최신 릴리스 이미지를 스캔하고, 열린 알림의 요약이 채널로 감 | 릴리스 뒤에 공개된 취약점 |

- **브랜치**: 장기 브랜치는 `main` 하나이고, 모든 변경은 pull request로 들어옵니다. 릴리스 브랜치는 `main`에서 잘라 내고, 백포트만 받으며, 다시 머지하지 않습니다. 태그는 소유자의 확인을 기다립니다. 절차는 [Release Flow](../../runbooks/release-flow.md)에 있습니다.
- **배포**: Argo CD는 차트에 맞춰 리소스를 동기화하고 차트에서 빠진 리소스를 삭제하며 설정 차이를 복구합니다. 외부 환경 저장소에서 입력 파일이 사라져도 ApplicationSet은 기존 Application을 유지합니다. 배포는 환경 저장소의 pull request 하나이고, 차트 버전과 workload마다의 digest를 고정합니다. `make deploy-dev`가 후보에서 그 내용을 써 주고, `make promote-prod`는 그 버전이 정식으로 나온 뒤에 `dev`가 실행 중인 것을 복사합니다. Dev 명령은 변경을 쓰기 전에 렌더링한 매니페스트로 서비스 ID 호환성을 검사합니다. [배포, 승격 및 롤백](../../../deploy/README.md#deploy-promote-and-roll-back)을 참고하세요. 새 외부 클러스터에서는 두 ApplicationSet이 고정된 커밋에서 Pod 정책만 먼저 동기화합니다. 허용과 거부 동작을 확인한 후 같은 커밋의 전체 앱으로 확장하고 브랜치 추적을 재개합니다.
- **릴리스 되돌리기**: 그 pull request를 revert합니다. 스키마는 되돌리지 않습니다. 이전 릴리스가 새 스키마에서 돌아야 하는 이유입니다. [되돌아갈 수 있는 가장 오래된 릴리스](../../runbooks/release-flow.md#the-oldest-release-to-go-back-to)인 0.23.0보다 앞으로는 되돌리지 않습니다.
- **환경**: 클러스터마다 `platform`과 업무 환경 하나를 실행합니다. [kind](../../../deploy/README.md#local-cluster)는 작업 폴더의 `local` 또는 환경 저장소의 `dev`를 선택합니다. [외부 클러스터](../../../deploy/README.md#a-cluster-that-exists)는 `K8S_ENVIRONMENT`를 `dev` 또는 `prod`로 지정해야 합니다.

로컬 Dev 호환성 검사는 제안된 차트 버전과 환경 스냅샷으로 매니페스트를 렌더링해 서비스 인증과 플랫폼 경보 경로를 확인합니다. [배포 안내](../../../deploy/README.md#check-dev-compatibility-with-a-proposed-chart-revision).

로컬 OCI 검증은 서비스 차트 패키지와 작업 폴더의 렌더링을 비교하고, 고정된 소스로 Argo CD 매니페스트 생성을 시험합니다. [배포 안내](../../../deploy/README.md#local-oci-chart-rehearsal).

[Dev 인벤토리 실습](../../runbooks/runtime-image-inventory.md)은 모의 실행 컨테이너를 저장소, 플랫폼, 하위 이미지 다이제스트별로 묶습니다. 제공된 Trivy 보고서를 스냅샷과 대조하고 검사 실패 건수를 집계합니다.

`main`의 네이티브 amd64 Smoke는 실험을 켜면 검증한 의존성 레이어를 재사용할 수 있습니다. 스위치의 기본값은 꺼짐입니다. 결정 [0293](../../decisions/0293-main-smoke-can-reuse-verified-build-dependencies.md)을 참고하세요.

## 평가

| 능력 | 상태 | 근거와 범위 |
| --- | --- | --- |
| CI와 개발자 컴퓨터가 같은 gate를 실행한다 | Implemented | `ci.yml`이 모든 단계로 `make verify`를 부릅니다. pull request와 개발자 컴퓨터는 영향받는 crate를, `main`과 릴리스 브랜치는 모든 crate를 테스트합니다. [0294](../../decisions/archive/0.23.0/0294-a-pull-request-tests-the-services-it-affects-and-main-tests-all.md) |
| gate가 잡는다고 한 것을 실제로 잡는다 | Verified | `make verify-selftest`가 검사마다 결함을 심어 보고, 검사가 바뀔 수 있을 때 CI가 이를 실행합니다. [0105](../../decisions/archive/0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) |
| 릴리스는 검사를 거친 그 후보다 | Implemented | `scripts/release/release_publication.py`와 그 테스트. 릴리스에는 태그가 가리킨 digest 목록이 붙습니다. [0247](../../decisions/archive/0.23.0/0247-a-release-is-the-list-of-digests-its-tag-names.md). workflow 자체는 릴리스 브랜치에서만 돌아서, 고친 내용은 다음 릴리스 때 처음 실행됩니다 |
| 이미지가 자신을 빌드한 workflow와 commit을 밝힌다 | Implemented | 이미지마다 증명이 붙습니다. 증명 없는 후보는 태그가, 증명 없는 digest는 `make deploy-dev`와 `make promote-prod`가 거절합니다. [0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md). 첫 실행은 0.19.0의 후보입니다 |
| 이미지가 안에 든 것의 목록을 갖고 있다 | Implemented | 플랫폼마다 목록 두 가지(CycloneDX와 SPDX)를 digest에 증명으로 붙입니다. [0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md). 첫 실행은 0.19.0의 후보입니다 |
| 유효한 증명이 없는 이미지를 클러스터가 거절한다 | Implemented | AWS의 환경에서는 Kyverno가 거절하고 로컬 클러스터에서는 경고합니다. [0154](../../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md). AWS에서는 아직 돌지 않았습니다 |
| 규칙을 어긴 pod를 클러스터가 거절한다 | Implemented | `make deploy-dev`와 `make promote-prod`가 환경 저장소의 digest 옆에 거절을 쓰고, 로컬 클러스터는 경고합니다. [0165](../../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md). AWS에서는 아직 돌지 않았습니다 |
| 배포를 되돌린다 | Implemented | [배포 안내](../../../deploy/README.md#gitops)의 절차. 실제로 해 본 기록은 여기에 없습니다 |
| 스키마 변경이 그것을 필요로 하는 pod보다 먼저 실행된다 | Partial | money-service만 해당: `service` 차트의 Job 두 개가 sync wave로 Deployment보다 먼저 실행되고, pod는 자신이 만들어진 기준이 아닌 스키마에서 시작하지 않는다, [0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md). 아직 이를 sync한 클러스터는 없다 |
| 후보가 사람 없이 `dev`에 올라간다 | Not Implemented | 사람이 `make deploy-dev`를 실행하고 pull request를 엽니다 |
| 반영 뒤에 배포를 확인한다 | Partial | `make k8s-smoke`가 있고 사람이 실행합니다 |
| 일부 트래픽에 먼저 내보내고 스스로 멈춘다 | Planned | [#32](https://github.com/chrysaor/jaypay-rs/issues/32) |
| 운영과 같은 환경에서 먼저 시험한다 | Not Implemented | `staging`은 비어 있고, `prod`는 값만 있고 클러스터가 없습니다 |
| 변경이 얼마나 자주, 얼마나 빨리 나가는지 잰다 | Not Implemented | 아직 이슈가 없습니다 |

## 목표 구조

- 환경 저장소가 Argo CD 설정을 갖고, 차트는 버전으로 나갑니다. [#194](https://github.com/chrysaor/jaypay-rs/issues/194)
- 릴리스 후보를 절반의 시간에 게시합니다. gate는 한 번, 이미지 빌드도 한 번. [#396](https://github.com/chrysaor/jaypay-rs/issues/396)
- 제안 단계이고 결정되지 않은 것: 후보가 `dev` 배포 pull request를 스스로 열고, 반영 뒤에 smoke 시험이 돌고, 환경 저장소의 기록이 배포마다 저장소별 commit과 workload별 digest를 남기는 것.

## 변화 이력

| 릴리스 | 변경 | 기록 |
| --- | --- | --- |
| 0.10.0 | Dockerfile 하나가 모든 서비스를 distroless 위의 정적 바이너리로 빌드 | [0002](../../decisions/archive/0.10.0/0002-one-dockerfile-for-every-rust-service.md) |
| 0.10.0 | 로컬 클러스터가 kind에서 돎 | [0016](../../decisions/archive/0.10.0/0016-the-local-cluster-runs-on-kind.md) |
| 0.14.0 | 환경은 local, dev, staging, prod이고, 후보가 차트를 버전으로 게시 | [0043](../../decisions/archive/0.14.0/0043-the-environments-are-local-dev-staging-and-prod.md), [0045](../../decisions/archive/0.14.0/0045-a-release-candidate-publishes-its-charts-by-version.md) |
| 0.15.0 | 스택이 외부 이미지를 스캔 | [0084](../../decisions/archive/0.15.0/0084-the-stacks-scan-the-third-party-images-they-run.md) |
| 0.16.0 | 검사가 바뀔 수 있을 때 CI가 selftest를 돌리고, 백엔드 테스트를 job 셋으로 나눔 | [0105](../../decisions/archive/0.16.0/0105-ci-runs-the-self-test-when-the-checks-can-change-and-the-backend-tests-in-three-jobs.md) |
| 0.19.0 | 보안 job이 바뀐 부분에 따라 검사 하나 뒤에서 돌고, 알림이 두 채널로 감 | [0130](../../decisions/archive/0.19.0/0130-the-security-jobs-run-by-what-changed-behind-one-gate.md), [0132](../../decisions/archive/0.19.0/0132-security-notices-go-to-two-channels-and-hold-counts-and-links.md) |
| 0.19.0 | 후보의 이미지가 출처 증명을 갖고, 태그가 이를 확인 | [0133](../../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md) |
| 0.19.0 | gate의 selftest가 job 넷으로 동시에 돌고, 변경 기록 한 줄만 바뀐 경우에는 돌지 않음 | [0135](../../decisions/archive/0.19.0/0135-the-self-test-runs-in-four-jobs-and-not-for-a-line-of-the-changelog-alone.md) |
| 0.20.0 | pod를 만들 때 Kyverno가 이미지의 출처 증명을 확인하고, 환경 저장소가 규칙을 어긴 pod를 거절 | [0154](../../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md), [0165](../../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md) |
| 0.24.0 (unreleased) | 같은 푸시의 검증 결과를 사용하고 스캔한 amd64 이미지로 smoke 시험을 실행합니다 | [0188](../../decisions/0188-release-candidates-use-the-gate-of-the-same-push.md) |
| 0.21.0 | money-service의 마이그레이션이 Deployment보다 먼저 Job에서 실행됨 | [0196](../../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) |
| 0.23.0 | 장기 브랜치는 `main` 하나이고, 릴리스는 자기 브랜치의 끝에 태그를 붙임 | [0246](../../decisions/archive/0.23.0/0246-release-flow-with-one-main-branch.md) |
| 0.23.0 | 릴리스에 digest 목록을 붙이고, `prod`는 잠긴 릴리스만 받음 | [0247](../../decisions/archive/0.23.0/0247-a-release-is-the-list-of-digests-its-tag-names.md) |
| 0.23.0 | pull request는 영향받는 crate를 테스트하고 `main`은 모두 테스트 | [0294](../../decisions/archive/0.23.0/0294-a-pull-request-tests-the-services-it-affects-and-main-tests-all.md) |

## 다음 단계

- [#493](https://github.com/chrysaor/jaypay-rs/issues/493): 후보마다 실행 중인 스택의 게이트웨이를 스캔.
- [#396](https://github.com/chrysaor/jaypay-rs/issues/396): 더 빠른 후보.
- [#194](https://github.com/chrysaor/jaypay-rs/issues/194), [#129](https://github.com/chrysaor/jaypay-rs/issues/129): 환경 저장소.
- [#32](https://github.com/chrysaor/jaypay-rs/issues/32): 판정을 거치는 rollout.
