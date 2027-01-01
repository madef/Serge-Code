# Changelog

## 0.18.0 (2027-01-01)

- Writing during the work. A message sent while a turn runs no longer
  waits for its end: it goes to the model that talks to the user. When the
  lead waits for its developers, a stand-in of the lead reads it while the
  team goes on, and answers, passes a precision on to the developers,
  interrupts the delegation so that the lead plans again, or keeps the
  message for after; before a large change it asks the user whether to
  take it now or after. New event `interjected`.
- The reviewer is told what the user added during the work: it judges
  against that too, not against the first plan alone.
- No more limit on the delegations of one turn: a turn that needed a fifth
  one stopped there, its work unfinished. `[chain] max_delegations` is
  gone; a file that still names it is read as before.

## 0.17.0 (2027-01-01)

- The work says where it stands. A `stage` event carries its place: the
  step of the lead's plan (`step`/`steps`), the task of the delegation
  (`task`/`tasks`), and for a reviewer which reading this is, for a
  developer sent back which correction (`round`/`rounds`). The console
  shows "step 2/4 · reading 2/3".
- The lead can say its plan: `delegate` takes `steps`, the delegations it
  foresees for the whole request, and `step`, which one this is. The
  `delegated` event carries them, and the console shows the list with what
  is done and what is being done.
- A second reading begins with the correction. The reviewer is shown what
  the developer changed since the reading before, is told to give its
  verdict at once if a remark was not dealt with, and only then goes over
  the rest, for what the correction may have broken.

## 0.16.1 (2027-01-01)

- The tasks of a delegation are done one after the other, in the order the
  lead gives, unless it sets `parallel`. They used to run at the same time
  as soon as they named different files, while the lead was told they ran
  in order: a task that built, committed and pushed a release ran beside
  the task that wrote the code, and the release held none of it.

## 0.16.0 (2027-01-01)

A delivery went wrong: a reviewer refused good work three times, a test was
deleted to please it, and `main` was rewritten with a forced push. Four
causes, all in Serge Code.

- The reviewer is shown what the work changed, and nothing else. What it is
  compared with now holds the files Git does not know yet: a new file left
  by an earlier delegation of the same turn was shown to the next reviewer
  as that delegation's work once it was committed, and the rest of the
  earlier work was not shown at all. A file Git did not know that a
  developer changes, or deletes, is shown too; it was invisible. The user's
  index is not touched. Files over 4 MB that Git does not know are named
  when they appear or change, not copied.
- The reviewer and the lead are told where the repository stands: the
  branch, the commits made during the work with the files each holds, what
  is not committed, what is not pushed, and whether the history was
  rewritten. A reviewer only reads: it used to refuse a delivery because it
  could not check the commit and the push.
- A verdict separates what must be fixed (`remarks`) from what would only be
  better (`suggestions`). Nobody is sent to work on a suggestion; the lead
  reads them. A verdict that holds only suggestions is an approval. The
  `review` event carries `suggestions`.
- The reviewer judges the step it is given. A lead that does a request in
  several delegations had its first one refused because the rest of the
  request was not done yet.
- A forced push, the removal of a remote branch or tag, and the amendment of
  a commit that is already pushed are put to the user before the command
  runs, whoever asks for it, developers included. Refused, or with nobody to
  ask, the command is not run and the model is told to add a commit instead.
  The developers are told never to rewrite what is pushed to answer a
  remark, and to say so when a remark is wrong.
- An empty answer of a model no longer ends the turn at once: the request is
  sent again, twice at most.

## 0.15.0 (2027-01-01)

- Connectors: Serge Code speaks to MCP servers (Streamable HTTP) and hands
  their tools to the model that talks to the user, the lead or a model
  working alone, as `mcp__<connector>__<tool>`. The other roles are not
  offered them; in plan mode only the tools marked read-only are.
- A server is reached without anything, with a token, or by signing in
  (OAuth 2.1 with registration and PKCE). The browser need not be on the
  host: the address it ends on is handed back with `mcp_finish`. Tokens are
  renewed by themselves, kept in `connectors.json` for the owner only, and
  hidden like the API keys.
