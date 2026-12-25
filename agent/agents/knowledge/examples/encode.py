import hashlib
import os
import re
import sys
from pathlib import Path

import numpy as np
import onnxruntime as ort
from tokenizers import Tokenizer


docs = Path(__file__).resolve().parents[3] / "docs"
assets = Path(os.environ["MODEL_DIR"])
model_sha256 = "783fea82d71a58179b830a4dbd2d58447e640609e98eedf9ffa12622d375a672"
vocab_sha256 = "2c3387be76557bd40970cec13153b3bbf80407865484b209e655e5e4729076b8"
limit = 126


def checked(name, digest):
    path = assets / name
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise ValueError(f"unexpected {name}")
    return str(path)


ort.disable_telemetry_events()
model = ort.InferenceSession(
    checked("model.onnx", model_sha256),
    providers=["CPUExecutionProvider"],
)
tokenizer = Tokenizer.from_file(checked("tokenizer.json", vocab_sha256))
tokenizer.padding = None
tokenizer.truncation = None
compiled = tokenizer.compile()


def tokens(text):
    ids = list(compiled.encode(text).ids)
    if ids[0] != 0 or ids[-1] != 2:
        raise ValueError("unexpected special tokens")
    return ids[1:-1]


def embed(content):
    if not 0 < len(content) <= limit:
        raise ValueError("invalid input length")
    ids = np.array([[0, *content, 2]], dtype=np.int64)
    hidden = model.run(None, {
        "input_ids": ids,
        "attention_mask": np.ones_like(ids),
        "token_type_ids": np.zeros_like(ids),
    })[0]
    pooled = hidden[0].mean(axis=0)
    vector = pooled / np.linalg.norm(pooled)
    return " ".join(map(str, vector))


def structured(title, body):
    prefix = tokens(title)
    capacity = limit - len(prefix)
    if capacity <= 0:
        raise ValueError("title too long")
    group = []
    for sentence in re.split(r"(?<=[.!?])\s+|(?<=[。！？])\s*", body):
        if not sentence:
            continue
        part = tokens(sentence)
        if group and len(group) + len(part) > capacity:
            yield prefix + group
            group = []
        while len(part) > capacity:
            yield prefix + part[:capacity]
            part = part[capacity:]
        group.extend(part)
    if group:
        yield prefix + group


def chunks(lang, key, section):
    title, body = section.split("\n", 1)
    body = re.split(r"\[[^\]]*\]\(", body, maxsplit=1)[0]
    body = body.replace("**", "").replace("`", "").strip()
    if key.startswith("customer-") and "　" in body.partition("\n")[0]:
        body = body.split("\n\n", 1)[1]
    body = re.sub(r"\n\n[^\n]+·$", "", body).strip()
    title = title.replace("`", "")
    full = tokens(title + " " + body)
    if len(full) > limit:
        print(f"truncated {lang} {key} {len(full)}", file=sys.stderr)
    yield "faq", full[:limit]
    for start in range(0, len(full), 64):
        yield "window", full[start:start+80]
        if start+80 >= len(full):
            break
    for group in structured(title, body):
        yield "structure", group


def run():
    for lang in ["en", "ja", "ko"]:
        for role in ["customer", "merchant", "operator"]:
            chapter = (docs / "manual" / f"{role}.{lang}.md").read_text(encoding="utf-8")
            for block in chapter.split("\n## ")[1:]:
                key, section = block.split(" | ", 1)
                batches = {}
                for kind, content in chunks(lang, key, section):
                    batches.setdefault(kind, []).append(embed(content))
                for kind, vectors in batches.items():
                    print(lang, kind, key, f"{len(vectors)}:" + ";".join(vectors), sep="\t")
        cases = docs / "evaluation" / "questions" / f"manual.{lang}.md"
        rows = [r for r in cases.read_text(encoding="utf-8").splitlines() if r.startswith("| ")]
        for row in rows[2:]:
            key, *questions = [s.strip() for s in row.strip("|").split("|")]
            for kind, query in zip(["direct", "alternate", "casual"], questions, strict=True):
                print(lang, kind, key, embed(tokens(query)), sep="\t")


if __name__ == "__main__":
    run()
