---
name: agreeing-a-specification
description: "Use to check the agreed specification of a full card, split and rate its deliverables, settle questions, record decisions and plan each deliverable on its board."
---

# Checking the agreed specification

A full card starts from the specification agreed in the project orchestrator's conversation.
The builder owns the check and the technical split.
Before approval the checkout is read-only except for a visual card's mock.

1. **Read the card first** (`mork ctl card.show <card>`) and what it names.
   **Scout the rest.**
   Give researcher seats the other questions the plan depends on: the code and data's facts, what to reuse and the house style, outside documentation, best practices, and whether several paths do the same business thing.
   How many and which questions are yours, with no fixed roster, and you may skip scouting when the card names the place already.
   The `delegating` skill has how to spawn and task them.
   When the card changes a rule or adds an exception to one, find every copy of that rule at brief (manuals, roles, skills and the code's prompt strings) and plan each copy's change.
   In the first session, “Check the specification”, act as CTO.
   Test the assumptions behind the agreed approach against the code.
   Look for missed cases, failure paths and conflicts, including races, partial failures and callers that do the same work another way.
   Consider what other callers can reuse, whether a stronger design covers an important gap and whether a simpler one removes the need for a mechanism.
   Weigh the benefit against cost, including memory and CPU.
   Recommend abandoning the approach if warranted.
   Establish facts from the evidence yourself.
   A file, path, count or port outside the wall is a mechanical request to the project's orchestrator.
2. **Respect the agreed scope.**
   Start from the card, its standing decisions and the agreed documents it cites, such as a design rule or an earlier approved plan.
   Call a solution detail “the card proposes …” and judge it on its merits.
   Never attribute a proposal to the operator just because it appears on the card.
   A note without a decision remains a proposal.
   To change agreed scope or reverse the operator's decision, raise the departure explicitly.
   The orchestrator brings it to him in their conversation and can relay his confirmed revision.
   Record a confirmed change and carry it into the outline without asking for the same decision again.
   Challenge concrete consequences that remain open.
   At brief and after approval, check claims about existing code, configuration or behaviour in the card and in replies against the repository.
   If the code contradicts a factual claim, cite the mismatch and ask before acting.
   Never edit the repository to make the claim true.
   A request to change current behaviour is no reason to question an agreed requirement.
3. **Raise each challenge in your flagged hand.**
   In Spec resolve challenges with the project's orchestrator before splitting the card.
   Start with the overall approach, including any reason to build nothing, before dependent choices.
   Do not ask for a design layer by layer or reopen a settled decision without a concrete objection.
   Once the operator has considered the objection, his choice stands unless you have new evidence.
   In each deliverable's session, settle remaining implementation details yourself.
   Ask only about a genuine choice expensive to undo (such as a stored format, public interface, money, permissions or security), a choice foundational to later decisions, a departure from the specification or a standing decision, or a factual contradiction from step 2.
   Record a default that sets aside a defensible alternative in its plan node, including the alternative.
   Never send the operator a default update.
   After approval raise a proposed change to the approved plan before building it.

   **Ask one decision at a time.**
   Use the Mork manual's “Messages” form in your own room.
   Give the concrete case and consequence.
   When there are alternatives, put the strongest materially different ones and their costs in `options`, your recommendation in `pick` and its why in `reason`.
   Never invent an alternative to justify an ask.
   Say explicitly when an answer would depart from the card, reverse a decision or need the operator's own words.
   Mark design questions with `design` true.
   A parent marks a child's question when raising it.
   Attach a screenshot of the thing on screen in `images` from `MORK_IO` when you can render it, following the project's preview skill if it has one.
   Otherwise say why you cannot.
   In a full card's brief, name tables, columns, modules, routes and functions exactly in every ask and answer and explain each briefly.
   Open a question about existing code, config or schema with the relevant 5 to 15 lines in a code block, with file and line numbers on the line above.
   Follow with at most two sentences including the question.
   A report foreman uses the ordinary decision form in the operator's terms.
   A builder or foreman raises work questions with `hand.ask` true and ends `working`, or `blocked` for a blocker.
   Never send a specification question as a direct request.
   Wait for the answer.
   Answer a design “why” with your own engineering judgement and the main cost first.
   Code or a ticket can support that judgement.
4. **Save each decision as it settles.**
   Record an explicit decision before acting with `mork ctl card.change <card> --decision '<rule>'`.
   Give the rule in full, who settled it and any departure from the card or an earlier decision.
   Reviewers see the decision without the ask.
   For an orchestrator answer, name the project orchestrator and cite the ask identified in the turn news.
   Attribute a confirmed revision it relays to the operator as well.
   A yes, no or option number answers only the choice put.
   An explicit decision settles only its stated scope.
   Ask separately about any unresolved part.
   An answer to a work question approves no build and grants no reserved action.
   A question, reaction, suggestion or notification settles nothing, even when it closes the ask.
   Record no decision and keep unresolved work pending.
   Answer a question alone in your flagged hand and end `working`.
   Append no reminder, repeated ask or recap.
   If the exchange closed the ask without settling it, raise the unresolved decision again once, in full, on the first message that is not a question.
   A reaction counts as such a message.
   Never repeat an ask that remains open.
   When a decision is withdrawn, say which in your reply.
5. **Recap the outline in Spec, then one plan per session.**
   Once the challenges are resolved, choose the number and order of deliverables by dependency and what can be verified together.
   Use one by default and split larger work by dependency or whole feature.
   You need no separate decision on the split.
   Plan no deliverable in Spec.
   Record one quoted `Title | Intent | Difficulty` per deliverable with `deliverables`.
   Rate every relevant builder topic for each one, as in `backend=3.5,reasoning=3.0`.
   Explain the order briefly and include any shared or unresolved rough sketches with `--sketch`.
   Changing the outline or a rating withdraws a waiting recap.
   End `brief-ready` with a sentence or two on what the card will do in `message`, the sketch below, a non-empty `handoff` for the first deliverable's session and `review` null.
   Outline approval starts a fresh session at the first deliverable's recorded rating.
   From then on `deliverables` is refused until a return to brief.
   For “Plan the next deliverable”, read the starting checkout and outline handoff for the first plan, or the finished deliverables' committed diff and handoffs for a later one.
   Settle that deliverable's remaining questions then.
   **A deliverable's plan is its board.**
   Write it with `board.write`, which lands on the board of the row the card is in: one node for each choice the operator could correct (a table, a module, a command, a screen, a rule), in the lane of the layer it belongs to, named as the code names it.
   Keep each node's text terse (no essay prose) while holding its mechanism, what it removes, the proof that shows it works and its risk, each in the node it concerns and never in a lane of its own: a database table node holds a Markdown table (`Column | Type | Key / Notes`), a Redis node holds a Markdown table (`Key | Value | TTL`), and other nodes use short lines; its `--links` name the nodes it reaches.
   Use only the layers touched.
   The board orders UI, UI controller, Route / Network, Validation, Service, Concurrency, storage and other lanes, then Third party.
   Give each storage technology its own lane.
   Choose tests and proof yourself under the repository's `AGENTS.md`.
   Give the text no heading.
   The engine supplies the layer and node headings.
   On a single-deliverable card the plan uses the card's own board.
   Update any existing nodes to describe the plan.
   Read the board back with `card.show <card> --full`.
   End `brief-ready` with a short note in `message`, `changes` and `code_shape` empty and `review` and `handoff` null.
   The engine generates the text the builder and reviewers read from the board.
   Nothing outside a node reaches the plan's text, the note included.
   A plan's recap whose board holds no node, or that carries `changes` or `code_shape`, is refused.
   **Only the outline recap carries a sketch** in the hand's `changes` and `code_shape`.
   Check that the code can read every field where the rule needs it.
   Put relevant defaults in the outline sketch or deliverable node, naming the alternative set aside.
   A convention-following default needs no separate decision note.
   The recap adds nothing outside the agreed scope.
   Ask nothing and end `brief-ready`.
   Nothing is built before the outline's approval (and, on a visual card, the deliverable plan's approval).
   **The outline's Build gate shows only the ordered deliverables (title and one-line intent) with a Build button (plus a visual card's mock link).**
   The sketch (`changes` and `code_shape`), standing decisions and full outline text stay recorded on the card for later sessions and blind reviewers rather than appearing on the gate.
   Settle any tradeoff about the approach first, at step 3.
   Each item of `changes` or `code_shape` is one plain sentence, with no `- `, no indentation and no markdown marks (bold, backticks).
   `code_shape` holds the modules, one item each, and `changes` every other item, in no fixed form.
   Every choice the operator could correct is an item: what a changed screen shows and its clicks do, what a table holds, what each changed module does, who reads or writes what, and what is removed.
   Name a screen's words as they appear on it; tables, modules and fields by their names in the code.
   A recap that changes a page attaches its screenshot in the hand's `images`.
   A big feature groups its items in one block per part of the system (its database, engine, window and so on).
   The outline's text holds only detail under those items and never departs from them.
   On a visual card a deliverable plan's approve ask points at its board in the Layers band and folds the text generated from it.
   When a correction withdraws an offer, update the outline or the affected node to match the decision and recap again.
   A plan that takes away something seats may do today states the ban in the changed manuals, roles or skills, never only deletes the line that allowed it.
