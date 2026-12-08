import os
import pathlib
import stat
import subprocess
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent / "push-charts.sh"
VERSION = "1.2.3-rc.abcdef1"

FAKE_DOCKER = """#!/usr/bin/env bash
echo "$*" >>"$CALLS"
case " $* " in
  *" package "*)
    [ "$REFUSE" = package ] && exit 1
    chart=$(basename "$(sed 's/.* package \\([^ ]*\\).*/\\1/' <<<"$*")")
    touch "$PACKAGES/$chart-$VERSION.tgz" ;;
  *" push "*)
    grep -q "second" <<<"$*" && [ "$REFUSE" = push ] && exit 1
    exit 0 ;;
esac
"""


class PushChartsTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = pathlib.Path(folder.name)
        docker = self.folder / "docker"
        docker.write_text(FAKE_DOCKER)
        docker.chmod(docker.stat().st_mode | stat.S_IEXEC)
        self.calls = self.folder / "calls"
        self.calls.touch()
        self.packages = self.folder / "packages"
        self.docker_config = self.folder / "docker-config"
        self.docker_config.mkdir()

    def push(self, registry, version=VERSION, refuse="", charts=("first", "second")):
        environment = dict(
            os.environ,
            PATH=str(self.folder) + os.pathsep + os.environ["PATH"],
            CALLS=str(self.calls),
            PACKAGES=str(self.packages),
            VERSION=version,
            REFUSE=refuse,
            CHART_PACKAGES=str(self.packages),
            DOCKER_CONFIG=str(self.docker_config),
        )
        return subprocess.run(
            [str(SCRIPT), registry, version, *(f"deploy/charts/{chart}" for chart in charts)],
            env=environment, capture_output=True, text=True,
        )

    def helm_calls(self):
        return [line for line in self.calls.read_text().splitlines() if " package " in line or " push " in line]

    def test_each_chart_is_packaged_with_the_version_and_pushed_under_the_charts_of_the_registry(self):
        result = self.push("ghcr.io/example")

        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.helm_calls()
        self.assertEqual(len(calls), 4)
        self.assertIn(f"package deploy/charts/first --version {VERSION} --app-version {VERSION}", calls[0])
        self.assertIn(f"first-{VERSION}.tgz oci://ghcr.io/example/jaypay-rs-charts", calls[1])
        self.assertIn("package deploy/charts/second", calls[2])
        self.assertIn(f"second-{VERSION}.tgz oci://ghcr.io/example/jaypay-rs-charts", calls[3])
        self.assertIn(f"ghcr.io/example/jaypay-rs-charts/second:{VERSION}", result.stdout)

    def test_a_registry_on_this_machine_is_spoken_to_without_tls_and_another_one_with_it(self):
        self.push("localhost:5001/example")
        local = self.helm_calls()
        self.calls.write_text("")
        self.push("ghcr.io/example")
        remote = self.helm_calls()

        self.assertIn("--plain-http", local[1])
        self.assertNotIn("--plain-http", remote[1])

    def test_the_sign_in_of_docker_is_given_to_helm_only_when_there_is_one(self):
        self.push("ghcr.io/example")
        without = self.helm_calls()
        self.calls.write_text("")
        (self.docker_config / "config.json").write_text("{}")
        self.push("ghcr.io/example")
        with_sign_in = self.helm_calls()

        self.assertNotIn("config.json", without[1])
        self.assertIn(f"{self.docker_config}/config.json:/tmp/.docker/config.json:ro", with_sign_in[1])

    def test_a_version_that_is_no_semantic_version_pushes_nothing(self):
        result = self.push("ghcr.io/example", version="v1.2.3")

        self.assertEqual(result.returncode, 2)
        self.assertIn("v1.2.3", result.stderr)
        self.assertEqual(self.helm_calls(), [])

    def test_a_chart_that_the_registry_refuses_fails_the_command(self):
        result = self.push("ghcr.io/example", refuse="push")

        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("jaypay-rs-charts/second:", result.stdout)

    def test_a_chart_that_does_not_package_is_not_pushed(self):
        result = self.push("ghcr.io/example", refuse="package")

        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(self.helm_calls()), 1)


if __name__ == "__main__":
    unittest.main()