- The user is asked before a tool that may change something (`confirm`:
  `writes`, `always`, `never`), and can answer "do not ask again for this
  tool".
- `/mcp` in the console, `serge-code mcp` in a terminal, and the requests
  `mcp_list`, `mcp_add`, `mcp_set`, `mcp_sign_in`, `mcp_finish`,
  `mcp_sign_out`, `mcp_refresh`, `mcp_remove` for every client, remote ones
  included. `[mcp] redirect` is the return address of a sign-in.
- Not done: servers started as a local program (stdio), and the images a
  tool returns.

## 0.14.1 (2027-01-01)

- The lead can remember. It was offered the `remember` tool and refused when
  it called it, because the tool asked for the right to write files, which
  the lead does not have: a rule the user stated to the lead was lost at the
  end of the session. Only a role limited to reading (the reviewer, plan
  mode) is now left without it.

## 0.14.0 (2027-01-01)

- `/test` runs the tests of the project without any model: the commands the
  project lists under `[tests]` in `.serge-code/project.toml`, one after the
  other, with the count of tests as it comes and a `check` for each. It costs
  nothing; the model is told what they showed with the next message. A
  project that lists none has a model find them and write them there.
  Request `test`; a message that is exactly `/test` does the same.
- The count of tests now shows as it comes even when a model pipes its test
  command into `tail`, `head` or `grep`, which they do in spite of being told
  not to: what those filters receive is read on the way. The output the
  model gets and the exit code do not change.

## 0.13.1 (2027-01-01)

- The models are told not to pipe a test or build command into `tail`,
  `head` or `grep`: the pipe held the output back until the end, so the
  count of tests never showed while the command ran.
- A command that only says it ran no test shows no count.

## 0.13.0 (2027-01-01)

- Screenshots: the lead can say, with `pages` and `widths` in a delegation,
  what the work can alter. Only those are photographed again and shown to
  the integrator; the others are kept from the last version, which stays
  whole. An empty list (a document, a script) takes nothing. A command the
  lead runs to check no longer makes a new version at the end of the turn.
- The lead is told to turn mechanical work that comes back (a file rebuilt
  from others) into a script of the project with its skill, written once by
  a developer and run as a command from then on.

## 0.12.1 (2027-01-01)

- `role_list` and `role_set` also give, under `efforts.scale`, every effort
  the model of each role can be asked for: what a screen offers to choose from.

## 0.12.0 (2027-01-01)

- The lead now picks, for each delegation, the efforts of the reviewer and
  of the integrator too, where the user leaves it to it: `effort_mode`
  (`only`, `at_most`, `at_least`, `auto`) holds for `developer`, `reviewer`
  and `integrator`. Replies of `role_list` and `role_set` give `efforts` for
  the three. A reviewer or an integrator set without an effort is `auto`.

## 0.11.0 (2027-01-01)

- The effort of the developer can be meant four ways, since it is the lead
  that picks one for each task: always that effort, at most that effort, at
  least that effort, or freely among those of the model (`auto`, the default
  when none is set). `/model` asks it after the effort; typed,
  `/model developer high --at-most`, `--at-least`, `/model developer auto`.
  Field `effort_mode` of `role_set`; replies give `developer_efforts`.
- A model reached through OpenRouter has the efforts it has at its maker, and
  a model nobody knows the usual ones: the console no longer skips the choice
  of an effort for them.

## 0.10.0 (2027-01-01)

- Notes: a model that works (a developer, the lead, a model alone) has a
  `note` tool to write down what it must not have to find out twice: where
  the things it changes are, what it measured, what failed. When its
  conversation is replaced by a summary, its notes come back word for word,
  and it is told to work from them instead of reading everything again.

## 0.9.1 (2027-01-01)

- A model the catalogue does not know (every model of OpenRouter, those of a
  local server) was taken for a 128,000-token one, so its conversation was
  summarized again and again long before it had to be: a developer on a
  1,000,000-token model lost its place every few minutes. The service now
  asks the provider how much each such model reads, at its start and each
  time the models of a provider are listed.

