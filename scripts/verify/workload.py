WITH_PODS = ("Deployment", "StatefulSet", "DaemonSet", "Job", "CronJob")


def pod_template(manifest):
    spec = manifest["spec"]
    return spec["jobTemplate"]["spec"]["template"] if manifest.get("kind") == "CronJob" else spec["template"]
