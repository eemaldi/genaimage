import subprocess
import tempfile
import unittest
from pathlib import Path

from scripts import check_prompt_hash_history as guard

A, B, C = ("a" * 64, "b" * 64, "c" * 64)


def source(**templates):
    entries = "".join(
        f"    (\n        {name},\n        &[{', '.join(chr(34) + h + chr(34) for h in hashes)}],\n    ),\n"
        for name, hashes in templates.items()
    )
    return f"pub(super) const DEFAULT_HASH_HISTORY: &[(&str, &[&str])] = &[\n{entries}];\n"


class HistoryTests(unittest.TestCase):
    def parse(self, **templates):
        return guard.parse_history(source(**templates))

    def test_parses_every_template(self):
        self.assertEqual(self.parse(SYSTEM=[A, B], SUGGEST=[C]), {"SYSTEM": [A, B], "SUGGEST": [C]})

    def test_appending_is_allowed(self):
        self.assertEqual(guard.compare(self.parse(SYSTEM=[A]), self.parse(SYSTEM=[A, B])), [])

    def test_merged_union_in_release_order_is_allowed(self):
        self.assertEqual(guard.compare(self.parse(SYSTEM=[A, B]), self.parse(SYSTEM=[A, B, C])), [])
        self.assertEqual(guard.compare(self.parse(SYSTEM=[A]), self.parse(SYSTEM=[A, C, B])), [])

    def test_a_dropped_or_replaced_hash_fails(self):
        self.assertEqual(len(guard.compare(self.parse(SYSTEM=[A, B]), self.parse(SYSTEM=[A, C]))), 1)
        self.assertEqual(len(guard.compare(self.parse(SYSTEM=[A, B]), self.parse(SYSTEM=[C]))), 2)

    def test_a_reordered_hash_fails(self):
        self.assertEqual(len(guard.compare(self.parse(SYSTEM=[A, B]), self.parse(SYSTEM=[B, A]))), 1)

    def test_a_removed_template_fails(self):
        self.assertEqual(len(guard.compare(self.parse(SYSTEM=[A]), {})), 1)

    def test_the_repository_source_parses(self):
        parsed = guard.parse_history((guard.ROOT / guard.SOURCE).read_text(encoding="utf-8"))
        self.assertEqual(len(parsed), 8)
        self.assertTrue(all(parsed.values()))


class MissingRefTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        subprocess.run(["git", "init", "-q", "-b", "topic"], cwd=self.root, check=True)

    def test_a_missing_ref_is_skipped_locally(self):
        self.assertEqual(guard.check(self.root, strict=False), [])

    def test_a_missing_ref_is_an_error_in_ci(self):
        errors = guard.check(self.root, strict=True)
        self.assertEqual(len(errors), 1)
        self.assertIn("cannot run in CI", errors[0])


if __name__ == "__main__":
    unittest.main()
