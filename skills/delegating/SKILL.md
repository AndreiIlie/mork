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
  Use `mork ctl spawn <card> <role> '<task>' --model <model> --effort <effort>` (adding `--cli <cli>` when a model runs on more than one CLI and `--task-file <path>` or `-` for quotes or parentheses).
  Always choose an open pair (`plentiful`, `normal` or `scarce`) from your **Allowed models** section; `spawn` refuses missing flags, Fable, Astra, `max` or closed pools.
  A visual card's `baseline` seat is the foreman's at its baseline step alone, one at a time, spawned with `--model` and `--effort` from **Allowed models** (`low` to `xhigh` on any catalog pair its wall keeps) as the `visual-mocks` skill's "Visual mode" says.
  At brief, spawn one builder per cut deliverable with `--deliverable '<name>'`, `--model` and `--effort` (`low` to `xhigh` on any catalog pair its wall keeps; `task` is optional challenge context).
  For a researcher, choose from your `[[picks.researcher]]` permissions shown in **Allowed models** (`high` or `xhigh`; an empty list permits none).
  For a reviewer on a review card, add `--topic '<topic>'`, quoted, what it reviews in your own words, and choose from the card's `[[picks.reviewer.inside]]` or `[[picks.reviewer.outside]]` entries shown in **Allowed models** (`high` or `xhigh`; a researcher takes no `--topic`).
  Follow the instance's model guideline, a skill in your skills folder, for what suits each seat and when to fall back on a `scarce` tag.
  Selections also preserve the seat's wall: `agy` requires a walled seat, unwalled `builder`, `researcher` and outside `reviewer` seats take `claude` or `codex`, and unwalled inside `reviewer` seats run `claude` alone.
  `--model` takes the full id or its label's first word; name `--cli` to pick another CLI than the model's own, or when the model has no default CLI.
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
- **Pick a seat's model or effort.**
  Use `mork ctl pick` from **Allowed models** for your builders, baseline seat, researchers, reviewers, or (on a full card) your linked review card's foreman, or when the engine asks you to pick again after a usage limit or pre-launch closed pool.
  The pick applies from the seat's next turn (or resumes a limit-held or closed-pool-held seat immediately when on an open pool) and keeps the permissions for its role and review kind.
  A model or effort change on the same CLI resumes the session.
  A CLI change starts a fresh session.
  Follow the instance's model guideline in your skills folder for what suits each seat and when to step down or switch on a `scarce` tag.
- **A good task names the question or review topic.**
  Give the relevant files or behaviour, the runs the Mork manual allows, and any decisions the child needs.
- **Steer a running child:** your ordinary message to it, a reply's or a `say`'s, reaches its running turn between its tool calls.
  A child on agy or unwalled Codex reads the message on its next turn.
  Send now, `mork ctl say <card>/researcher-1/dm --kind request --delivery now '<text>'`, cuts its turn and drops its reply and continues its session with your words, after it checks what already happened: for a child heading the wrong way.
  Only the command can; a reply's `messages` can't.
- **One writer at a time.**
  Each builder writes the working tree during its own build turn.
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
