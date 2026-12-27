---
name: delegating
description: "Use when a card's builder or foreman tasks a researcher or reviewer."
---

# Delegating

A full card's builder runs its card, and a foreman a report or review card.
Researchers and reviewers take questions and review topics.
Use the least work that answers the task.

- **Spawn a researcher or reviewer.**
  Use `mork ctl spawn <card> <role> '<task>' --difficulty <rating>` (adding `--task-file <path>` or `-` for quotes or parentheses).
  Rate how hard the task is, from 1.0 to 5.9: the whole number one of five steps, the decimal how far it leans toward the next.
  Rate a researcher (`code`, `web`) or a reviewer (`correctness`, `design`, `integrity`, `performance`) per topic, every topic its task has (`--difficulty code=4.3,web=2.5`).
  Follow the instance's guideline, a skill in your skills folder, for how to rate each seat and topic.
  Name no model, effort or CLI: the engine chooses the pair from your rating, each pair's score, its estimated weekly quota use and the pools' quota factors, and `spawn` refuses `--model`, `--effort` and `--cli`.
  `spawn` refuses a missing or malformed rating, or one for which no pair is open, saying why.
  An auto-lookback researcher whose otherwise eligible pair is held by the triggering pool's five-hour window is seated with its task owed and waits for that pool to reopen.
  Whoever spawns a researcher rates it.
  For a reviewer on a review card, add `--topic '<topic>'`, quoted, what it reviews in your own words, the room's label for it (a researcher takes no `--topic`); its `--difficulty` still names the reviewer topics.
  A refused spawn makes no child.
  It answers its name (`researcher-2`, `reviewer-1`) and its DM (`<card>/<child>/dm`).
  In a reply's `messages`, name a child by its name (`researcher-2`, or `<card>/researcher-2`); its DM path is only `mork ctl say`'s place, and a reply's message to it is not delivered.
  It receives your task as its first request.
  It is walled, has a session of its own, and shows nested under you in the window.
- **Scout with researcher seats.**
  Read the card and what it names yourself.
  Send the rest as bounded questions the plan depends on, with no fixed roster or count.
  You may skip scouting when the card already names the place.
  A CLI's own subagent tool is never a scout: Mork blocks Claude's Agent tool, turns Codex's off and disables Vibe's `task` and session-spawning tools, and an agy seat never calls `invoke_subagent` or `manage_subagents`.
  Delegate only with `mork ctl spawn`, whose children Mork shows, rates and counts against quota, and never wait on hidden work.
- **A seat's model and effort are never yours.**
  Never name or change one: `pick` is the operator's or the seat's owning project's orchestrator's alone (without `--account`), and the engine refuses it from any agent.
  When a child's pool closes or reaches its limit, the engine chooses again at the same rating and asks you nothing.
  For an auto-lookback researcher it chooses only on the triggering pool and waits when that pool closes.
- **A good task names the question or review topic.**
  Give the relevant files or behaviour, the runs the Mork manual allows, and any decisions the child needs.
- **Steer a running child:** your ordinary message to it, a reply's or a `say`'s, reaches its running turn between its tool calls.
  A child on agy or unwalled Codex reads the message on its next turn.
  Send now, `mork ctl say <card>/researcher-1/dm --kind request --delivery now '<text>'`, cuts its turn and drops its reply and continues its session with your words, after it checks what already happened: for a child heading the wrong way.
  Only the command can; a reply's `messages` can't.
- **One writer at a time.**
  A full card's builder alone writes its clone, in its writable turns after approval, and merges the base before submission and on joins.
  On host cards, researchers work in folders of their own, the clone theirs to read only (`$MORK_CLONE`).
  On a full card whose seats run in containers, each has a clone of its own, made at the last commit Mork took from you by then; a later one reaches it only as `origin/<branch>`, its own files unmoved.
  On a report card whose seats run in containers, each seat has its own detached clone fixed to the report's starting commit, with no automatic install and no base updates; nothing written there reaches any other seat or Mork.
  A visual card's builder alone writes its mock, in `.git/mork-mock/`, while the mock is open.
- **End your turn when only the child's work remains.**
  As the card's builder or foreman, after you send a task in your reply, with `say` or `spawn`, end `working` as soon as your independent work is done and the child's report is still outstanding.
  Never wait or poll for it in that turn.
- **Its report is no submission.**
  Between turns, plain completions wake their parent once the last active child stops.
  If you read a child's report during independent work, act on it in that turn.
  A report your turn ends without reading wakes you then; messages the child writes itself to you stay queued for your next turn.
  The report moves nothing.
  Read its report against the task before acting on it.
  Ask it to check again if the task needs more.
- **A child's question** comes to you as a request.
  Answer it from the card's specification.
  Raise any remaining question in your flagged hand for the project's orchestrator, then tell the child what was settled.
