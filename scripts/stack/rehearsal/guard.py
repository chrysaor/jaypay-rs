import argparse
import socket

PROJECT = "jaypay-rehearsal"
LABEL = "com.docker.compose.project"
NAMES_ANOTHER_PLACE = ("DATABASE_URL", "KUBECONFIG")
STARTS_A_NAME_OF_ANOTHER_PLACE = ("PG", "AWS_", "SMOKE_")
READS_THE_MOVED_CLOCK = "SELECT by FROM public.moved_clock"


class Refused(SystemExit):
    def __init__(self, why):
        super().__init__(f"rehearsal: REFUSED: {why}")


def project(name):
    if name != PROJECT:
        raise Refused(f"the Compose project is {name or 'not named'}, and only {PROJECT} is driven")


def environment(environ):
    found = sorted(name for name in environ
                   if name in NAMES_ANOTHER_PLACE or name.startswith(STARTS_A_NAME_OF_ANOTHER_PLACE))
    if found:
        raise Refused(f"{', '.join(found)} is set, which names a database, a cluster or a stack that is not this "
                      "rehearsal. Run it in a shell without them")


def local_docker(environ, run):
    endpoint = environ.get("DOCKER_HOST")
    if not endpoint or environ.get("DOCKER_CONTEXT"):
        endpoint = run(["docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"]).strip()
    if not endpoint.startswith("unix://"):
        raise Refused(f"Docker is at {endpoint or 'no address'}, and the rehearsal runs only on a local socket")


def no_volumes_of_before(run):
    volumes = run(["docker", "volume", "ls", "--quiet", "--filter", f"label={LABEL}={PROJECT}"]).split()
    if volumes:
        raise Refused(f"the volumes {', '.join(volumes)} of an earlier run exist, and the rehearsal starts from nothing. "
                      "Run make compose-rehearsal-down first")


def listens(port):
    with socket.socket(socket.AF_INET) as client:
        client.settimeout(1)
        return client.connect_ex(("127.0.0.1", port)) == 0


def ports_free(ports, listening=listens):
    held = [str(port) for port in sorted(set(ports)) if listening(port)]
    if held:
        raise Refused(f"the local ports {', '.join(held)} are held by something else. Stop the other stack first")


def before_anything(environ, run, ports, listening=listens):
    environment(environ)
    local_docker(environ, run)
    no_volumes_of_before(run)
    ports_free(ports, listening)


def ours(rows):
    names = []
    for row in rows:
        container = row["Name"].startswith("/")
        name = row["Name"].removeprefix("/")
        if (row.get("Labels") or {}).get(LABEL) != PROJECT or not name.startswith(PROJECT + ("-" if container else "_")):
            raise Refused(f"{name} is not of the project {PROJECT} by its name and its label, so nothing is removed")
        names.append(name)
    return names


def reads_the_moved_clock_first(sql):
    first = sql.split(";", 1)[0].strip()
    if first != READS_THE_MOVED_CLOCK:
        raise Refused("a script of the limits does not read public.moved_clock first, "
                      "so it would also run in a database that is no rehearsal")


class Arguments(argparse.ArgumentParser):
    def error(self, message):
        raise Refused(message)


def arguments(words):
    parser = Arguments(prog="rehearsal.py", allow_abbrev=False)
    parser.add_argument("--keep", action="store_true")
    parser.add_argument("--down", action="store_true")
    return parser.parse_args(words)
