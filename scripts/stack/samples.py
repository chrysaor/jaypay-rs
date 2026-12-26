import os
import subprocess
import threading
import time
import uuid

SAMPLE_INTERVAL = 0.25
GAP_SECONDS = 1.0
FALLEN_SHARE = 0.5
KEPT_AROUND = 5
ACTIVITY = (
    "SELECT 'tick', '', '', 1, 0 "
    "UNION ALL "
    "SELECT datname, coalesce(state, ''), coalesce(wait_event_type || ':' || wait_event, ''), count(*), "
    "coalesce(round(max(extract(epoch FROM clock_timestamp() - xact_start))::numeric, 3), 0) "
    "FROM pg_stat_activity WHERE backend_type = 'client backend' AND pid <> pg_backend_pid() AND datname IS NOT NULL GROUP BY 1, 2, 3"
)
ONCE_A_STEP = {
    "io": "SELECT coalesce(sum(writes), 0), coalesce(sum(write_time), 0), coalesce(sum(fsyncs), 0), coalesce(sum(fsync_time), 0), coalesce(sum(extends), 0) FROM pg_stat_io",
    "wal": "SELECT wal_records, wal_fpi, wal_bytes, wal_buffers_full FROM pg_stat_wal",
    "checkpoints": "SELECT num_timed, num_requested, write_time, sync_time, buffers_written FROM pg_stat_checkpointer",
}
ONCE_A_STEP_NAMES = {
    "io": ("writes", "writeMs", "fsyncs", "fsyncMs", "extends"),
    "wal": ("records", "fullPageImages", "bytes", "buffersFull"),
    "checkpoints": ("timed", "requested", "writeMs", "syncMs", "buffersWritten"),
}
PROBE = """
dirs=""
for id in "$@"; do
  for dir in /cg/docker/$id /cg/system.slice/docker-$id.scope; do
    [ -d "$dir" ] && dirs="$dirs $id:$dir"
  done
done
total() { awk -v kind="$2" '$1 == kind { sub("total=", "", $5); print $5 }' "$1" 2>/dev/null; }
while :; do
  echo "P $(total /proc/pressure/io some) $(total /proc/pressure/io full) $(total /proc/pressure/cpu some) $(total /proc/pressure/memory some) $(total /proc/pressure/memory full)"
  for pair in $dirs; do
    id=${pair%%:*}; dir=${pair#*:}
    echo "M $id $(cat $dir/memory.current 2>/dev/null) $(awk '$1 == "anon" || $1 == "file" || $1 == "kernel" || $1 == "sock" { printf "%s ", $2 }' $dir/memory.stat 2>/dev/null) $(cat $dir/memory.peak 2>/dev/null) $(awk '$1 == "oom_kill" || $1 == "max" { printf "%s ", $2 }' $dir/memory.events 2>/dev/null)"
  done
  sleep 0.25
done
"""
PRESSURES = ("ioSome", "ioFull", "cpuSome", "memorySome", "memoryFull")
MEMORY = ("current", "anon", "file", "kernel", "sock", "peak", "max", "oomKill")


def activity(line):
    fields = line.split("\t")
    if len(fields) != 5:
        return None
    try:
        return {"database": fields[0], "state": fields[1], "wait": fields[2], "count": int(fields[3]), "oldest": float(fields[4])}
    except ValueError:
        return None


def probed(line):
    fields = line.split()
    try:
        if fields[:1] == ["P"] and len(fields) == 6:
            return "pressure", dict(zip(PRESSURES, (int(value) for value in fields[1:])))
        if fields[:1] == ["M"] and len(fields) == 10:
            return fields[1], dict(zip(MEMORY, (int(value) for value in fields[2:])))
    except ValueError:
        return None
    return None


def gaps(times, least=GAP_SECONDS):
    return [{"from": round(before, 2), "seconds": round(after - before, 2)} for before, after in zip(times, times[1:]) if after - before >= least]


def falls(done, rate, duration, share=FALLEN_SHARE):
    counted = [0] * int(duration)
    for at in done:
        if 0 <= at < len(counted):
            counted[int(at)] += 1
    found = []
    for second, count in enumerate(counted):
        if count >= share * rate:
            continue
        if found and found[-1]["from"] + found[-1]["seconds"] == second:
            found[-1]["seconds"] += 1
            found[-1]["completed"].append(count)
        else:
            found.append({"from": second, "seconds": 1, "completed": [count]})
    return found


def around(samples, start, seconds, margin=KEPT_AROUND):
    return [sample for sample in samples if start - margin <= sample["at"] <= start + seconds + margin]


def difference(before, after):
    return {name: round(after[name] - before[name], 3) for name in after if name in before}


