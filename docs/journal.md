# Journal ordering

## Time

The engine reads the clock once for a decision, passing the same `now` to core as
`ctx.now` and to the commit ([runtime/mod.rs: `Engine::apply`, `decide`,
`commit_decided`](../crates/engine/src/runtime/mod.rs)). Every journal row in that
transaction carries this time ([store/mod.rs: `Store::commit`](../crates/engine/src/store/mod.rs)).
The job's `settled_ms` written by the decision uses it too
([agents/ends.rs: `settle`](../crates/core/src/agents/ends.rs)), as does a new
approval's `at_ms` ([lifecycle/brief.rs: `approve`, `offer`](../crates/core/src/lifecycle/brief.rs)).

## Picks, stances and early resets

A `pick` records a manual pick of a seat's pair ([agents/models.rs](../crates/core/src/agents/models.rs)), with its picker (`operator` or `orchestrator:<project>`) in `by` and its Claude pool's name in `account` on a Claude pair; a `pick.switch` row names the new CLI in `to`, its picker in `by` and, for a Claude pool, its `account`.
A `seat.choice` row, on the seat's card, records each engine choice ([agents/choice.rs](../crates/core/src/agents/choice.rs)): the `agent`, `why` (`start`, `pool closed` or `policy refused`), its `ratings` as given, the deciding `topic` (null for a bare rating) with its `given` and `capped` rating, the `demand` at that rating, `candidates` (each open, priced pair's `cli`, `pool`, `model`, `effort`, `elo`, `price`, `factor`, `penalty` and `score`, and a Claude pair's `account`) and the `chosen` pair, with the same `pool` and `account`.
With `price_unit` set to `weekly_quota_points`, candidate `price` is estimated weekly quota points per task before pace and `demand` is Elo per point.
In earlier `seat.choice` rows without `price_unit`, `price` is in subscription dollars per task and `demand` is Elo per dollar.
A candidate's `penalty` is the reviewer same-maker Elo subtracted from its `elo` (`0` when none), so its `score` is `elo - penalty - demand * price * factor`.
An `auth.expired` row records a Claude pool whose sign-in a turn's CLI refused: its name in `account` and its pool ID in `pool` ([agents/pools.rs: `mark_auth_expired`](../crates/core/src/agents/pools.rs)).
It is written once per failed credentials, however many turns fail on them.
Older journals' `route` rows recorded automatic router candidates, hardness, scores and quota fields at selection time.
A `pool.reset` row records the pool ID, the source (`manual` or `feed`), its predicted deadline in epoch milliseconds (`at_ms`, null on Clear), and the sender in `from`. The store keeps the pending entry for each pool and source until its deadline.
A `pool.reset` row with `source: "feed"` records an announced reset read from `codex_resets_url` ([agents/resets.rs: `feed_seen`, `feed_disable`](../crates/core/src/agents/resets.rs)), with the feed's `note` and source `url` beside `at_ms`, and `from` set to `engine`. It is written only when the announced reset changes, or when a start with the feed turned off clears one still ahead; its expiry writes none.

A `stance` row records each set or clear: the pool's key in `pool`, the new `stance` (null once cleared), `until_ms` when it ends at the weekly reset, and the sender in `from`.

