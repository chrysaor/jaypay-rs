# 인프라

무엇이 어디에서 도는지를 다룹니다: 로컬 스택, 클러스터, Terraform이 AWS에 만드는 것. 세부 내용은 [Terraform 안내](../../../infra/terraform/README.md), [배포 안내](../../../deploy/README.md), [클러스터 상태](../../cluster-state.md)에 있습니다. 환경마다의 root module, 값, state는 비공개 인프라 저장소에 있습니다. 이 문서는 계정, 주소, 환경의 값을 적지 않습니다.

## 현재 구조

```mermaid
flowchart TB
  subgraph local[컴퓨터 한 대]
    compose[Compose: 모든 workload]
    kind[Argo CD가 있는 kind 클러스터]
  end
  subgraph aws[AWS, 도쿄]
    lb[로드 밸런서, 인증서, DNS] --> eks[EKS: 서비스, 사이트, 게이트웨이, Kafka, Keycloak, 관측]
    eks --> aurora[(Aurora PostgreSQL Serverless v2)]
    sm[Secrets Manager] --> eks
  end
  tf[이 저장소의 Terraform 모듈] --> aws
```

현재 모습입니다.

| 층 | 내용 | 정의된 곳 |
| --- | --- | --- |
| Compose | 컴퓨터 한 대에 모든 workload, 각각 메모리 한도 | `infra/docker/compose.yaml` |
| 로컬 클러스터 | kind. Argo CD가 작업 폴더 또는 환경 저장소를 읽음 | `make k8s-up`, `deploy/envs` |
| 네트워크 | 영역 둘에 걸친 VPC, 공개·비공개 서브넷, 영역마다 NAT 게이트웨이 | `modules/network` |
| 클러스터 | 관리형 노드 그룹 하나가 있는 EKS | `modules/cluster` |
| 데이터베이스 | Aurora PostgreSQL Serverless v2. 연결이 없으면 멈추고, PostgreSQL 18 | `modules/database` |
| 비밀 값 | Secrets Manager. External Secrets Operator가 역할로 읽음 | `modules/secrets` |
| 사이트 | 인증서, 로드 밸런서, DNS 레코드 | `modules/sites` |
| CI의 접근 | 저장된 키 없이 GitHub Actions가 받는 역할 | `modules/ci-roles` |
| state | 모든 환경의 state를 담는 S3 버킷 하나 | `modules/state-bucket` |

- **적용하는 주체**: 사람입니다. 에이전트는 읽고, 검사하고, plan까지 합니다.
- **클러스터 안**: Kafka, Keycloak, ClickHouse, Prometheus, Alertmanager, Grafana가 차트 하나에서 돕니다. AWS에서는 데이터베이스가 클러스터 밖에 있습니다.
- **git에 없는 것**: 볼륨 안의 데이터입니다. [클러스터 상태](../../cluster-state.md)에 볼륨마다 한 행이 있습니다.
- **메모리**: 한도를 넘은 컨테이너는 Compose에서는 swap을 쓰고 Kubernetes에서는 죽습니다. 그래서 새 workload나 바뀐 한도는 머지 전에 로컬 클러스터에서 시험합니다.

## 평가

