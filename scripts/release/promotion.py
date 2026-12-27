#!/usr/bin/env python3
import argparse
import hashlib
import json
import pathlib
import re
import subprocess
import sys
import tarfile
import urllib.error
import urllib.parse
import urllib.request

import dev_identity
import release_candidate
import release_manifest


CANDIDATE = re.compile(r"([0-9]+\.[0-9]+\.[0-9]+)-rc\.([0-9a-f]{7,40})")
FULL_COMMIT = re.compile(r"[0-9a-f]{40}")
CHARTS = ("service", "frontend")
ADMISSION_POLICY = "admission-policy"
REFUSAL = "validationActions: [Deny, Audit]"
CHECKS = (
    ("The gate", "make verify"),
    ("The image scan", "make scan-images"),
    ("The smoke test", "make smoke"),
    ("The end to end test", "make e2e"),
    ("The image list", "make push-manifest"),
    ("The charts", "make push-charts"),
)
MANIFEST_TYPES = ", ".join((
    "application/vnd.oci.image.index.v1+json",
    "application/vnd.docker.distribution.manifest.list.v2+json",
    "application/vnd.oci.image.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.v2+json",
))


class PromotionError(Exception):
    pass


class Missing(PromotionError):
    pass


class Registry:
    def __init__(self, registry):
        self.host, _, self.owner = registry.partition("/")
        local = self.host.split(":")[0] in ("localhost", "127.0.0.1")
        self.scheme = "http" if local else "https"

    def repository(self, name):
        return f"{self.host}/{self.owner}/jaypay-rs-{name}"

    def chart_repository(self, name):
        return f"{self.host}/{self.owner}/jaypay-rs-charts/{name}"

    def image_list(self, name, tag):
        digest, body = self.manifest(self.repository(name), tag)
        platforms = [f"{m['platform']['os']}/{m['platform']['architecture']}"
                     for m in json.loads(body).get("manifests", []) if m.get("platform", {}).get("os") != "unknown"]
        return digest, platforms

    def chart(self, name, tag):
        try:
            return self.manifest(self.chart_repository(name), tag)[0]
        except Missing:
            return None

    def manifest(self, repository, tag):
        url = f"{self.scheme}://{self.host}/v2/{repository.partition('/')[2]}/manifests/{tag}"
        headers = {"Accept": MANIFEST_TYPES}
        try:
            try:
                response = urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=30)
            except urllib.error.HTTPError as error:
                if error.code != 401:
                    raise
                headers["Authorization"] = f"Bearer {self.token(error.headers['WWW-Authenticate'])}"
                response = urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=30)
            body = response.read()
        except urllib.error.HTTPError as error:
            kind = Missing if error.code == 404 else PromotionError
            raise kind(f"cannot read {repository}:{tag}: HTTP {error.code}") from None
        digest = "sha256:" + hashlib.sha256(body).hexdigest()
        served = response.headers.get("Docker-Content-Digest")
        if served and served != digest:
            raise PromotionError(f"{repository}:{tag} is served as {served} but its content is {digest}")
        return digest, body

    @staticmethod
    def token(challenge):
        fields = dict(re.findall(r'(\w+)="([^"]*)"', challenge or ""))
        query = urllib.parse.urlencode({key: fields[key] for key in ("service", "scope") if key in fields})
        with urllib.request.urlopen(f"{fields['realm']}?{query}", timeout=30) as response:
            answer = json.load(response)
        return answer.get("token") or answer["access_token"]


class GitHub:
    def __init__(self, repository):
        self.repository = repository

    def text(self, path, *options):
        result = subprocess.run(["gh", "api", path, *options], capture_output=True, text=True)
        if result.returncode != 0:
            raise PromotionError(f"gh api {path}: {result.stderr.strip()}")
        return result.stdout

    def api(self, path):
        return json.loads(self.text(path))

    def commit(self, short):
        return self.api(f"repos/{self.repository}/commits/{short}")["sha"]

    def commit_url(self, commit):
        return f"https://github.com/{self.repository}/commit/{commit}"

    def release_run(self, commit):
        runs = self.api(f"repos/{self.repository}/actions/workflows/release.yml/runs"
                        f"?head_sha={commit}&event=push&per_page=100")["workflow_runs"]
        runs = [run for run in runs if run["head_branch"].startswith("release/")]
        if not runs:
            return None, []
        run = max(runs, key=lambda run: run["created_at"])
        run["conclusion"] = run.get("conclusion") or run.get("status")
        return run, self.api(f"repos/{self.repository}/actions/runs/{run['id']}/jobs?per_page=100")["jobs"]


