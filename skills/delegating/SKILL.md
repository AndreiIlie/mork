---
name: delegating
description: "Use when a foreman tasks a builder, reviewer, researcher or baseline seat."
---

# Delegating

The foreman coordinates the build.
Each builder challenges and implements its deliverable.
Researchers and reviewers take questions and review topics.
Use the least work that answers the task.

- **Spawn a builder, researcher, reviewer or baseline seat.**
  Use `mork ctl spawn <card> <role> '<task>' --difficulty <rating>` (adding `--task-file <path>` or `-` for quotes or parentheses).
  Rate how hard the task is, from 1.0 to 5.9: the whole number one of five steps, the decimal how far it leans toward the next.
  Rate a builder (`ui`, `backend`, `data`, `text`), a researcher (`code`, `web`) or a reviewer (`correctness`, `design`, `integrity`, `performance`) per topic, every topic its task has (`--difficulty backend=4.3,text=2.5`); rate a baseline seat with one number (`--difficulty 3.5`).
  Follow the instance's guideline, a skill in your skills folder, for how to rate each seat and topic.
  Name no model, effort or CLI: the engine chooses the pair from your rating, each pair's score, its price and the pools' quota, and `spawn` refuses `--model`, `--effort` and `--cli`.
  `spawn` refuses a missing or malformed rating, or one for which no pair is open, saying why.
  A visual card's `baseline` seat is the foreman's at its baseline step alone, one at a time, as the `visual-mocks` skill's "Visual mode" says.
  After saving the standalone plan for the current deliverable, spawn its builder with `--deliverable '<name>'` and `--difficulty` (`task` is optional challenge context).
  Whoever spawns a researcher rates it.
  For a reviewer on a review card, add `--topic '<topic>'`, quoted, what it reviews in your own words, the room's label for it (a researcher takes no `--topic`); its `--difficulty` still names the reviewer topics.
  A refused spawn makes no child.
  It answers its name (`builder-1`, `researcher-2`, `reviewer-1`) and its DM (`<card>/<child>/dm`).
  A builder's first request is the recap challenge.
  Other children receive your task as their first request.
  It is walled, has a session of its own, and shows nested under you in the window.
- **Scout with researcher seats.**
  Read the card and what it names yourself.
  Send the rest as bounded questions the plan depends on, with no fixed roster or count.
  You may skip scouting when the card already names the place.
  The CLI's own subagent tool stays as it is and is not a scout.
  Mork refuses a Claude subagent call on Fable: a seat running on Fable names another model on every such call and does not fork.
- **A seat's model and effort are never yours.**
  Never name or change one: `pick` is the operator's alone, and the engine refuses it from any agent or orchestrator.
  When a child's pool closes or reaches its limit, the engine chooses again at the same rating and asks you nothing.
- **A good task names the question or review topic.**
  Give the relevant files or behaviour, the runs the Mork manual allows, and any decisions the child needs.
- **Steer a running child:** your ordinary message to it, a reply's or a `say`'s, reaches its running turn between its tool calls.
  A child on agy or unwalled Codex reads the message on its next turn.
  Send now, `mork ctl say <card>/researcher-1/dm --kind request --delivery now '<text>'`, cuts its turn and drops its reply and continues its session with your words, after it checks what already happened: for a child heading the wrong way.
  Only the command can; a reply's `messages` can't.
- **One writer at a time.**
  Assign a build or returned fix to its approved owner with `plan.assign`.
  Only its assigned builder writes during that work.
  The foreman merges the base before submission and on joins.
  Researchers work in folders of their own, the clone theirs to read only (`$MORK_CLONE`).
  A baseline seat writes the clone's `.git/mork-mock/` alone, and it and the card's mock holder (the foreman once the mock is open) take turns there.
- **End your turn when only the child's work remains.**
  As foreman, after you send a task in your reply, with `say` or `spawn`, end `working` as soon as your independent work is done and the child's report is still outstanding.
  Never wait or poll for it in that turn.
- **Its report is no submission.**
  Between turns, plain completions wake their parent once the last active child stops.
  A builder's report reaches the foreman's next turn after checkout capture.
  If you read another child's report during independent work, act on it in that turn.
  A report your turn ends without reading wakes you then; messages the child writes itself to you stay queued for your next turn.
  The report moves nothing.
  Read its report against the task before acting on it.
  Ask it to check again if the task needs more.
- **A child's question** comes to you as a request.
  Answer it from the card's specification; an open specification question goes in your flagged hand message under the card's delegation level, then tell the child.