## 0.9.0 (2027-01-01)

- Watches: a model that depends on something not ready yet (a version to be
  published, an image being built) arms a watch with its new `watch` tool and
  ends its turn. The service wakes the session by itself when a command it
  runs without any model succeeds, or after a delay; no console has to stay
  open, and a restart of the service keeps the watches. A long wait is looked
  at less and less often (`[watch] slow_down`). `/watch` lists them,
  `/watch cancel N` gives one up; requests `watch_list` and `watch_cancel`,
  events `watching`, `woke`, `unwatched`.
- Notifications: the service keeps what happened in every session (a turn
  done or failed, a question asked) and tells the screens that ask, whatever
  session they follow. The console shows it at the top right, and
  `/notifications` lists them; choosing one opens its session. Request
  `notifications`, message `notification`.
- Progress of the tests: while a command runs, the count its test runner
  prints is read (cargo, PHPUnit, pytest, Playwright, Jest, Vitest, Go, TAP)
  and shown on the working line, "42 / 300 · 1 failed". The result of the
  command and of a check keeps the final count and the names of the failed
  tests. Message `progress`, field `tests` of `tool_result` and `check`.
- `/usage` is another name of `/cost`.

## 0.8.0 (2026-12-31)

- New request `attachment`: a file joined to a message is read back from the
  host, whole or, for an image, no larger than a size asked for. A remote
  screen can then show the real picture in the conversation, on any device.

## 0.7.1 (2026-12-31)

- Console: pasting the path of an image (what a file manager or a screenshot
  tool puts in the clipboard: a plain path, a quoted one, a `file://`
  address, several lines) attaches the image instead of leaving its path as
  text. A path with spaces is written `@"a path.png"`, which `@` now reads.

## 0.7.0 (2026-12-31)

- The key of a provider can be replaced without removing the provider: new
  request `provider_key`, `/providers key NAME` in the console and
  `serge-code provider key NAME`. The new key is tried first; one the provider
  refuses is not kept. The models kept and the roles do not change.
- An OpenRouter key is now really tried when it is given (its list of models
  is open to anyone).

## 0.6.5 (2026-12-31)

- OpenRouter refuses a request (402) when the credits left would not pay the
  longest answer the model can give, and says how long an answer they do pay.
  The request is now asked again within that length, instead of the role
  stopping at once: a key with few credits works until they are spent.

## 0.6.4 (2026-12-31)

- Anthropic: the cache of a conversation is kept one hour instead of five
  minutes. A lead that waited for its developers paid its whole conversation
  again at each return (about $2 each time on a 330,000-token conversation).
  Writing to that cache costs twice the input price, and the cost shown
  counts it so.

## 0.6.3 (2026-12-31)

- The cost of a model reached through OpenRouter is known: OpenRouter tells
  what it charged for each request (`usage.cost`), and that figure counts
  instead of a price list. `usage` gains `billed_nanos`, in billionths of a
  dollar, where the provider says what it charged.
- Prices of earlier Claude models still served (Opus 4.8, Opus 5, Fable 5.1,
  Sonnet 5): a lead set on Opus 4.8 showed an unknown cost.

## 0.6.2 (2026-12-31)

- The models are told to keep the list of pages to photograph short: a
  one-page site was photographed at 12 moments and 3 widths, 36 screenshots
  looked at again by the integrator at every pass.

## 0.6.1 (2026-12-31)

- `ollama-cloud` (Ollama online) is proposed before `ollama` (the Ollama of
  the machine) when adding a provider.

## 0.6.0 (2026-12-31)

- The cost shows while a turn runs. New event `spent`, sent after each
  request to a model with its role, model, tokens and cost: the console adds
  them to the cost of its status line as they come, and `/cost` lists what the
  running turn spent so far by role. `turn_ended` still gives the final
  account.

## 0.5.5 (2026-12-31)

- Mistral refuses a request holding more than 100 images, and an agent that
  had looked at that many screenshots stopped there with its work unfinished.
  Only the 90 newest images are sent now; a line of text stands where each
  older one was.

## 0.5.4 (2026-12-31)

