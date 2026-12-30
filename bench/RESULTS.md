# Benchmark results

One run of each pair, so read these as a first look, not as a measure: models
are not deterministic, and seven tasks are few.

## 2026-12-30, Mistral only

| Configuration | Passed | Cost | Time |
| --- | --- | --- | --- |
| `solo-flash`: Mistral 5 Flash alone, effort high | 7/7 | $0.031 | 185 s |
| `solo-large`: Mistral Large 4 alone, effort high | 6/7 | $0.096 | 287 s |
| `team`: Large 4 leads and reviews, Flash develops | 6/7 | $0.191 | 577 s |

What it says:

- These tasks are too easy to tell the configurations apart: the cheapest
  model alone passes all of them. Harder tasks, taken from real repositories,
  are needed before the team can show what it is worth.
- On easy tasks the team costs about six times more than Flash alone and
  takes three times longer, for no gain.
- The one failure of `solo-large` and of `team` is the same: `node-slugify`,
  on a point the request left open (keep as many whole words as fit). Large 4
  chose the shorter cut, as a lone model and as a lead writing the brief, and
  the reviewer, the same model, approved it. The request has been made
  explicit since; a reviewer from another family is the configuration to try.

## 2026-12-30, the two harder tasks

`py-template` (a template engine to complete) and `node-cache` (an
asynchronous cache with several rules at once), one run each.

| Configuration | Passed | Cost | Time |
| --- | --- | --- | --- |
| `solo-flash` | 2/2 | $0.059 | 514 s |
| `solo-large` | 2/2 | $0.178 | 814 s |
| `team` | 2/2 | $0.255 | 791 s |

What it says:

- Even these tasks do not tell the configurations apart: the cheapest model
  alone passes both. The team costs four times more than Flash alone and
  takes half as long again.
- The first run of the team failed `node-cache` and ran out of time on
  `py-template`, for reasons that were faults of the chain, not of the
  models, and that are fixed since: a delegation refused because the lead
  had named the whole work instead of each task; a reviewer shown the
  compiled files tools leave behind, who refused good work for them; a
  reviewer working at a high effort for four minutes. The figures above are
  the run after those fixes.
- `solo-large` passed `py-template` but its turn ended on a timeout of the
  stream while the model was still thinking; the limit has been raised since.
- What is still missing to judge the team: tasks where a single cheap model
  fails. They will have to come from real repositories.
