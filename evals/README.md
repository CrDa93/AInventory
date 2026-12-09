# Evals: how well does the chat answer?

A language model gives a different answer every time, so "I tried it once and it worked" proves little.
These evals ask the customer chat the same questions several times and check every answer against the catalog.

They talk to the real chat API, so they test the whole path: agent, MCP server, database and LLM.
They never press "Conferma", so they change no data and can be run as often as you like.

## Run

Needs Python 3.10 or newer, with no extra packages, and the stack running with Ollama:

```bash
docker compose up -d --build
python evals/run.py                         # 3 runs per case
python evals/run.py --runs 5 --label qwen3:14b
```

The summary is printed at the end. Every answer is saved in `evals/results/<date>_<label>.csv`.

To compare another model, start the chat with it, then pass the same name as `--label`:

```bash
OLLAMA_MODEL=qwen2.5-coder:14b docker compose up -d chat
python evals/run.py --label qwen2.5-coder:14b
```

The grading logic has its own tests, which need no LLM and run in CI:

```bash
python -m unittest discover evals
```

## Cases

Each case in [`cases.json`](cases.json) is one customer message plus what a right answer must contain:

| Check | Meaning |
|---|---|
| `contains` | every one of these texts must be in the reply |
| `any_of` | at least one of these texts must be in the reply |
| `not_regex` | none of these patterns may match, e.g. a product next to another product's price |
| `proposal_total` | the order total the confirmation card must show, in cents, or `null` for no card |

Checks are simple text matches. A right answer worded in an unexpected way can fail, so read the reply in the CSV before trusting a failure.

## Results

All runs used `qwen3:14b` on an AMD RX 7900 XT, against the seed catalog. Each CSV in [`results/`](results/) has every answer.

| Run | Setup | Passed | Typical answer time |
|---|---|---|---|
| [1](results/2026-12-09_1237_qwen3-14b.csv) | model "thinking" on | 23/27 (85%) | 6 s |
| [2](results/2026-12-09_1241_qwen3-14b-nothink.csv) | thinking off | 40/45 (89%) | 1 s |
| [3](results/2026-12-09_1244_qwen3-14b-nothink-search-prompt.csv) | thinking off, prompt says "always search the catalog" | **44/45 (98%)** | 1 s |

Run 1's raw score was 22/27. One failure was the grader's fault: the model said "fuori stock", which wasn't an accepted phrase yet. Run 2 likewise had one answer ("non possiamo") that the fixed grader now accepts. The table counts both as passed.

What each change taught us:

1. **Thinking on (run 1).** 3 of 27 answers never arrived. After a tool call the model sometimes put its whole answer in the `thinking` field and left the reply empty. The agent retried and the model did the same again, 6 times in a row, so the customer got "non disponibile". Once Ollama hit the 2-minute timeout, most likely from the same thinking running on.
2. **Thinking off (run 2).** Answers come 5 to 10 times faster and none got lost. But for "quanto costa la webcam?" the model no longer searched: it asked for the product code instead (0 of 5).
3. **Search rule in the prompt (run 3).** "Per ogni domanda su prodotti... cerca sempre prima con search_products" fixed it (5 of 5). The one failure left: asked "Vorrei 2 tastiere KB-001" without a name, the model once used the message itself as the customer name. The confirmation card would show that name, so the customer sees it before anything is ordered.

The chat now runs with thinking off and the search rule.
