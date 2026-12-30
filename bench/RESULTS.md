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