A board run's `card.start` records its `run`, `mode` and optional `fixes` with the earlier card and run number.
`card.base` records the run number in `run` and its initial base SHA in `base`. For a full run, report or linked review, `at` is its initial checkout SHA. For an external PR or branch review, `at` is the incoming head SHA.
`card.closed.fault` identifies explicit foreman, builder or review fault, defaulting to `none`.
`suite.result` records the submitted `head`, integrated `commit` and `passed` for a completed candidate suite. One that ran in a container also has its `image`'s ID and its `command`.
`suite.uncounted` records a suite that ran in a container and says nothing of the commit, with the same `head`, `commit`, `image` and `command`: `result` is `untrusted` when it couldn't run or its infrastructure failed, or `void` when the clone wasn't that commit alone before or after it, new files not counted in a verification container.
Older rows may also hold `phases` and `walled_only`, which said which of the retired walled and host runs of Mork's own suite the result covered.
`install.failed` records the submitted `head`, integrated `commit` and the install's `exit` when a candidate's install failed (0 for one in a container that changed what Git doesn't ignore), sending a full card back to its builder or failing a review entry's verification; one that ran in a container also has its `image`'s ID and its `command`, and that run writes no `suite.result` row.
`card.landed.submitted` and `round` identify the proven submission and accepted review round independently. A JSON null records missing evidence. Rows predating both keys can use matching commits and verdicts for attribution.

A turn's `cost` records `ran` when its stream shows model activity and `by` for the choice applied to that job.
A Claude turn's `cost` names its pool too: the pool's name in `account` and its ID in `pool`, which Cards Left matches its pool's spend by.
A reviewer's verdict `reply` records its `job` and bound `round`.
A stale verdict has no bound round.

## Sandboxes

A card started in a project with `[projects.<name>.sandbox]` has these rows ([sandbox.rs](../crates/core/src/sandbox.rs)).
`sandbox.reserved`, in the start's own decision, records the `run`, the `port` kept for the sandbox, and its `cpus` and `memory`.
`sandbox.named` records the `name` Mork chose, before Docker is asked for it.
`sandbox.foreign` says Docker already had someone else's sandbox of that `name`: it is left alone, and a new `sandbox.named` follows.
`sandbox.created` says the sandbox exists; `adopted` is true when an interrupted creation had already made it.
`sandbox.live` follows each check that it is still the same sandbox: at the card's start, at each start of Mork and before each turn of its builder, its closing turn included. `started` is false when it was already up.
Its `relay` is the protocol number of the command relay installed in the sandbox, which every later build must accept while the sandbox lives.
`sandbox.removed` frees its place. `result` is what the removal did: whether Docker still had it (`found`), how many `volumes` went with it, and how many files were kept from it first (`handoff`, 0 when nothing was).
A held removal dropped by the operator has `left_in_docker` there, one marked done has the note in `by_hand`, and a card that ended before its sandbox had a name has `found` false and no `name`.
`turn.lost` says a turn in the sandbox can't be finished, under its card: `job` is the turn's, and `what` says in words what was lost.
It comes only when Docker shows that the sandbox stopped or is gone, no longer knows the turn's Claude, lost the output that held its reply, or when Claude never began a task whose handover was cut off.
Such a turn is never repeated by itself: a red ask waits for `resume`.
`turn.output-lost` says a turn's reply was applied although Docker no longer had some of its earlier output: `job` is the turn's, `agent` its seat.
No row holds the sandbox's key, Docker's ID of it or an ID of the account its Claude is signed in to.
A command relayed from the sandbox leaves the same rows as the builder's own `mork ctl`; the outcomes saved for its retries are state, not rows, and go with the sandbox's record.

## Containers

A card started in a project with `[projects.<name>.container]` has these rows, each naming its container in `name` ([container/](../crates/core/src/container/mod.rs)).
`container.named` comes before Docker is asked for it, with the seat it is for (`agent`), the `run` and the configured `image`. A verification container, a standalone review's or one for a hosted full card's candidate that Mork made on its PR's head, has no seat: its `agent` is `<card>/verify`.
`container.created` says Docker has it, not started yet; `adopted` is true when an interrupted creation had already made it.
`container.live` follows each check that lets its seat use it, before a turn or during one whose container stopped; `started` is true when that check started it.
`container.stopped` says a container in use stopped by itself or with Docker.
`container.parked` says a completed standalone PR review stopped its idle seat container and ended its Mini-Mork while the PR stays open.
`container.failed` records a failed container check or stop with why in `words`, and `gone` true when Docker no longer has the container or has another of that name. For a live seat or verification container it holds the seat or run; for a failed stop or an externally removed stopped container of a completed standalone PR review, Mork retires the container without a hold.
`container.away` says a running turn can't be followed, with why in `words`: once each time, after Docker brought nothing of it for 30 seconds or more. The turn stays unsettled.
`container.cloned` says a report or full card's seat (`agent`) has its clone, made at commit `at` with `given` false (a report seat's starting commit is fixed), or for a full card's seat with `given` true that the builder's newer commit `at` came into it. For a review seat `round` is the round it was made for, and a later round adds a row only when that seat's clone is made for it. A verification container has one row, `at` its candidate's commit.
`checks.result` says how a card's checks ended in a full card's builder's container or in a verification container, on commit `head`, with the `image`'s ID and the `command` that ran: `result` is `passed`, `findings` with their number in `findings`, `failed` for a plain command that exited with a failure, `untrusted`, or `void` when the clone wasn't that commit alone before or after them, new files not counted in a verification container.
`checkout.opened` says the builder's checkout was read as Mork left it, at commit `at`, so that the request to build follows.
`login.held` holds a seat (`agent`) whose login couldn't be renewed before its turn, that waited 10 minutes for a turn on the host to renew Codex's, whose Codex has no ChatGPT sign-in, or whose agy login can't be used or may be of another account than the turn it goes on with, with why in `reason`.
`login.replaced` says that `cli`, for Claude its pool `account`, was signed in to another account during turns of `agents`, which finish on the account they started with. `confirmed` is false when Mork can't tell whether agy's new login is of another account.
`turn.expired` says that the access of `agent`'s agy ended before its turn had a reply: `job` is that turn, and `held` whether the seat waits for `resume` instead of going on in the same conversation by itself.
`turn.lost` names a turn in a container that can't be finished, as for a sandbox.
`container.removed` ends its record. `result` says whether Docker still had it (`found`), or `left_in_docker` or `by_hand` as for a sandbox. For a full card's builder, `handoff` names the folder of the records that has what its clone still held (`dir`), with its `files` and what was `skipped`.
A command sent from the container leaves the same rows as its seat's own `mork ctl`; the outcomes saved for its retries are state, not rows, and go with the container's record.

