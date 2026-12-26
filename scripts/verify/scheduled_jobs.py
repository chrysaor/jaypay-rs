#!/usr/bin/env python3
import os
import re

import kept_periods
from workload import pod_template

HERE = "SCHEDULED_JOBS_HERE"
UTC = "Etc/UTC"
ONE_MINUTE_OF_EVERY_HOUR = re.compile(r"^([0-5]?[0-9]) \* \* \* \*$")
HOUR = 3600
JOBS = {
    "money-query-service": {
        "forget-handled-recharges": (
            os.path.join("backend", "services", "money-query-service", "src", "lib.rs"), "FORGET_EVERY", "FORGET_AFTER_THE_HOUR"),
    },
}


def in_the_code(root, service, job):
    path, period, offset = JOBS[service][job]
    with open(os.path.join(root, path), encoding="utf-8") as handle:
        text = handle.read()
    return path, {name: kept_periods.kept_seconds(text, name) for name in (period, offset)}


def schedule_problems(root, where, service, job, schedule):
    path, constants = in_the_code(root, service, job)
    missing = [name for name, seconds in constants.items() if seconds is None]
    if missing:
        return [f"{where}: {path} has no constant {' and '.join(missing)} in whole seconds, so nothing says when the code expects the job"]
    (period, every), (offset, after) = constants.items()
    found = ONE_MINUTE_OF_EVERY_HOUR.match(schedule or "")
    if not found or every != HOUR or after != int(found.group(1)) * 60:
        return [f"{where}: the schedule {schedule} does not start the job once in each slot of the code, which begins {after} seconds "
                f"after every {every} seconds, {offset} and {period} of {path}, so write it as one minute of every hour that agrees with them"]
    return []


def tokens(pod):
    found = [] if pod.get("automountServiceAccountToken") is False else ["the token its service account mounts by itself"]
    found += [f"the volume {volume['name']}" for volume in pod.get("volumes") or []
              for source in (volume.get("projected") or {}).get("sources") or [] if "serviceAccountToken" in source]
    return found


def problems(root, env, manifests):
    found = []
    services = {manifest["metadata"]["name"]: pod_template(manifest)["spec"]["containers"][0]
                for manifest in manifests if manifest.get("kind") == "Deployment"}
    left_to_a_cron_job = {name for name, container in services.items()
                          if any(entry["name"] == HERE and entry.get("value") == "false" for entry in container.get("env") or [])}
    started = set()
    for manifest in manifests:
        if manifest.get("kind") != "CronJob":
            continue
        where = f"{env}/{manifest['metadata']['name']}"
        spec, pod = manifest["spec"], pod_template(manifest)["spec"]
        container = pod["containers"][0]
        service, job = pod.get("serviceAccountName"), (container.get("args") or [None])[0]
        started.add(service)
        if job not in JOBS.get(service, {}):
            found.append(f"{where}: runs {job} of {service}, a job that scripts/verify/scheduled_jobs.py does not know, so nothing compares its schedule with the code")
        else:
            found += schedule_problems(root, where, service, job, spec.get("schedule"))
        if spec.get("timeZone") != UTC:
            found.append(f"{where}: its schedule is read in {spec.get('timeZone') or 'the time zone of the cluster'}, and the slots of the code are counted in UTC, set timeZone {UTC}")
        if spec.get("concurrencyPolicy") != "Forbid":
            found.append(f"{where}: concurrencyPolicy is {spec.get('concurrencyPolicy') or 'Allow'}, so two pods of the job can run at once, set Forbid")
        for token in tokens(pod):
            found.append(f"{where}: calls nothing but its database, and {token} gives it a token it does not use")
        if service not in services:
            found.append(f"{where}: runs as {service}, and the environment has no Deployment {service}")
            continue
        if container.get("image") != services[service].get("image"):
            found.append(f"{where}: runs the image {container.get('image')}, not {services[service].get('image')} of {service}")
        if service not in left_to_a_cron_job:
            found.append(f"{where}: {service} starts the job by itself too, set {HERE} to false on its Deployment")
    for service in sorted(left_to_a_cron_job - started):
        found.append(f"{env}/{service}: {HERE} is false and no CronJob runs as {service}, so nothing starts its scheduled jobs")
    return found


def compose_problems(services):
    return [f"{service}: compose.yaml runs no CronJob, so the service starts its scheduled jobs by itself, set {HERE} to \"true\""
            for service in sorted(JOBS) if service in services and (services[service].get("environment") or {}).get(HERE) != "true"]
