#!/usr/bin/env python3
import pathlib
import shutil
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "release"))

import admission_policy
import promotion


def main():
    root, out = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
    shutil.rmtree(out, ignore_errors=True)
    for env in admission_policy.REFUSING_ENVS:
        source = root / "deploy" / "envs" / env
        target = out / env
        target.mkdir(parents=True)
        if (source / promotion.ADMISSION_POLICY).is_dir():
            shutil.copytree(source / promotion.ADMISSION_POLICY, target / promotion.ADMISSION_POLICY)
        (target / f"{promotion.ADMISSION_POLICY}.yaml").write_text(promotion.refusal_text(source / f"{promotion.ADMISSION_POLICY}.yaml"))


if __name__ == "__main__":
    main()
