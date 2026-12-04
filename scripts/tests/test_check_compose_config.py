import json
import subprocess
import sys
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SCRIPTS))

import check_compose_config


def config(**services):
    return {"services": services}


class ResolvedConfigTests(unittest.TestCase):
    def test_loopback_long_syntax_passes(self):
        ok = config(a={"ports": [{"host_ip": "127.0.0.1", "published": "8188", "target": 8188}]})
        self.assertEqual(check_compose_config.violations(ok), [])

    def test_wildcard_long_syntax_fails(self):
        bad = config(a={"ports": [{"host_ip": "0.0.0.0", "published": "8188", "target": 8188}]})
        self.assertEqual(len(check_compose_config.violations(bad)), 1)

    def test_missing_host_ip_fails(self):
        bad = config(a={"ports": [{"published": "8188", "target": 8188}]})
        self.assertEqual(len(check_compose_config.violations(bad)), 1)

    def test_network_mode_fails(self):
        self.assertEqual(len(check_compose_config.violations(config(a={"network_mode": "host"}))), 1)

    def test_service_without_ports_passes(self):
        self.assertEqual(check_compose_config.violations(config(a={"image": "x"})), [])

    def test_exit_status_reads_stdin(self):
        bad = json.dumps(config(a={"ports": [{"host_ip": "0.0.0.0", "target": 8188}]}))
        result = subprocess.run(
            [sys.executable, str(SCRIPTS / "check_compose_config.py")],
            input=bad, text=True, capture_output=True,
        )
        self.assertEqual(result.returncode, 1)


if __name__ == "__main__":
    unittest.main()
