import os
import sys


class Refused(Exception):
    pass


def named(crates):
    return [arg for crate in crates for arg in ("-p", crate)]


def scope(environment):
    affected = environment.get("VERIFY_BACKEND_AFFECTED", "").split()
    if not affected:
        raise Refused("VERIFY_BACKEND_AFFECTED is empty, send all, none or the names of crates")
    part = environment.get("VERIFY_BACKEND_PACKAGES", "").split()
    excluded = environment.get("VERIFY_BACKEND_EXCLUDE", "").split()
    if affected == ["none"]:
        return [], []
    if affected == ["all"]:
        if part:
            return named(part), []
        return ["--workspace"] + [arg for crate in excluded for arg in ("--exclude", crate)], ["--workspace"]
    if part:
        return named(crate for crate in part if crate in affected), []
    return named(crate for crate in affected if crate not in excluded), named(affected)


def main():
    try:
        tested, linted = scope(os.environ)
    except Refused as refused:
        print(f"backend-scope: {refused}", file=sys.stderr)
        return 1
    if sys.argv[1:] == ["work"]:
        print(f"work={'true' if tested or linted else 'false'}")
    else:
        print(" ".join(tested))
        print(" ".join(linted))
    return 0


if __name__ == "__main__":
    sys.exit(main())