## Project passes

A pass’s `card.start` row carries its `trigger`.
A scheduled start includes the `threshold` met.
An auto start records the unlocking quota reading's `pool` and `spare`.
Pulse and Dream record the activity `score` parts and `total`, and the effective target in `bar`.
Deep sweep records completed `pulses` since its latest reset and the `target` of six.
`lookback.done` records the completed pass's `cursor`.
`lookback.dismissed` records the `project` and `read` when an engine-started Deep sweep ends early and consumes its unlock.
A Dream foreman's `memory.write` and `memory.delete` rows carry the contents before and after the edit.
Its `notes.deleted` row keeps the deleted lessons’ text keyed by note ID.

## Rows and order

The journal is the `events` table. Its `seq` records insertion order; read it in
that order, rather than sorting by time or assuming causal order
([store/schema.rs:17](../crates/engine/src/store/schema.rs#L17),
[store/journal.rs: `Store::journal_rows`](../crates/engine/src/store/journal.rs)).
The rows of a decision are exactly its final `Decision::journal` vector, inserted
in order alongside its record changes in one transaction
([store/mod.rs: `Store::commit`](../crates/engine/src/store/mod.rs)).

Within a call to [`Poster::finish`](../crates/core/src/post.rs), rows are appended
to the decision in this order: `message` rows in posting order, `ask` rows in ask-ID
order, `card.stage` rows in card-ID order, then the Poster's collected journal rows
in the order their handlers wrote them. A `card.stage` row is added when the card
was absent from the input state or its stage or pause flag changed (same function).
It carries the run number at that transition.

This is not a universal prefix for a decision. Direct calls to
[`Decision::journal`](../crates/core/src/decide.rs) append where the caller places
them: [`material`](../crates/core/src/maintenance/material.rs) writes `material`
before calling `Poster::finish`, and
[`switch_line`](../crates/core/src/agents/models.rs) writes `pick.switch` after it.
Some handlers build a decision without a Poster at all:
[`running`](../crates/core/src/agents/turns.rs) writes `job.running`, while
[`engine_says`](../crates/core/src/messages.rs) stores a message but journals
`engine.says`, without a `message` row.

After `route`, [`decide`](../crates/core/src/decide.rs) calls
[`streams::record`](../crates/core/src/messages/streams.rs), then
[`delegate::give_opened`](../crates/core/src/messages/delegate.rs), then
[`delegate::request_opened`](../crates/core/src/messages/delegate.rs). The first
appends orchestrator-stream records without journal rows. The second automatically
gives each newly opened `answer` ask, non-visual `approve-brief` ask and flagged
(stalemate or not-converging) `triage` ask on a self-sustained card: it drops `Intent::Notify`, sets `notice: false` and `given: true`,
appends a `given` stream record and journals `give`. The third appends a request
message and its stream record for each actionable engine ask newly opened on a
self-sustained card, and journals each as a `message` row after the route's rows,
without marking it given or journaling `give`; a command closes it as before.
The `delegate` row keeps `card`, `delegated` and `self_sustained`.

When a bundle requests a new take, its `action` row precedes the bundle's
`job.settled`: [`job_ended`](../crates/core/src/decide/jobs.rs) calls
[`bundle_ended`](../crates/core/src/lifecycle/gates.rs), which requests the action
through [`Poster::act_as`](../crates/core/src/post/actions.rs); `job_ended` then
collects `job.settled`. Any `card.stage` emitted by that same `Poster::finish`
precedes both.

## Reading a card's history

On a PR, `review.answered` and a `review.resolved` row with `dropped: true` name the
reviewer's reply action. They record its accepted request; `action.done` records
its posting. Words rejected before the request is recorded emit neither row. On our
card's branch review, or for a PR finding whose comment was never posted,
`review.resolved` with `dropped: true` records `by` and `words` directly, with no
outward action
([reviews/responses.rs](../crates/core/src/reviews/responses.rs)).

A submission that would start the checks requests a fresh take, even when an
earlier bundle recorded the same head. `built` requires a clean tree and a
committed change, leaving an unchanged head already at review or beyond in place.
If the fresh take's branch point differs from the mirror's base tip, a full card
imports the tip and asks its builder for a join before the checks. The joined head
returns with `built` and is taken afresh
([lifecycle/gates.rs: `bundle_ended`, `built`, `taken`](../crates/core/src/lifecycle/gates.rs)).

The card stores only its latest approval, replaced when the brief is agreed
again ([lifecycle/brief.rs: `approved`](../crates/core/src/lifecycle/brief.rs)).
A full card's outline, recapped in Spec, is approved before any plan: `outline.approved`
holds that recap as `brief` with its `by` and `via`, sets the card's approval and starts
the fresh session that plans the first deliverable, the card still at brief
([lifecycle/handoff.rs: `outlined`](../crates/core/src/lifecycle/handoff.rs)).
A return to brief clears that approval, so the replacement outline records its own row.
A plan's `brief.approved` row's `brief` is the deliverable's recap text (its sketch heading its message); historical rows approved from a board keep the text generated from it.
Outlines and visual plans raise `approve-brief`. On a self-sustained non-visual card,
`delegate::give_opened` gives the outline ask automatically so its project's orchestrator
or the operator can send `approve`. Setting a card to self-sustained while a non-visual
outline or seat question waits gives the open ungiven ask (journaling `give`).
An ask already given gets no second `given` stream line.
A non-visual deliverable records `brief.approved` under the outline's approval once
the builder recaps its plan with its questions settled.
The row inherits `by` and `via` from the card's standing approval.
A visual plan's row records the operator's own `approve`
([lifecycle/brief.rs: `offer`](../crates/core/src/lifecycle/brief.rs),
[messages/streams.rs: `give`](../crates/core/src/messages/streams.rs),
[decide/buzz.rs: `approve_buzz`](../crates/core/src/decide/buzz.rs)).
Orchestrator approvals are announced as `orchestrator:<project>, on the operator's
delegation,`. Completed cards' older rows recording planner or foreman approvals
remain readable in the journal.

Older builds' `brief.planner-joined` rows recorded the startup transfer of a live
brief to its planner. Earlier agreements remain in `brief.approved` and older builds'
`brief.clear`, read against `card.agreeing` and `mock.opened` rather than inferred
from today's approval ([lifecycle/brief.rs: `approved`](../crates/core/src/lifecycle/brief.rs)).
A visual recap from a builder turn launched before visual mode was turned on is not
offered: `brief.withheld` with `visual: true`
([lifecycle/visual.rs: `recap_withheld`](../crates/core/src/lifecycle/visual.rs)).
Mocks are gone, and older builds' rows of them stay as they were. A visual card's mock
opened at brief with `mock.opened`, `brief: true` and its `port`, or at a baseline step
with `baseline: true`, which the builder's `built` ended with `mock.baseline-ended`;
withheld recaps then carried `brief.withheld` with `baseline: true`. A plan's approval
emitted `mock.ended` with step `approved` after `brief.approved`, and visual mode turned
off emitted it with step `skipped`. Before that, a plan's approval opened the mock, with
`mock.opened` before `brief.approved`, and the mock's own approve emitted `mock.ended`.
The operator's reopen emitted `mock.reopened`, then `mock.ended` and `mock.continued`;
`mock.restored` recorded an earlier run's mock put into a new clone, and
`mock.port_changed` its host's move to another port.
Older builds' plat cards' rows stay as they were: `work.owed` with purpose `plat-check`, `plat-approve`,
`plat-verify`, `plat-amend` or `plat-apply`, `plat.approved`, `plat.amended`, `plat.applied` and `plat-mismatch` asks.

The strip reads `brief.planned` as a recap's plan time starting, not the
deliverable task lists' `plan` rows. It stays under plan through corrections and the
older builds' one challenge, until `outline.approved` or `brief.approved`. Older waiting plans start at their
`approve-brief` ask's opening, so withdrawing the offer keeps the strip under plan.
In older builds' journals `mock.opened` and `mock.ended` delimit mock, but a `mock.opened` with
`brief: true`, or an older one with `baseline: true`, whose mock is made at brief,
marks nothing;
`mock.deferred` rows, which closed a mock at brief, end it as `mock.ended` does.
Checks' stage time counts under review, without changing the engine's checks order
([views/timeline.rs: `points`, `totals`](../crates/core/src/views/timeline.rs)).

Older journals retain the retired builder challenge's `challenge.asked` and `challenge.answered` rows, their
`required` rows, and a builder child's `child.spawned` with its `deliverable` (older builds' rows retain `axes`).
A full card's one builder finishing a deliverable another follows records `deliverable.completed` with the
deliverable, its captured head, the commit its work started from, and the finished session's `cli`, `model`,
`effort` and `difficulty` before the next one is rated
([lifecycle/handoff.rs: `rollover`](../crates/core/src/lifecycle/handoff.rs)).
The last deliverable records it too, at its first submission, a later fix keeping that first head and pick
([lifecycle/gates.rs: `finish_deliverable`](../crates/core/src/lifecycle/gates.rs)).
The Card Room reads these rows and `child.spawned` for its deliverable rows: an `outline.approved` ends Spec and
starts the Build its first deliverable is planned in, the `card.stage` brief journaled with
a `deliverable.completed` stays in Build, a `card.rebriefed` starts a new Spec, and each Spec's and deliverable's
seats are those spawned in its window ([views/deliverables.rs](../crates/core/src/views/deliverables.rs)); older
rows without the pick show none.
A change of a card's attachments records `card.attached` with its `project`, the new `version`, who made it, the first top-level
names it attached or detached, how many more there were, and the whole set's `files` and `bytes`
([attachments.rs: `kept`](../crates/core/src/attachments.rs)).
A seat limited to its project never reads another's, left under an id its card uses again
([views/journal.rs: `reaches_event`](../crates/core/src/views/journal.rs)).
A `cost` row marks whether its turn held the checkout for writing.
The retired journal writer recovery no longer selects review vendors. A review is inside or outside by
whether it reviews our card ([reviews/gate.rs: `kind`](../crates/core/src/reviews/gate.rs)), and its seats'
walls come from configuration.

