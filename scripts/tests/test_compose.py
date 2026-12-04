import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent


class ComfyUIComposeTests(unittest.TestCase):
    def test_compose_has_only_the_comfyui_service(self):
        text = (ROOT / "compose.yaml").read_text(encoding="utf-8")
        self.assertRegex(text, r"(?ms)^services:\s+comfyui:")
        self.assertNotRegex(text, r"(?m)^\s+(bridge|ollama):")
        self.assertNotIn("compose.nvidia.yaml", text)
        self.assertNotIn("compose.rocm.yaml", text)

    def test_host_port_is_loopback_only(self):
        text = (ROOT / "compose.yaml").read_text(encoding="utf-8")
        self.assertIn('"127.0.0.1:${COMFYUI_PORT:-8188}:8188"', text)

    def test_gpu_devices_and_groups_are_configured(self):
        text = (ROOT / "compose.yaml").read_text(encoding="utf-8")
        self.assertIn("/dev/kfd:/dev/kfd", text)
        self.assertIn("/dev/dri:/dev/dri", text)
        self.assertIn('"${VIDEO_GID:-39}"', text)
        self.assertIn('"${RENDER_GID:-105}"', text)
        self.assertNotIn("privileged:", text)

    def test_data_mounts_cover_comfyui_user_data(self):
        text = (ROOT / "compose.yaml").read_text(encoding="utf-8")
        for directory in ("models", "custom_nodes", "input", "output", "user", "workflows"):
            self.assertRegex(text, rf"(?m)^\s+- \./data/{directory}:")
        self.assertEqual(text.count(":Z"), 6)

    def test_runtime_pins_amd_base_and_comfyui_commit(self):
        text = (ROOT / "Dockerfile").read_text(encoding="utf-8")
        self.assertRegex(text, r"(?m)^FROM docker\.io/rocm/pytorch:[\w._-]+@sha256:[0-9a-f]{64}$")
        self.assertRegex(text, r"COMFYUI_COMMIT=[0-9a-f]{40}")
        self.assertIn("--no-deps", text)
        self.assertIn("--no-cache", text)
        self.assertRegex(
            text,
            r"(?m)^FROM ghcr\.io/astral-sh/uv:0\.13\.13@sha256:[0-9a-f]{64} AS uv$",
        )
        self.assertIn(
            "RUN --mount=from=uv,source=/uv,target=/usr/local/bin/uv",
            text,
        )
        self.assertIn("uv pip install --python /opt/venv/bin/python3", text)
        self.assertNotRegex(text, r"(?m)^COPY --from=uv ")
        self.assertRegex(text, r"(?m)^COPY requirements\.lock ")

    def test_python_lock_contains_only_exact_versions(self):
        lines = (ROOT / "requirements.lock").read_text(encoding="utf-8").splitlines()
        self.assertGreater(len(lines), 20)
        for line in lines:
            self.assertRegex(line, r"^[A-Za-z0-9_.-]+==[^\s<>=]+$")

    def test_data_and_env_are_ignored(self):
        text = (ROOT / ".gitignore").read_text(encoding="utf-8").splitlines()
        self.assertIn(".env", text)
        self.assertIn("/data/", text)


if __name__ == "__main__":
    unittest.main()