def workloads(env_dir, chart):
    return sorted(path.stem for path in (env_dir / chart).glob("*.yaml"))


def image_block(lines):
    start = next((i for i, line in enumerate(lines) if line.rstrip() == "image:"), None)
    if start is None:
        return len(lines), len(lines)
    end = start + 1
    while end < len(lines) and lines[end].startswith(" "):
        end += 1
    return start, end


def read_image(path):
    lines = path.read_text().splitlines()
    start, end = image_block(lines)
    tag = next((line.split(":", 1)[1].strip() for line in lines[start + 1:end] if line.startswith("  tag:")), None)
    digests = dict(re.findall(r"^    ([\w-]+): (sha256:[0-9a-f]{64})$", "\n".join(lines[start + 1:end]), re.MULTILINE))
    return tag, digests


def image_text(path, tag, digests):
    lines = path.read_text().splitlines()
    start, end = image_block(lines)
    kept, inside_digests = [], False
    for line in lines[start + 1:end]:
        if line.startswith("  ") and not line.startswith("   "):
            inside_digests = line.startswith("  digests:")
            if inside_digests or line.startswith("  tag:"):
                continue
        elif inside_digests:
            continue
        kept.append(line)
    pinned = [f"    {name}: {digests[name]}" for name in sorted(digests)]
    block = ["image:", *kept, f"  tag: {tag}", "  digests:" if pinned else "  digests: {}", *pinned]
    return "\n".join([*lines[:start], *block, *lines[end:]]) + "\n"


def charts_text(path, revision, version):
    lines = [line for line in path.read_text().splitlines() if not line.startswith(("chartRevision:", "chartVersion:"))]
    named = [f"chartRevision: {revision}", *([f"chartVersion: {version}"] if version else [])]
    return "\n".join([*named, *lines]) + "\n"


def refusal_text(path):
    lines = path.read_text().splitlines() if path.exists() else []
    kept, inside = [], False
    for line in lines:
        if line.startswith("validationActions:"):
            inside = True
            continue
        if inside and line.startswith((" ", "-")):
            continue
        inside = False
        kept.append(line)
    return "\n".join([REFUSAL, *kept]) + "\n"


def unrefused(env_dir, env):
    if any((env_dir / ADMISSION_POLICY).glob("*.yaml")):
        return []
    return [f"`{env}/{ADMISSION_POLICY}/` holds no values file, so no admission policy checks a pod of `{env}`, "
            f"and `{env}/{ADMISSION_POLICY}.yaml` refuses nothing."]


def charts_setting(env_dir, key):
    return next((line.split(":", 1)[1].strip() for line in (env_dir / "charts.yaml").read_text().splitlines()
                 if line.startswith(f"{key}:")), "")


def charts_of(env_dir):
    return sorted(path.name for path in env_dir.iterdir() if path.is_dir())


def write_version(env_dir, revision, version, tag, digests, dev_candidate=None):
    changes = {env_dir / "charts.yaml": charts_text(env_dir / "charts.yaml", revision, version),
               env_dir / f"{ADMISSION_POLICY}.yaml": refusal_text(env_dir / f"{ADMISSION_POLICY}.yaml")}
    for chart in CHARTS:
        path = env_dir / f"{chart}.yaml"
        changes[path] = image_text(path, tag, {name: digests[name] for name in workloads(env_dir, chart)})
    if dev_candidate:
        try:
            dev_identity.check(env_dir, dev_candidate, revision, changes[env_dir / "service.yaml"])
        except dev_identity.Incompatible as error:
            raise PromotionError(str(error)) from None
        except (OSError, ValueError, KeyError, TypeError, tarfile.TarError, subprocess.SubprocessError):
            raise PromotionError("could not verify Dev service identities and chart inputs") from None
    for path, text in changes.items():
        path.write_text(text)


def candidate_commit(tag, github):
    match = CANDIDATE.fullmatch(tag or "")
    if not match:
        raise PromotionError(f"{tag} is no release candidate X.Y.Z-rc.<sha>")
    return github.commit(match.group(2))


