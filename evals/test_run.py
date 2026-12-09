"""Checks the grading logic without an LLM: python -m unittest discover evals"""

import json
import unittest
from pathlib import Path

from run import check

MONITORS = {"id": "m", "contains": ["149,99"], "not_regex": ["MN-024[^\\n]{0,80}299,99"], "proposal_total": None}


class CheckTest(unittest.TestCase):
    def test_right_answer_passes(self):
        body = {"reply": "MN-024 a 149,99 €"}
        self.assertEqual(check(MONITORS, 200, body), [])

    def test_mixed_up_price_fails(self):
        body = {"reply": "MN-024 a 299,99 €, l'altro 149,99 €"}
        self.assertEqual(len(check(MONITORS, 200, body)), 1)

    def test_proposal_must_match_or_be_absent(self):
        order = {"id": "o", "proposal_total": 17998}
        self.assertEqual(check(order, 200, {"reply": "", "proposal": {"total_cents": 17998}}), [])
        self.assertTrue(check(order, 200, {"reply": "fatto"}))
        self.assertTrue(check(MONITORS, 200, {"reply": "149,99", "proposal": {"total_cents": 1}}))

    def test_offline_chat_fails(self):
        self.assertTrue(check(MONITORS, 503, {"error": "non disponibile"}))

    def test_cases_file_is_valid(self):
        cases = json.loads((Path(__file__).parent / "cases.json").read_text(encoding="utf-8"))
        self.assertEqual(len({c["id"] for c in cases}), len(cases))
        for case in cases:
            self.assertIn("ask", case)
            self.assertIn("proposal_total", case)


if __name__ == "__main__":
    unittest.main()
