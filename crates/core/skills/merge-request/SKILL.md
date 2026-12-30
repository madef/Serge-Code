---
name: merge-request
description: Open a merge request (GitLab) or a pull request (GitHub) for the current work, from a branch, with a title and a description. Use when the user asks for a merge request, a pull request, an MR or a PR.
---

# Open a merge request

1. Look at the state: `git status --short`, `git branch --show-current`, `git remote -v`, `git log --oneline -5`.
2. Never open it from the default branch. If the work is on `main` or `master`, create a branch named after the change (`git switch -c short-name`) before committing.
3. Commit what belongs to the change, following the project's history style. Do not commit secrets or build output.
4. Push the branch: `git push -u origin <branch>`.
5. Open the request with the tool of the forge, which the remote address tells:
   - GitHub: `gh pr create --title "..." --body "..."`
   - GitLab: `glab mr create --title "..." --description "..."`
   If the tool is missing or not signed in, say so and give the user the address to open it by hand (GitHub: `https://github.com/<owner>/<repo>/compare/<branch>?expand=1`).
6. The description says what changes and why, how it was checked, and what the reviewer should look at. Look for a template first (`.github/pull_request_template.md`, `.gitlab/merge_request_templates/`).

Finish with the address of the request. Do not merge it yourself.