def check_rows(run, jobs):
    rows, problems = [], []
    if run is None:
        return rows, ["No run of release.yml built this commit on a release branch, so nothing records a check of these images."]
    if run["conclusion"] != "success":
        problems.append(f"[The release run]({run['html_url']}) ended in {run['conclusion']}.")
    for title, command in CHECKS:
        pattern = re.compile(rf"\b{re.escape(command)}(\s|$)")
        steps = [(job, step) for job in jobs for step in job.get("steps", []) if pattern.search(step["name"])]
        if not steps:
            problems.append(f"No step of [the release run]({run['html_url']}) ran `{command}`.")
        for job, step in steps:
            link = f"{job['html_url']}#step:{step['number']}:1"
            rows.append(f"| {title}, `{command}` | [{job['name']}]({link}) | {step['conclusion']} |")
            if step["conclusion"] not in ("success", "skipped"):
                problems.append(f"`{command}` ended in {step['conclusion']} in [{job['name']}]({link}).")
        if steps and all(step["conclusion"] == "skipped" for _, step in steps):
            problems.append(f"Every step of [the release run]({run['html_url']}) that runs `{command}` was skipped.")
    return rows, problems


def body(summary, registry, tag, commit, revision, digests, served, charts, env_dir, env, github):
    run, jobs = github.release_run(commit)
    rows, problems = check_rows(run, jobs)
    if revision != commit:
        problems.append(f"The charts are of [{revision[:12]}]({github.commit_url(revision)}), not of "
                        f"[{commit[:12]}]({github.commit_url(commit)}) that built the images. "
                        f"No check ran these images with those charts.")
    else:
        problems += [f"No chart `{registry.chart_repository(name)}` of version `{tag}` is published, "
                     f"so `{env}` reads its charts by commit only."
                     for name in sorted(charts) if charts[name] is None]
    images = []
    for name in sorted(digests):
        current, platforms = served[name]
        images.append(f"| `{registry.repository(name)}` | `{digests[name]}` | {', '.join(platforms)} |")
        if current != digests[name]:
            problems.append(f"`{registry.repository(name)}:{tag}` now names `{current}`, not `{digests[name]}`, "
                            f"so the checks below may be of another build.")
    problems += unrefused(env_dir, env)
    text = [summary, "", f"The API server refuses a pod of `{env}` that breaks a pod rule: `{env}/{ADMISSION_POLICY}.yaml` "
            f"sets `{REFUSAL}`.", ""]
    if problems:
        text += ["## Not checked", "", *(f"- {problem}" for problem in problems), ""]
    text += ["## Images", "", "| Image | Digest | Platforms |", "| --- | --- | --- |", *images, ""]
    if charts and all(charts.values()):
        text += ["## Charts", "", "| Chart | Version | Digest |", "| --- | --- | --- |",
                 *(f"| `{registry.chart_repository(name)}` | `{tag}` | `{charts[name]}` |" for name in sorted(charts)), ""]
    text += ["## Checks", ""]
    if run is not None:
        text += [f"[The release run]({run['html_url']}), attempt {run['run_attempt']}, of `{run['head_branch']}` "
                 f"at [{commit[:12]}]({github.commit_url(commit)}), ended in {run['conclusion']}.", "",
                 "| Check | Job | Result |", "| --- | --- | --- |", *rows]
    else:
        text += ["None found."]
    return "\n".join(text) + "\n", problems


def check_provenance(registry, repository, tag, commit, digests):
    attestations = release_candidate.Attestations(repository, CANDIDATE.fullmatch(tag).group(1), commit)
    for name, digest in sorted(digests.items()):
        try:
            attestations.verify(registry.repository(name), digest)
        except release_candidate.ReleaseError as error:
            raise PromotionError(str(error)) from error


def released_manifest(github, tag, commit):
    version = CANDIDATE.fullmatch(tag).group(1)
    release = github.api(f"repos/{github.repository}/releases/tags/v{version}")
    if release["draft"] or not release["immutable"]:
        raise PromotionError(f"the release v{version} is not published and immutable, so its list of images can still change")
    held = [asset["id"] for asset in release["assets"] if asset["name"] == release_manifest.NAME]
    if len(held) != 1:
        raise PromotionError(f"the release v{version} holds no {release_manifest.NAME}")
    content = github.text(f"repos/{github.repository}/releases/assets/{held[0]}", "--header", "Accept: application/octet-stream")
    try:
        return release_manifest.parse(content, version, commit)
    except release_candidate.ReleaseError as error:
        raise PromotionError(f"the release v{version}: {error}") from error


def check_released(manifest, kind, pinned):
    released = release_manifest.digests(manifest, kind)
    other = sorted(name for name, digest in pinned.items() if released.get(name) != digest)
    if other:
        raise PromotionError(f"v{manifest['version']} was not released with these {kind}: {', '.join(other)}")