When `taken` accepts a moved head on a live card, the gates' results are reset to
defaults while `clean` and `built_pending` are preserved. Current gates therefore
do not retain the earlier head's results
([lifecycle/gates.rs: `taken`](../crates/core/src/lifecycle/gates.rs)).

A job settled `applied` is no accepted reply. A first refused reply settles
`applied` too, owing a correction: its `job.settled` row's `how.outcome` is
`applied`, beside a `reply.refused` row that carries no card. A closing turn's
first refused reply stores the same settlement on its job but emits only
`reply.refused`, with no `job.settled` row. Find a refused reply by its agent and
time, not by card
([agents/ends.rs: `ended`, `apply_reply`](../crates/core/src/agents/ends.rs),
[agents/closing.rs: `ended`](../crates/core/src/agents/closing.rs),
[types/state.rs: `Settlement`](../crates/types/src/state.rs)).

In older journals, a builder's `launch` row names its deliverable, its agent, whether it spawned
the builder and whether a compaction is owed. That compaction's `job.intent` and
`job.settled` rows carry `compaction: true`: no reply is read from it, so its
`applied` says only that the session was compacted, and any other end but a usage
limit posts one update to the foreman instead of an ask, as does a `stop` of the
builder or its card during that limit's wait, unless a `brief` dropped its launch
meanwhile. Its `cost` row's `delta` and `tokens` are its own usage: Claude's
result's, or, as its thread's totals leave it out, the sum of the `token_usage_record`
lines Codex's saved thread holds for the compaction's turn, each response once; with
none read, `unknown` is true and no `tokens` are given. `total` stays the session's.

