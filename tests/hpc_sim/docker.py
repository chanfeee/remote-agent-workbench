"""Select a cached AMD64 image on a local Docker daemon."""

from dataclasses import dataclass
import os
from pathlib import Path
import subprocess


PLATFORM = "linux/amd64"
CACHED_IMAGES = (
    "raw-remote-test-almalinux:latest",
    "raw-remote-test-ubuntu:latest",
    "almalinux:9",
    "ubuntu:24.04",
)
# The architecture-specific repository keeps any cached ARM64 tags intact.
FALLBACK_IMAGE = "amd64/ubuntu:24.04"


@dataclass
class Docker:
    context: str = ""
    host: str = ""
    api: str = ""

    def run(self, *args, check=True, timeout=35):
        env = os.environ.copy()
        for name in ("DOCKER_HOST", "DOCKER_CONTEXT", "DOCKER_API_VERSION"):
            env.pop(name, None)
        if self.host:
            env["DOCKER_HOST"] = self.host
        if self.api:
            env["DOCKER_API_VERSION"] = self.api
        prefix = ["docker", "--context", self.context] if self.context else ["docker"]
        result = subprocess.run(
            [*prefix, *args], env=env, capture_output=True, text=True, timeout=timeout,
        )
        if check and result.returncode:
            raise RuntimeError(f"Docker {' '.join(args)} failed\n{result.stdout}{result.stderr}")
        return result

    def output(self, *args):
        return self.run(*args).stdout.strip()

    def has_image(self, name):
        template = "{{.Os}}/{{.Architecture}}"
        for options in (("--platform", PLATFORM), ()):
            result = self.run("image", "inspect", *options, "--format", template, name, check=False)
            if result.returncode == 0 and result.stdout.strip() == PLATFORM:
                return True
        return False


def select_image():
    api = os.environ.get("DOCKER_API_VERSION", "")
    desktop_socket = Path.home() / ".docker/run/docker.sock"
    contexts = ("default", "desktop-linux")
    versions = (api, "") if api else ("",)
    candidates = [Docker(context=context, api=version) for version in versions for context in contexts]
    if desktop_socket.is_socket():
        candidates.extend(Docker(host=f"unix://{desktop_socket}", api=version) for version in ("1.48", ""))

    available = []
    errors = []
    for docker in candidates:
        if docker.context:
            endpoint = docker.run(
                "context", "inspect", "--format", "{{.Endpoints.docker.Host}}", check=False,
            )
            if endpoint.returncode or not endpoint.stdout.startswith("unix://"):
                errors.append(endpoint.stderr.strip() or f"{docker.context} is not a local Unix socket")
                continue
        version = docker.run("version", "--format", "{{.Server.Version}}", check=False)
        if version.returncode:
            errors.append(version.stderr.strip())
            continue
        available.append(docker)
        for name in (*CACHED_IMAGES, FALLBACK_IMAGE):
            if docker.has_image(name):
                return docker, name

    if not available:
        raise RuntimeError("No local Docker daemon is available\n" + "\n".join(errors))
    docker = available[0]
    print(f"No cached {PLATFORM} fixture image found. Pulling {FALLBACK_IMAGE}.", flush=True)
    docker.run("pull", "--platform", PLATFORM, FALLBACK_IMAGE, timeout=180)
    return docker, FALLBACK_IMAGE
