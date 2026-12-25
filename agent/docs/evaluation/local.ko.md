# 로컬 매뉴얼 검색

[개발용 평가 질문](questions/manual.ko.md) · [English](local.en.md) · [Japanese](local.ja.md) · [Korean](local.ko.md)

언어와 대상별로 검색합니다. 사용자용 추가 질문 표현, 강조 표시, 출처 링크를 빼고 제목은 유지합니다. FAQ 앞 126토큰, 같은 절 안에서 16토큰씩 겹치는 80토큰 구간, 제목을 반복하고 문장을 묶어 126토큰까지 채우는 구조 기반 방식을 비교합니다. 한 문장이 너무 길면 새 청크의 제목 뒤에 남는 용량으로 나눕니다. 특수 토큰 두 개를 더하면 최대 128토큰입니다.

질문마다 하나의 절을 정답으로 지정합니다. Rust에서 절별 최고 코사인 유사도순으로 정렬하고 동점이면 ID순으로 둡니다. Recall@K는 상위 K개 절에서 정답을 찾은 비율입니다. MRR은 해당 대상의 전체 목록에서 정답 순위의 역수를 평균합니다. 용량은 문서 벡터당 float32 384개만 셉니다. 아래는 e21f0d2d 매뉴얼의 결과입니다. FAQ 뒤가 잘린 절은 영어 17개, 일본어 23개, 한국어 20개입니다. 한국어에서는 두 분할 방식 모두 상위 5개 기준으로 FAQ보다 5건 더 찾았습니다. 구조 기반은 벡터 63개, 고정 구간은 99개였습니다.

```text
language method questions recall@3 recall@5 MRR vector_bytes
en faq 126 0.9603 0.9841 0.8344 64512
en structure 126 0.9524 0.9841 0.8268 90624
en window 126 0.9524 0.9921 0.8312 141312
ja faq 126 0.8889 0.9365 0.7589 64512
ja structure 126 0.8492 0.9286 0.7447 107520
ja window 126 0.8333 0.9206 0.7005 156672
ko faq 126 0.7143 0.8175 0.5894 64512
ko structure 126 0.7381 0.8571 0.6160 96768
ko window 126 0.7381 0.8571 0.5812 152064
```

가상 질문 378개는 의도 42개를 세 표현과 세 언어로 다룹니다. 서로 관련된 질문이므로 별도 출시 평가에는 쓸 수 없습니다. 각 언어 마지막 세 건은 근거 부족, 권한 확인 후 조회, 요청 거부로 구분하고 검색 지표에서 뺍니다. 유사도는 작업 권한을 부여하지 않습니다. 답변 생성, 권한 판정, 실제 도구 호출은 평가하지 않습니다.

다른 질문은 같은 절의 다른 사실을 물을 수 있습니다. 같은 ID만으로 이전 내용을 감지할 수 없으므로 매번 같은 체크아웃에서 질문과 문서의 벡터를 모두 새로 만듭니다.

## 로컬 실행

Python 3.12 환경에 numpy 2.5.5, onnxruntime 1.32.0, tokenizers 1.0.1을 준비합니다. [고정 모델 버전](https://huggingface.co/sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2/tree/e8f8c211226b894fcb81acc59f3b34ba3efd5f42)의 tokenizer.json과 onnx/model_qint8_arm64.onnx를 저장소 밖의 같은 폴더에 두고 후자의 이름을 model.onnx로 바꿉니다. 선택적으로 쓰는 Python 어댑터가 두 파일을 검증하고 CPU 출력을 평균한 뒤 단위 길이로 정규화합니다. 해당 환경을 PATH에 두고 루트에서 실행하세요. 실패하면 부분 결과를 버립니다. CI의 Rust 테스트는 모델 없이 동작합니다.

```sh
set -o pipefail
MODEL_DIR=/path/to/assets make -s knowledge-vectors | make -s knowledge-benchmark
```
