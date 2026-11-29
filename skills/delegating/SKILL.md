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
  Use `mork ctl spawn <card> researcher '<task>'` for a researcher, or `spawn` with `reviewer` on a review card.
  For a task with quotes or parentheses, its `--task-file <path>` option reads the task from a file in place of `'<task>'`, `-` reading stdin.
  A visual card's `baseline` seat is the foreman's at its baseline step alone, one at a time, spawned and tasked as the `visual-mocks` skill's "Visual mode" says; it uses its configured routing mode, and only the operator picks it later.
  At brief spawn one builder per cut deliverable with `--deliverable` and `--axes`.
  The router chooses its model and effort.
  The operator or an orchestrator may pick them.
  On an auto-started pass, omit model, effort and CLI for a researcher.
  The engine chooses from `picks.pass` at each spawn and refuses when no pair is open and meets the benchmark and tool reliability floors.
  On other cards, omit model, effort and CLI flags when Allowed models shows auto routing.
  The router chooses the pair and `spawn` ignores those flags.
  Use `--axes rust=0.7,sql=0.8` when the task needs its own axes, with the same syntax as `start --axes`.
  Researcher spawns in fixed or shadow mode require both model and effort.
  A reviewer requires `--topic '<topic>'`, quoted, what it reviews in your own words, and a researcher takes none.
  A reviewer may omit model, effort and CLI together to use its configured inside or outside routing mode.
  For an explicit selection in fixed or shadow mode, name both model and effort from your Allowed models section.
  Selections also preserve the seat's wall: an unwalled Claude seat runs Claude models only.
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
- **Pick a child's model or effort.**
  The pick applies from the child's next turn and uses the permissions for its role and review kind.
  A model or effort change on the same CLI resumes the session.
  A CLI change starts a fresh session.
  Seat defaults and foreman permissions are separate: `[seats.researcher]` sets researchers' defaults, and `[seats.reviewer]` has `inside` and `outside` settings for our work and outside work.
  Each setting may choose any CLI, model and effort, without constraining or granting a foreman's selections.
  - For a bounded research question in fixed or shadow mode, choose a model at the highest effort on the researcher's allowed list.
    For a short "where is X" lookup in those modes, choose a model at the lowest effort on that list.
  - **A reviewer** in fixed or shadow mode uses the inside or outside seat's default if spawned without a selection.
    Use the configured default effort unless the following rules call for a stronger selection.
    For any topic that touches money, permissions or migrations, use a stronger allowed model at that effort from the start when available.
    For a topic where a reviewer left a doubt unresolved, use a stronger allowed model at that effort or higher.
    If none is available, use a higher allowed effort on the default model when possible.
  - Going up, for a reviewer alone: when a reviewer's work comes back wrong (wrong logic, a missed case, a lost requirement; never for style or scope), take the next allowed step on its current selection: a higher allowed effort, else a stronger allowed model; with neither left, it stays as it is.
  - Equal fit: the lower effort, then the cheaper model.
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
