import os
import signal
import subprocess
import sys

OUT_OF_TIME = 124
USAGE = 2


def stop(group):
    try:
        os.killpg(group, signal.SIGKILL)
    except ProcessLookupError:
        pass


def main(arguments):
    try:
        seconds = int(arguments[0])
    except (IndexError, ValueError):
        seconds = 0
    command = arguments[1:]
    if seconds <= 0 or not command:
        print("usage: deadline.py <seconds above zero> <command> [argument ...]", file=sys.stderr)
        return USAGE

    process = subprocess.Popen(command, start_new_session=True)

    def interrupted(number, _frame):
        stop(process.pid)
        sys.exit(128 + number)

    signal.signal(signal.SIGINT, interrupted)
    signal.signal(signal.SIGTERM, interrupted)
    try:
        return process.wait(timeout=seconds)
    except subprocess.TimeoutExpired:
        stop(process.pid)
        process.wait()
        print(
            f"still running after {seconds} seconds and stopped: {' '.join(command)}",
            file=sys.stderr,
        )
        return OUT_OF_TIME


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
