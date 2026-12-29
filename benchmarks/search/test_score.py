import io
import unittest
from contextlib import redirect_stdout

from score import score


class ScoreTests(unittest.TestCase):
    def report(self, pages, rank=None):
        cases = {"known": [{"query": "q"}], "explore": [{"criteria": ["a", "b"]}]}
        run = dict(version="test", started="today", known=[dict(urls=["url"], rank=rank)],
                   explore=[pages])
        output = io.StringIO()
        with redirect_stdout(output):
            score(cases, run)
        return output.getvalue()

    def test_counts_copies_once_per_criterion_and_separates_missing_slots(self):
        report = self.report([
            dict(source="paper", criteria=[1, 2], note="HTML"),
            dict(source="paper", criteria=[1], note="PDF"),
            dict(source="other", criteria=[2], note="replication"),
            dict(failure="403"),
        ])
        self.assertIn("Top 5: 0 of 1", report)
        self.assertIn("independent sources: 1 2", report)
        self.assertIn("Read 3/5, failed 1, missing 1, covered 2/2", report)

    def test_rejects_incomplete_or_invalid_review(self):
        for pages, rank in [([], "review"), ([], 2), ([dict(source="review")], 1),
                            ([dict(source="a", note="test", criteria=[0])], 1)]:
            with self.subTest(pages=pages, rank=rank), self.assertRaises(ValueError):
                self.report(pages, rank)


if __name__ == "__main__":
    unittest.main()
