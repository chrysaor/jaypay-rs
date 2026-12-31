#!/usr/bin/env python3
import os
import sys
import time

from rehearsal import guard
from rehearsal.batches import Batches
from rehearsal.cutover import Cutover
from rehearsal.stack import Stack, run


def main(words):
    arguments = guard.arguments(words)
    stack = Stack()
    guard.environment(os.environ)
    guard.local_docker(os.environ, run)
    if arguments.down:
        stack.remove()
        print("rehearsal: removed the containers, the network and the volumes of jaypay-rehearsal")
        return
    guard.no_volumes_of_before(run)
    guard.ports_free(stack.published_ports())
    started = time.monotonic()
    took = []
    try:
        for name, step in Cutover(Batches(stack)).steps():
            print(f"rehearsal: {name}", flush=True)
            began = time.monotonic()
            step()
            took.append((time.monotonic() - began, name))
            print(f"rehearsal: {took[-1][0]:7.1f}s", flush=True)
    except BaseException:
        print(stack.last_lines(), file=sys.stderr)
        raise
    finally:
        if arguments.keep:
            print("rehearsal: the stack is kept. Remove it with make compose-rehearsal-down")
        else:
            stack.remove()
    print(f"rehearsal: PASSED in {time.monotonic() - started:.0f} seconds")
    for seconds, name in took:
        print(f"rehearsal: {seconds:7.1f}s  {name}")


if __name__ == "__main__":
    main(sys.argv[1:])