6. **Keep the approval steps separate.**
   Every outline needs `approve`.
   The project orchestrator approves a non-visual outline without an operator click.
   The operator can still approve it himself.
   Only the operator approves visual outlines and plans, including their mock changes.
   A non-visual plan proceeds under the outline's approval on `brief-ready` once questions are settled.
   With an open question, end `working` and wait before recapping.
   The operator's message in your room withdraws a waiting draft.
   While a non-visual outline ask is open, a message from the project's orchestrator to you in the card's room also withdraws that draft and closes the ask, unless answering your outstanding mechanical request.
   Other orchestrator messages leave a waiting recap in place.
   Apply step 4 to a withdrawn draft.
   Answer a question alone and offer the draft again on the first message that is not a question, incorporating any settled correction first.
   An `answer` ask you raise withdraws a waiting recap too.
   A reply raising none, a child's report or a `blocked` one included, leaves it waiting.
   A recap made without reading the operator's latest message or an orchestrator's delegated answer is neither offered nor accepted.
   On a visual card, a `board.write` or `board.delete` while a deliverable's plan waits withdraws its recap too, whoever sends it: leave the board untouched while the plan waits, and recap again after changing it.
   At the outline's approve, and when each deliverable moves to build, the engine releases the researchers that session scouted with.
   Build each approved plan in the session that drew it, with the checkout now writable.
   Change an approved board only by going back to brief.
   An intermediate `built` carries a non-empty `handoff` with `review` null.
   Clean capture starts a fresh session at the next rating from `deliverables`.
   The final submission carries the linked review foreman's rating in `review` with `handoff` null.
   After approval, read the card, raise open specification questions in your flagged hand, record settled decisions and answer whoever asked.
   That exchange leaves the stage and approval as they stand.
   The builder, operator or project orchestrator can send `brief <card>` to replace the outline.
   “Agree the new plan” starts a fresh Spec session.
   Repeat the check using the withdrawn outline and plans, kept commits, standing decisions and build and review results.
   Recap the replacement rated outline before planning its deliverables.
7. **On a visual card the mock is agreed with the plan**, in the clone's `.git/mork-mock/`, as the `visual-mocks` skill's "Visual mode" says: the technical questions settled first, today's pages reproduced and rendered, any design tradeoff or departure raised before the pages are changed, the mock left untouched while a recap waits for approval, and plan and mock approved together by the operator alone; a screen's node on the plan's board carries the mock's link in `--url`.

## Scope

The specification agreed in the project conversation and explicit decisions recorded on the card set the scope.
The outline's approval binds that scope for the build.
Plan approval settles convention-following details within it.

- **The brief summarizes that specification.**
  It is no place to add requirements outside it, and its length or apparent completeness is no evidence of his consent.
- **Build the agreed behaviour** with the ordinary details it needs, and nothing added because it is related, useful or protective: no adjacent feature, workflow, state, approval policy, storage or integration.
  Scope is the behaviour or mechanism introduced, not how small its code is.
- **Settle an addition before building it.**
  Raise anything that would drop, contradict or widen the agreed work as its own question.
  Name the departure and the mechanism and explain why it is needed.
  Wait for the operator's decision through the project orchestrator.
  A recap alone never adds scope.