## Memory edits

`memory.write` and `memory.delete` record the memory, file name, writer (`by`) and the `before` and `after` values at application time.
Each value contains the description and text. A creation has `before: null`, and a deletion has `after: null`.
A closing seat's rows belong to its own card even when the reviewed card holds its edit.
At staging, `memory.staged` records only the seat and operation. When the holding card ends, an applied edit produces the ordinary write or delete row.
A `memory.skipped` row keeps the proposed `after`, file name, memory, seat and reason when an intervening edit takes precedence or the target of a deletion is already gone.

## Quality figures

A turn's `cost` row carries its job and, when the CLI stream was read, `tools` with total calls, failed calls and failed counts by tool name in `by`.
A measured turn with no calls records zero. Older or unread streams have no tool counts.

An accepted `built`, a submission or a rollover, records `build.requested` with the builder's job. Taking its clean head through the build gates records `build.submitted` with that head.
The linked review's `review.asked` records the submitted head alongside its integration commit and the first round's measured `lines` and `files`.
A reviewer's `child.spawned` records the topic. The `named` list on an accepted `review.verdict` identifies each kept finding by number, origin round and raiser.
In a container card's review `review.collected` comes before it, when the verdict of a seat, `by`, brought findings out of its clone in round `n`: `new` lists the numbers they were given, `revised` those with another version.
A stalemate on a delegated or self-sustained card records `review.stalemate` on the subject with the review card, round and repeated finding numbers.
A round held as the 6th or later failed one in a row under the current plan, and no stalemate, records `review.not_converging` on the subject with the review card, round and `failed`, the count of failed rounds in a row.
