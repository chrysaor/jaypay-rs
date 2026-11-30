#!/usr/bin/env python3
import re
import sys
import time

SAMPLE = re.compile(r'^envoy_cluster_ratelimit_failure_mode_allowed\{(?:[^}]*,)?envoy_cluster_name="([^"]*)"[^}]*\} (\S+)$', re.MULTILINE)


def failed_open(stats, cluster_prefix):
    if not stats.strip():
        return None
    return sum(int(float(value)) for cluster, value in SAMPLE.findall(stats) if cluster.startswith(cluster_prefix))


def calls(count):
    return f"{count} call{'' if count == 1 else 's'}"


def verdict(limit, attempts, let_through, before, after):
    uncounted = None if before is None or after is None or after < before else after - before
    if let_through is None:
        cause = "" if uncounted is None else f", {uncounted} of them because a call to the rate limit service failed"
        return False, f"{attempts} sign-ups in a row were all let through{cause}"
    if let_through <= limit:
        return True, f"the gateway let {let_through} sign-ups through and refused the next"
    if before is None or after is None:
        return False, f"the gateway let {let_through} sign-ups through, more than {limit}, and the count of requests that failed calls let through could not be read"
    if after < before:
        return False, f"the gateway let {let_through} sign-ups through, more than {limit}, and the count of requests that failed calls let through went from {before} to {after}, so a proxy restarted"
    excess = let_through - limit
    if excess <= uncounted:
        their = "its request" if uncounted == 1 else "their requests"
        return True, f"the gateway let {let_through} sign-ups through, {excess} more than {limit}, because {calls(uncounted)} to the rate limit service failed and let {their} through uncounted"
    return False, f"the gateway let {let_through} sign-ups through, {excess} more than {limit}, and only {calls(uncounted)} to the rate limit service failed"


def wait_for_room(second_of_minute, room):
    return 0 if 60 - second_of_minute >= room else 60 - second_of_minute + 2


def optional(value):
    return int(value) if value else None


def main(args):
    if args[:1] == ["failed-open"] and len(args) == 2:
        count = failed_open(sys.stdin.read(), args[1])
        if count is None:
            sys.exit("rate_limit: no proxy of the gateway answered with its statistics")
        print(count)
        return 0
    if args[:1] == ["verdict"] and len(args) == 6:
        passed, message = verdict(int(args[1]), int(args[2]), *(optional(value) for value in args[3:]))
        print(message)
        return 0 if passed else 1
    if args[:1] == ["wait"] and len(args) == 2:
        print(wait_for_room(time.gmtime().tm_sec, int(args[1])))
        return 0
    sys.exit("usage: rate_limit.py failed-open <cluster prefix> < stats | verdict <limit> <attempts> <let through> <failed open before> <failed open after> | wait <seconds of room>")


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