def busiest(samples):
    found = {}
    for sample in samples:
        for row in sample["rows"]:
            if row["state"] in ("", "idle"):
                continue
            name = f"{row['database']} {row['state']} {row['wait'] or 'running'}"
            found[name] = found.get(name, 0) + row["count"]
    return dict(sorted(found.items(), key=lambda item: -item[1])[:5])


def told(step):
    lines = []
    rate = step["rate"]
    kept = step.get("samples", {})
    for fall in step.get("falls", []):
        least = min(fall["completed"])
        lines.append(f"at {rate:g} a second: from second {fall['from']} for {fall['seconds']} seconds fewer than half completed, {least} in the lowest second")
    for gap in kept.get("postgresSilent", []):
        lines.append(f"at {rate:g} a second: PostgreSQL gave no sample from second {gap['from']:g} for {gap['seconds']:g} seconds")
    for name, memory in sorted(kept.get("memory", {}).items()):
        if memory.get("oomKill", 0) > 0 or memory.get("max", 0) > 0:
            lines.append(f"at {rate:g} a second: the memory of {name} reached its limit {memory.get('max', 0)} times and the kernel killed {memory.get('oomKill', 0)}, peak {memory.get('peak', 0) / 1048576:.1f} MiB, of it anon {memory.get('anon', 0) / 1048576:.1f}, file {memory.get('file', 0) / 1048576:.1f}, kernel {memory.get('kernel', 0) / 1048576:.1f}, sock {memory.get('sock', 0) / 1048576:.1f}")
    return lines


class Stream:
    def __init__(self, command, given=None, removed=None, env=None):
        self.command = command
        self.given = given
        self.removed = removed
        self.env = env
        self.lines = []
        self.process = None
        self.thread = threading.Thread(target=self.read, daemon=True)

    def read(self):
        for line in self.process.stdout:
            self.lines.append((time.monotonic(), line.rstrip("\n")))

    def __enter__(self):
        self.process = subprocess.Popen(self.command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, bufsize=1, env=self.env)
        if self.given is not None:
            self.process.stdin.write(self.given)
            self.process.stdin.flush()
        self.thread.start()
        return self

    def __exit__(self, *_):
        try:
            self.process.kill()
            self.process.wait(timeout=10)
            self.thread.join(timeout=10)
        finally:
            if self.removed is not None:
                subprocess.run(self.removed, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30, check=False, env=self.env)


def session_name():
    return f"jaypay-load-{os.getpid()}-{uuid.uuid4().hex[:12]}"


def watched_statement(reach, given, env=None):
    session = session_name()
    watching = [*reach, "psql", "-U", "jaypay", "-d", f"dbname=postgres application_name={session}", "-v", "ON_ERROR_STOP=1", "-tA", "-F", "\t"]
    ending = [*reach, "psql", "-U", "jaypay", "-d", "postgres", "-tA", "-c", f"SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = '{session}' AND pid <> pg_backend_pid()"]
    return Stream(watching, given, removed=ending, env=env)


def watched_activity(postgres):
    return watched_statement(["docker", "exec", "-i", postgres], f"{ACTIVITY} \\watch {SAMPLE_INTERVAL}\n")


def probe_name():
    return f"jaypay-probe-{os.getpid()}-{uuid.uuid4().hex[:12]}"


def watched_machine(image, ids):
    name = probe_name()
    return Stream(["docker", "run", "--rm", "-i", "--name", name, "--volume", "/sys/fs/cgroup:/cg:ro", "--entrypoint", "sh", image, "-c", PROBE, "probe", *ids], removed=["docker", "rm", "-f", name])


def activity_samples(lines, begun):
    samples = []
    for at, line in lines:
        row = activity(line)
        if row is None:
            continue
        if row["database"] == "tick":
            samples.append({"at": round(at - begun, 2), "rows": []})
        elif samples:
            samples[-1]["rows"].append(row)
    return samples


def machine_samples(lines, begun, names):
    pressure, memory = [], {name: [] for name in names.values()}
    for at, line in lines:
        found = probed(line)
        if found is None:
            continue
        kind, values = found
        if kind == "pressure":
            pressure.append({"at": round(at - begun, 2), **values})
        elif kind in names:
            memory[names[kind]].append({"at": round(at - begun, 2), **values})
    return pressure, memory


def highest(samples):
    if not samples:
        return {}
    top = max(samples, key=lambda sample: sample["current"])
    last = samples[-1]
    first = samples[0]
    return {**top, "peak": max(sample["peak"] for sample in samples), "max": last["max"] - first["max"], "oomKill": last["oomKill"] - first["oomKill"]}