def deploy(args, registry, github):
    env_dir = args.environments / args.env
    commit = candidate_commit(args.candidate, github)
    revision = args.chart_revision or commit
    if not FULL_COMMIT.fullmatch(revision):
        raise PromotionError(f"the chart revision {revision} is no full commit")
    names = [name for chart in CHARTS for name in workloads(env_dir, chart)]
    if not names:
        raise PromotionError(f"{env_dir} has no workload of {' or '.join(CHARTS)}")
    served = {name: registry.image_list(name, args.candidate) for name in names}
    digests = {name: digest for name, (digest, _) in served.items()}
    check_provenance(registry, args.repository, args.candidate, commit, digests)
    charts = {name: registry.chart(name, args.candidate) for name in charts_of(env_dir)} if revision == commit else {}
    version = args.candidate if charts and all(charts.values()) else ""
    summary = (f"Deploys the release candidate `{args.candidate}` to `{args.env}`: each image by the digest of its image list, "
               f"and the charts of [{revision[:12]}]({github.commit_url(revision)}).")
    text, problems = body(summary, registry, args.candidate, commit, revision, digests, served, charts, env_dir, args.env, github)
    write_version(env_dir, revision, version, args.candidate, digests,
                  dev_candidate=commit if env_dir.name == "dev" else None)
    return text, problems


def promote(args, registry, github):
    source, target = args.environments / args.source, args.environments / args.target
    revision = charts_setting(source, "chartRevision")
    if not FULL_COMMIT.fullmatch(revision):
        raise PromotionError(f"{source / 'charts.yaml'} sets no full commit")
    tags, digests = set(), {}
    for chart in CHARTS:
        tag, pinned = read_image(source / f"{chart}.yaml")
        missing = [name for name in workloads(target, chart) if name not in pinned]
        if missing:
            raise PromotionError(f"{source / f'{chart}.yaml'} pins no digest of {', '.join(missing)}")
        tags.add(tag)
        digests.update(pinned)
    if len(tags) != 1:
        raise PromotionError(f"{source} names more than one tag: {', '.join(sorted(map(str, tags)))}")
    tag = tags.pop()
    commit = candidate_commit(tag, github)
    summary = (f"Promotes what `{args.source}` runs to `{args.target}`: the release candidate `{tag}` by the same digests, "
               f"and the charts of [{revision[:12]}]({github.commit_url(revision)}).")
    names = [name for chart in CHARTS for name in workloads(target, chart)]
    if revision != commit:
        raise PromotionError(f"{source / 'charts.yaml'} runs the charts of {revision}, and {tag} was built and released from {commit}")
    manifest = released_manifest(github, tag, commit)
    check_released(manifest, "images", {name: digests[name] for name in names})
    check_provenance(registry, args.repository, tag, commit, {name: digests[name] for name in names})
    served = {name: registry.image_list(name, tag) for name in names}
    version = charts_setting(source, "chartVersion")
    if version and version != tag:
        raise PromotionError(f"{source / 'charts.yaml'} names the charts of {version} and the images of {tag}")
    charts = {name: registry.chart(name, tag) if version else None for name in charts_of(target)}
    lost = [registry.chart_repository(name) for name in sorted(charts) if version and charts[name] is None]
    if lost:
        raise PromotionError(f"{args.source} runs the charts of version {version}, and the registry has no {', '.join(lost)} of it")
    check_released(manifest, "charts", {name: digest for name, digest in charts.items() if digest})
    text, problems = body(summary, registry, tag, commit, revision, {name: digests[name] for name in names}, served,
                          charts, target, args.target, github)
    write_version(target, revision, version, tag, digests)
    return text, problems


def main(argv):
    parser = argparse.ArgumentParser(description="Move a version of JayPay in a clone of the environment repository.")
    commands = parser.add_subparsers(dest="command", required=True)
    for name, handler in (("deploy", deploy), ("promote", promote)):
        command = commands.add_parser(name)
        command.set_defaults(handler=handler)
        command.add_argument("--registry", required=True)
        command.add_argument("--repository", required=True)
        command.add_argument("--body", required=True, type=pathlib.Path)
        command.add_argument("environments", type=pathlib.Path)
    commands.choices["deploy"].add_argument("--chart-revision")
    commands.choices["deploy"].add_argument("env")
    commands.choices["deploy"].add_argument("candidate")
    commands.choices["promote"].add_argument("source")
    commands.choices["promote"].add_argument("target")
    args = parser.parse_args(argv)
    try:
        text, problems = args.handler(args, Registry(args.registry), GitHub(args.repository))
    except PromotionError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    args.body.parent.mkdir(parents=True, exist_ok=True)
    args.body.write_text(text)
    print(f"wrote the pull request body to {args.body}")
    if problems:
        print(f"{len(problems)} problems, see Not checked in {args.body}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