| 능력 | 상태 | 근거와 범위 |
| --- | --- | --- |
| 모듈이 유효하고 그 테스트가 계정 없이 통과한다 | Verified | `terraform` 단계: `fmt`, `validate`, 그리고 가짜 provider를 상대로 한 `test` |
| Compose와 차트가 같은 workload를 같은 한도로 실행한다 | Verified | `charts` 단계가 둘을 비교합니다 |
| 모든 서비스의 풀이 rollout 중에도 PostgreSQL의 연결 수 안에 들어간다 | Verified | gate의 `scripts/verify/database_connections.py` |
| 환경의 모든 볼륨이 설명돼 있다 | Verified | [클러스터 상태](../../cluster-state.md)에 행이 없는 볼륨이 있으면 `docs` 단계가 실패합니다 |
| AWS에서 환경이 돈다 | Implemented | `dev`. 2026-12-05와 2026-12-06의 [회고](../../retrospectives/README.md)가 그 첫 실행에서 나왔습니다 |
| 두 번째 환경 | Not Implemented | `staging`과 `prod`에는 workload가 없습니다 |
| 데이터 볼륨을 복사한다 | Not Implemented | [클러스터 상태](../../cluster-state.md#gaps)의 Gaps 표. [#240](https://github.com/chrysaor/jaypay-rs/issues/240)이 복구를 계획합니다 |
| 영역이나 리전을 잃어도 버틴다 | Not Implemented | 아직 이슈가 없습니다 |
| 구성마다 드는 비용을 감당하는 부하와 비교한다 | Planned | [#242](https://github.com/chrysaor/jaypay-rs/issues/242) |
| 관리자 콘솔이 네트워크 안에서만 응답한다 | Planned | [#192](https://github.com/chrysaor/jaypay-rs/issues/192) |

## 목표 구조

- 환경 저장소가 workflow로 `dev`를 올리고 내리며([#129](https://github.com/chrysaor/jaypay-rs/issues/129)), Terraform 저장소는 실행마다 환경 이름을 밝힙니다([#223](https://github.com/chrysaor/jaypay-rs/issues/223)).
- EKS가 NetworkPolicy를 실제로 적용합니다. [#202](https://github.com/chrysaor/jaypay-rs/issues/202)
- 특정 시점으로의 복구를 실제로 해 봅니다. [#240](https://github.com/chrysaor/jaypay-rs/issues/240)
- 제안 단계이고 결정되지 않은 것: `staging`과 `prod`가 언제 클러스터를 갖는지, 그리고 비용과 부하의 비교([#242](https://github.com/chrysaor/jaypay-rs/issues/242)).

## 변화 이력

| 릴리스 | 변경 | 기록 |
| --- | --- | --- |
| 0.10.0 | 로컬 클러스터가 kind에서 돎 | [0016](../../decisions/archive/0.10.0/0016-the-local-cluster-runs-on-kind.md) |
| 0.12.0 | Terraform state는 S3에, 환경은 자기 저장소에 | [0027](../../decisions/archive/0.12.0/0027-terraform-state-lives-in-s3-and-the-environments-in-their-own-repository.md) |
| 0.13.0 | AWS의 데이터베이스는 Aurora Serverless v2, 모든 곳이 PostgreSQL 18 | [0036](../../decisions/archive/0.13.0/0036-the-databases-on-aws-run-on-aurora-serverless-v2-and-everything-runs-postgresql-18.md) |
| 0.14.0 | External Secrets Operator가 Secret을 채우고, Terraform이 로드 밸런서와 DNS 레코드를 관리 | [0040](../../decisions/archive/0.14.0/0040-external-secrets-operator-fills-the-secrets-of-a-cluster-on-aws-from-secrets-manager.md), [0041](../../decisions/archive/0.14.0/0041-terraform-owns-the-load-balancer-and-the-dns-records-of-the-sites.md) |
| 0.14.0 | Terraform 저장소가 모듈을 버전으로 읽음 | [0047](../../decisions/archive/0.14.0/0047-the-terraform-repository-reads-the-modules-by-version.md) |
| 0.16.0 | 영역마다 NAT 게이트웨이 | [0102](../../decisions/archive/0.16.0/0102-a-nat-gateway-in-each-zone.md) |
| 0.17.0 | PostgreSQL이 JIT 없이 돎 | [0120](../../decisions/archive/0.17.0/0120-postgresql-runs-without-jit.md) |

## 다음 단계

- [#202](https://github.com/chrysaor/jaypay-rs/issues/202): EKS의 네트워크 정책.
- [#240](https://github.com/chrysaor/jaypay-rs/issues/240): 데이터의 사본과 복구.
- [#129](https://github.com/chrysaor/jaypay-rs/issues/129), [#223](https://github.com/chrysaor/jaypay-rs/issues/223): 비공개 저장소 둘.
- [#242](https://github.com/chrysaor/jaypay-rs/issues/242): 비용과 부하.