- New kind of provider, `ollama-cloud`: Ollama's own servers
  (`https://ollama.com/v1`), paid by the token with a key from
  ollama.com/settings/keys. Its models are listed with what they can do, and
  the catalogue knows their prices (cached input included), context and
  efforts as published on 2026-12-31. `ollama` stays the Ollama installed on
  the machine, without a key.

## 0.5.3 (2026-12-31)

- Screenshots of one screen instead of the whole page: `frame = "screen"`
  in the `[preview]` section, or `frame` given to `set_preview`. For pages
  whose scroll drives an animation (parallax, pinned scenes, a tall scroll
  track made for the effect), which photographed whole are very tall and
  show nothing a visitor sees. Each entry of `pages` is then one moment worth
  seeing, opened in the window of a phone (390×844), a tablet (768×1024) or
  a laptop (1440×900). The models are told when to use it.

## 0.5.2 (2026-12-31)

- Choosing the developer's model or effort (`/model developer …`,
  `role_set`) now replaces the list the lead picks from. Before, the model
  was added in front of the list and the effort was ignored when a list of
  efforts existed: a lead could still hand tasks to a model chosen earlier,
  at another effort, while every screen showed the new choice.

## 0.5.1 (2026-12-31)

- An image with a side over 2000 pixels is no longer sent as it is. A page
  photographed whole is many screens tall: Anthropic refused it beyond 8000
  pixels, which ended the turn and left the session unable to go on, and
  below that providers shrank it until nothing could be read. It is now cut
  into parts, from top to bottom, and the model is told; an image too wide is
  made narrower. A session stopped by such an image works again.
- A request to Anthropic keeps its 90 newest images; older ones are replaced
  by a line that says so.

## 0.5.0 (2026-12-31)

- `/report [N|all] [QUESTION]`, and `report` for remote clients: a reporter,
  a model that took no part in the work, reads the record of the last
  exchange (or the last N, compared, or all) and tells in plain language who
  did what, what the lead asked of each developer word for word, what the
  reviewer and the integrator said, what changed, what each role cost and
  what stands out. It only reads, is the session's main model, costs like a
  turn, and stays out of the conversation. `/copy` takes the last report.
- The journal keeps what a report needs: `delegated` (every brief of the
  lead, with the model and effort that got it, the checks and the criteria),
  `changes` (the files a delegation changed), and `role` on `tool_call`.
  Sessions recorded before take their briefs from the lead's conversation.

## 0.4.0 (2026-12-30)

- Screenshots are versions of a session, no longer before/after pairs: V0
  is the project before the session's first change, V1 its pages after the
  first change, V2 after the next. A change that alters no page adds no
  version. Sets kept by earlier releases become versions.
- They are taken without anything added to the project, by a model working
  alone as well as by a team. Plain HTML pages are found and served by Serge
  Code itself; for a project that must be started, the model says how once
  with its new `set_preview` tool, kept in Serge Code's data. A `[preview]`
  section in `.serge-code/project.toml` still wins.
- The viewer of the site compares any number of versions on any number of
  screens, side by side or two versions under the divider; on a project it
  first lets you choose the session. Opening a version shows it next to the
  one before, on the screens it changed.
- Protocol: the `captures` event and the answer to `capture` carry
  `version`; screenshots are at `/s/<session>/captures/v<n>/<file>`.

## 0.3.2 (2026-12-30)

- The models know the follow-up site: its address as the user reaches it
  (the public one when there is one), how screenshots get there, and that a
  local address is no place to send a user who may be on a phone. They write
  the `[preview]` section of a project that has pages and none.

## 0.3.1 (2026-12-30)

- A question of the model shows its suggested answers in a panel: choose
  with the arrows and Enter, or with a click, or type your own. Menus, lists
  and yes/no buttons answer to clicks too.
- `/providers` adds a provider step by step: its kind, its key (typed
  hidden), the models to keep. `/model` sets a role step by step.
- A remote screen can add and remove providers: the key travels inside the
  encrypted channel. `set_folder` moves a session to another project.
- The protocol document describes changing project and adding a provider
  from a remote client.

