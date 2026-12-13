# The memory probe of a load measurement kept running after the measurement ended

## What happened

On 2026-12-12 eight containers of the PostgreSQL image were found running on the Docker VM, created on 2026-12-10 and 2026-12-11, each taking about 17% of a CPU, [#573](https://github.com/chrysaor/jaypay-rs/issues/573). Each ran the probe of `scripts/stack/samples.py`, which reads the pressure and the memory of the cgroups every 0.25 seconds. No measurement was running. With them, the load average of the VM reached 265 and `make k8s-smoke` failed with a 504 from Keycloak. After `docker stop`, the load fell to 33.

## Cause

The probe came with [#475](https://github.com/chrysaor/jaypay-rs/pull/475). `watched_machine` started it with `docker run --rm -i`, and `Stream.__exit__` ended the `docker` client with `process.kill()`. A client killed with SIGKILL cannot forward the signal to its container, so the container went on running its loop after every step of every measurement, and `--rm`, which the client carries out when the container exits, never ran. The container had no name, so nothing else could find it and remove it either.

## Fix

- `watched_machine` names the container `jaypay-probe-<pid>-<random>`, so two measurements that run at once do not share a name, and `Stream.__exit__` runs `docker rm -f <name>` after it killed the client, in a `finally`, so a step that fails or is interrupted removes it too.
- Three tests in `scripts/stack/test_samples.py` replace `subprocess.Popen` and `subprocess.run` with fakes and check that the container is named, that `docker rm -f` removes that name after the client is killed, also when the body of the stream raises an error or `KeyboardInterrupt`, and that two probes get different names. All three failed before the fix, the second in both of its cases. A run of `watched_machine` against Docker with `postgres:19.0-alpine` left no container named `jaypay-probe-` after the stream closed.

## Why the checks missed it

The tests of `samples.py` covered how the lines of the probe are read and reported, and none covered how the stream starts and ends a container. A measurement does not check which containers it left behind, and the containers only showed as a slower VM a day later.

## What changed so it is caught next time

The tests of the stream run in `make verify` with the other tests of `scripts/`. A load tool that is itself killed with SIGKILL, or with SIGTERM, which Python does not turn into an exception, still runs no `__exit__`, and its probe is left as before. Its name starts with `jaypay-probe-`, so it can be found.

## What an operator does with a machine that ran the code

List the containers of the PostgreSQL image that run `sh -c` with `/sys/fs/cgroup` mounted at `/cg` and no name of the stack, with `docker ps --filter ancestor=<image of postgres>`, and remove each with `docker rm -f`. A probe left by this release or a later one is listed by `docker ps --filter name=jaypay-probe-`.
