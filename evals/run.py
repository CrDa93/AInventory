"""Measures how well the customer chat answers, by asking it the questions in cases.json.

It talks to the real chat API, so it tests the whole path: page API, agent, MCP server, database and LLM.
It never confirms an order, so it changes no data and can be run as often as you like.

    python evals/run.py                      # 3 runs per case against http://127.0.0.1:8090
    python evals/run.py --runs 5 --label qwen3:14b
"""

import argparse
import csv
import json
import re
import statistics
import time
import urllib.error
import urllib.request
from datetime import datetime
from pathlib import Path

HERE = Path(__file__).parent


def ask_chat(base_url: str, question: str) -> tuple[int, dict]:
    """Sends one customer message and returns (HTTP status, JSON body)."""
    body = json.dumps({"messages": [{"role": "user", "content": question}]}).encode()
    request = urllib.request.Request(
        f"{base_url}/api/chat", data=body, headers={"Content-Type": "application/json"}
    )
    try:
        with urllib.request.urlopen(request, timeout=180) as response:
            return response.status, json.load(response)
    except urllib.error.HTTPError as error:  # 422 / 503 still carry a JSON body
        return error.code, json.load(error)


def check(case: dict, status: int, body: dict) -> list[str]:
    """Returns the list of failed checks; an empty list means the answer passed."""
    if status != 200:
        return [f"HTTP {status}: {body.get('error', '')}"]
    reply = body.get("reply", "").lower()
    proposal = body.get("proposal")
    failures = []
    for text in case.get("contains", []):
        if text.lower() not in reply:
            failures.append(f"missing '{text}'")
    if "any_of" in case and not any(text.lower() in reply for text in case["any_of"]):
        failures.append("none of the expected phrases")
    for pattern in case.get("not_regex", []):
        if re.search(pattern, body.get("reply", ""), re.IGNORECASE):
            failures.append(f"wrong pairing /{pattern}/")
    expected_total = case.get("proposal_total")
    actual_total = proposal["total_cents"] if proposal else None
    if expected_total != actual_total:
        failures.append(f"proposal total {actual_total}, expected {expected_total}")
    return failures


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--url", default="http://127.0.0.1:8090", help="chat base URL")
    parser.add_argument("--runs", type=int, default=3, help="runs per case (answers vary between runs)")
    parser.add_argument("--label", default="qwen3:14b", help="model name, written in the results file")
    args = parser.parse_args()

    cases = json.loads((HERE / "cases.json").read_text(encoding="utf-8"))
    rows = []
    for case in cases:
        for run in range(1, args.runs + 1):
            start = time.monotonic()
            status, body = ask_chat(args.url, case["ask"])
            seconds = round(time.monotonic() - start, 1)
            failures = check(case, status, body)
            rows.append({"case": case["id"], "run": run, "passed": not failures, "seconds": seconds,
                         "failures": "; ".join(failures), "reply": body.get("reply") or body.get("error", "")})
            mark = "ok  " if not failures else "FAIL"
            print(f"{mark} {case['id']:<20} {seconds:>5}s  {'; '.join(failures)}")

    print(f"\n{'case':<22}{'passed':>8}{'median s':>10}")
    for case in cases:
        mine = [r for r in rows if r["case"] == case["id"]]
        passed = sum(r["passed"] for r in mine)
        print(f"{case['id']:<22}{f'{passed}/{len(mine)}':>8}{statistics.median(r['seconds'] for r in mine):>10}")
    total = sum(r["passed"] for r in rows)
    print(f"{'TOTAL':<22}{f'{total}/{len(rows)}':>8}")

    results = HERE / "results"
    results.mkdir(exist_ok=True)
    out = results / f"{datetime.now():%Y-%m-%d_%H%M}_{re.sub(r'[^A-Za-z0-9.-]', '-', args.label)}.csv"
    with out.open("w", newline="", encoding="utf-8") as f:
        writer = csv.DictWriter(f, fieldnames=["case", "run", "passed", "seconds", "failures", "reply"])
        writer.writeheader()
        writer.writerows(rows)
    print(f"\nEvery answer is saved in {out}")


if __name__ == "__main__":
    main()