## 0.3.0 (2026-12-30)

The two faces of the product, redone after its first real use.

### Console

- A full-screen application: the conversation above, the input line below,
  the state of the session (mode, model, cost, queue) under it. Leaving gives
  the terminal back as it was.
- Typing `/` opens the list of commands with what each one does; a command
  followed by a space proposes what it takes; `@` proposes files and folders
  to attach. A grey line under the input says what the command being typed
  expects.
- Sessions, projects and devices are picked from lists with the arrows.
- `/remove`, `/remote close` and `/remote revoke` ask for confirmation;
  `/remote pair` asks for the name of the device and shows the token, the
  address and the fingerprint as a card.
- Several commands pasted at once run one after the other.
- **Command names are English only** (`/authorize`, `/folders`, `/cost`,
  `/unqueue`, `/providers`, `/models`, `/projects`, `/help`; `--project`).
  What the console says still follows the language of the machine.
- `/copy` puts the last answer in the clipboard. `[console] mouse = false`
  gives the mouse back to the terminal.

### Follow-up site

- A design: dark, one theme, plain CSS and a little plain JavaScript, all
  served by the site itself (no framework, no external font).
- Every page has the list of projects on its side: changing project is one
  click. The home page shows projects with their latest screenshot.
- A viewer for screenshots, for a project (every set of every session,
  worktree sessions included) and for a session: pick the page and the width
  (phone, tablet, desktop), pick the versions, and see them side by side, or
  two of them under a divider that slides with the mouse, a finger or the
  arrow keys.
- A reader for documents: the tree of documents, a table of contents,
  code blocks, tables, previous and next.
- A gallery of mock-ups, each shown at phone, tablet or desktop width.
- Scripts and styles run only with a nonce the site gives each page;
  document pages run no script at all.

## 0.2.0 (2026-12-30)

The first version meant to be reached from another machine. The service and
the remote channel were read by an independent reviewer; what was found is
fixed, and each case is replayed by a test.

### Remote access

- `serge-code remote open --bind IP --port N --address ADDRESS`: where the
  port listens and the address devices are given; remembered, and the port
  moves without dropping connected devices. Status and pairing show the
  address to type on the device.
- A pairing token is checked and spent when the handshake ends: a handshake
  kept waiting cannot use a token that has served, expired or been replaced.
  A full host refuses a pairing without spending the token.
- Devices are read and changed under one lock and recognised by their whole
  key; revoking cuts connections and drops what they had queued.
- One time limit for the whole handshake, a size limit on every message,
  a limit on simultaneous handshakes; browsers are refused.
- A reconnection counts once the device has sent a message that decrypts:
  **clients must send a first request within 20 seconds of the welcome.**
- Closing remote access ends the handshakes under way.

### Service

- API keys are kept out of the environment of commands and out of what tools
  return.
- The conversation is saved at every step; a service that stops lets its
  turns end; a turn that breaks down ends on an error instead of hanging.
- A journal cut in the middle of a line loses that line only; files that
  matter are replaced whole.
- A question nobody will answer is withdrawn (an `answered` event with
  neither `allow` nor `text`); several questions may wait at once.
- Plan mode chosen during a turn stops its writes at once.
- One service per installation, decided by a lock; only the account that
  runs the service may talk to it.
- A link that points nowhere is not a file to create where it points; a
  session only writes in its own worktree; reading a file returns a bounded
  amount.

### Follow-up site

- `serge-code site --bind IP --port N --public-url ADDRESS`.
- Only files really inside the project are served; HTML in documents is
  shown as text; sessions are named without a word of their conversation;
  the site answers at its own address only.

### Console

- Tab completes commands, their options and the skills.
- `/authorize [PATH]`, `/folders`; `/worktree` before the first message;
  `/remote` and `/site` say what can be typed next.
- A write outside the authorized folders is put to the user instead of being
  refused by the model.

## 0.1.0 (2026-12-30)

First version: the permanent service and its console, the team of models,
skills, remote access encrypted from end to end, the follow-up site,
providers, attachments, questions, worktrees, memory, command isolation.
