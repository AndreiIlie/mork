---
name: agreeing-a-specification
description: "Use when agreeing a full card’s shared outline or settling the current deliverable’s questions and plan. The method, delegation levels, and how a decision is saved on the card."
---

# Agreeing a specification

The card's builder settles a full card's specification at brief and after approval.
Before approval, edits are confined to a visual card's mock.

1. **Read the card first** (`mork ctl card.show <card>`) and what it names.
   **Scout the rest.**
   Give researcher seats the other questions the plan depends on: the code and data's facts, what to reuse and the house style, outside documentation, best practices, and whether several paths do the same business thing.
   How many and which questions are yours, with no fixed roster, and you may skip scouting when the card names the place already.
   The `delegating` skill has how to spawn and task them.
   When the card changes a rule or adds an exception to one, find every copy of that rule at brief (manuals, roles, skills and the code's prompt strings) and plan each copy's change.
   On a delegated or self-sustained card, treat the proposed solution as draft zero.
   Identify the underlying problem and use your judgment and the scouts' evidence to question the premise.
   Could a stronger design handle a case the proposed solution misses, even if it costs more to build?
   Could a simpler design remove the need for the proposed mechanism?
   Could other callers use the same solution?
   Consider a moonshot when it offers a concrete advantage.
   A proposal needs no cited source: the operator filters the weak ones.
   With delegation off, the same questioning goes into your judgement of what the card proposes for a layer and your review of the operator's attempt at it (step 3), never into a design of yours ahead of his.
   Establish what the evidence establishes; never ask the operator for it.
   Judge code questions by these three tests: 1. Modules built so that others sit on top of them: reusable, scalable.
   2. The simple approach (the hardest of the three to judge).
   3. A tiny feature that costs a lot of RAM or CPU is a candidate to drop.
   The bar chooses between solutions and adds no scope: the top rule still bounds what is built.
2. **Build on the card's words.**
   Only the card's problem, what is wrong and what he wants, is the operator's words, whoever typed them; it and his explicit decisions, plus decisions settled on his delegation by the project's orchestrator answering given asks, are authoritative.
   Build on them and challenge an earlier decision by raising a question in your flagged hand message (never deciding a change alone).
   A solution detail in the card's title or description is the card's proposal, whoever typed it: judge it on its merit, and write "the card proposes X", never "you asked for X".
   That moves no authority: a departure from anything the card says, a solution detail included, is still an ask you never decide alone, on a self-sustained card named as a departure and left to the operator.
   In Spec the initial card is a starting point for the scope.
   A scope change the operator states explicitly there, widening, narrowing or replacing the card's words, is his decision and no departure of yours: record it with `--decision`, naming its departure from the initial card, and carry it into the outline's deliverables.
   Never ask again just because it goes beyond the card's original wording, and never send him to another card or to the orchestrator to widen it.
   Challenge its concrete consequences and raise each choice it leaves open, one at a time, as step 3 says.
   An agreed document the card cites (a written design rule such as Mork's `web/DESIGN.md`, an earlier card's approved plan or decisions) is settled like the card's words: build on it and ask only about a departure from it.
   A note that is not a decision stays a proposal.
   Check factual claims about existing code or behavior in a card description, operator reply, or delegated orchestrator reply against the repository before acting on them, at brief or after approval.
   When the repository refutes a claim, cite the mismatch and raise a specification ask in your flagged hand message instead of acting on the false premise or editing the repository to make the claim true (naming the departure from the card's words or standing decision on a self-sustained card).
   Keep this narrow to repo-refuted facts about existing code or behavior so settled design choices and desired behavior do not trigger extra asks.
3. **At brief, raise a specification ask only for a real tradeoff, a departure, or a repo-refuted factual claim.**
   At every level, ask when you propose to widen, drop or contradict the card's words or a standing decision, or when the repository refutes a factual claim about existing code or behavior as step 2 says.
   With delegation off, ask too when two defensible options have materially different consequences.
   Judge there how material a choice is by how hard it is to undo: a choice between defensible options that is hard to undo (persisted data or its format, a public interface, money, permissions or security) is always an ask, and one an ordinary later change could undo inside the code is a default stated in the recap, naming the alternative set aside.
   At a delegated or self-sustained brief you lead the design: a genuine choice between defensible options is an ask only when it is expensive to undo (persisted data or its format, a public interface, money, permissions or security), foundational to later decisions, or something the operator could reasonably be expected to explain and defend professionally.
   A real choice of storage or schema, or what users see on conflicting edits, is his to defend; an internal mechanism, such as how browser tabs coordinate, usually is not.
   Settle every other implementation detail yourself.
   Use your flagged hand in your own room at every delegation level.
   When an in-scope detail follows established practice, state the default in the recap.
   For example, extending an existing check to more targets carries its warning policy into the plan.
   Never invent a second option to justify an ask.
   **At a delegated or self-sustained brief, tell the operator each relevant default the moment you settle it,** with `mork ctl say <card> --to operator --kind update '<text>'`: one or two sentences giving the choice, its why and the alternative set aside.
   A relevant default sets aside a defensible alternative or a behaviour he might expect; what a standard, a repository convention or plain plumbing fixes is not told.
   The update is posted in your card's room, wakes nobody, raises no ask and settles nothing: never word it as options, never end a turn for it alone, and record no decision note for it.
   It is the one message that reaches the operator without a raised hand: the engine accepts it only from a full card's builder in its own card's room while the card is at brief and delegated or self-sustained, and refuses it with delegation off, after the brief and from every other seat.
   Still record each default told in the outline's sketch or in the plan node it concerns, as step 5 says, so the Build gate's approval covers it and blind reviewers read it.
   - **Off:** asks stay the operator's; hold the whole conversation below with him (the sparring, shapes and pushback).
     At brief, each deliverable's and a return to brief included, a full card's builder spars the design with him before any recap: he designs each layer first and you review it.
     In Spec, after scouting, take the layers the card touches bottom-up, one flagged hand per layer that holds a real fork, at the card's level: what each holds and how they connect, leaving exact names and proof to the deliverables.
     In a deliverable's session take the layers that deliverable touches the same way, in exact names.
     Choose them from the suggested list: UI (the visual part alone), UI controller (frontend calculations and work that are not visual), Route / Network, Validation, Service, Concurrency, one lane per storage technology (such as MySQL, Redis, DuckDB, Local disk / object storage), and Third party.
     Never mix two storage technologies on the same lane, and add another lane when the operator asks for one; sparring stays bottom-up while the board stores and shows layers in that top-down order, placing concrete storage lanes and any other lane between Concurrency and Third party in write order.
     In Spec, one step follows the layers, sparred the same way with a flagged hand: the deliverable split.
     In a deliverable's session, do not spar test verification and never ask the operator what tests to write: tests and proof belong to the builder under the repository's `AGENTS.md`, written directly into each node's plan text.
     Spar production validation after the layers, the same way with a flagged hand, only when the deliverable introduces a production outcome check, rollout verification, or monitoring surface; skip it otherwise.
     Draw each layer on the card's board with `board.write` as it settles, its nodes what the layer holds and their arrows what each one reaches; the operator reads it as the Layers band in the card's room.
     In a deliverable's session those nodes are its plan, as step 5 says: write each node's proof directly into its plan text under the repository's `AGENTS.md`.
     Skip a layer the card does not touch; a card small enough for one deliverable has no split to spar; a card that touches no layer, or none that holds a fork, goes to its recap (with the mock on a visual card) once any ask the threshold above calls for is settled.
     A touched layer with no real fork, one fixed by a standard, a repository convention or plain plumbing, gets no ask: write it on the board as one node of one line naming what fixes it, and raise your hand at the next layer that holds a fork.
     In a deliverable's session that node stays terse and also carries its proof, because the node is the plan.
     A no-fork layer records no decision note, because a decision needs an answer to an ask: its board line is its record, the recap repeats it, and the outline's or the plan's approval covers it.
     The threshold above governs every other ask.
     Open a layer's ask with the existing code, config or schema lines its question is about, in a code block of 5 to 15 lines with the file and line numbers on the line above it, then at most 2 sentences, one of them the open question asking for his design of that layer.
     Every other ask you put to him at brief whose question is about existing code, config or schema opens the same way and keeps the decision form, its options, pick and reason in their own fields.
     An ask about nothing that exists yet keeps its form in plain sentences, a UI layer still opens with its screenshots, and an ask after approval and an answer to a question of his are unchanged.
     Give no design, recommendation or leaning of yours before his attempt, beyond your judgement of what the card proposes.
     Every layer ask leaves `options` empty, `pick` 0 and `reason` empty.
     The layer ask is the one exception to the decision-ask form: its open question holds over the operator's output style's rule of a question answerable with yes, no or numbered options, while that style still governs how its sentences are written, and every other ask keeps the decision form.
     What the card proposes for a layer is the card's proposal, never his attempt at it (step 2): open that layer with the lines, your judgement of the proposal on its merit and the question.
     Review his attempt adversarially: races, locking, query paths, partial failures, a simpler design, canonical terms.
     State each fault as the concrete case that breaks it, with no flattery and no objection you do not hold; an attempt that stands is said to stand in one line.
     When he answers `propose`, draft that layer yourself and put the draft to him for correction.
     A default the text above puts in the recap is settled in its layer instead, or stated in its board line when the layer holds no fork.
     Record each sparred layer as a decision when it settles.
     An objection he has heard and overruled is settled his way and returns only with new evidence.
     End `brief-ready` only after every touched layer that holds a fork is settled and every other touched layer is on the board: the recap repeats the settled layers and the no-fork layers' lines and adds nothing.
     Spar a layer's design already settled on the card again only where the plan changes it, in a deliverable's session or after a return to brief.
     On a visual card, spar the layers below the screens first, reproduce today's pages in the mock, open the UI layer with their screenshots, and change the mock only from his attempt or his `propose`.
     In every ask and answer at brief, name tables, columns, modules, routes and functions by their exact names in the code, each with a few plain words on what it is, never a paraphrase in place of the name.
     After approval, and for a report foreman, an ask with delegation off keeps the ordinary decision form.
   - **Delegated (the first level):** asks stay the operator's as with delegation off, with their desktop notices: the engine gives none to the orchestrator.
     There is no sparring: you lead the design, asking by this level's threshold above and telling each relevant default as you settle it.
     After scouting and step 1's questioning, raise one standalone decision ask at a time, or go straight to the recap when nothing meets the threshold above.
     Never open with a survey of the code the card touches or a list of the forks to come.
     Open an ask whose question is about existing code, config or schema with those lines in a code block, as with delegation off: the lines of the one question asked are no survey.
     Use the exact names in every ask and answer at brief, as with delegation off.
   - **Self-sustained (the second level):** a full card's builder works as on a delegated card, with the same threshold, default updates, draft-zero questioning, exact names and code-line openings.
     The engine gives each `answer` ask and each non-visual `approve-brief` ask to the card's project's orchestrator automatically, with no desktop notice, and the orchestrator answers in the operator's place.
     State plainly in the ask's text when the answer would depart from the card's words, reverse an earlier decision of the operator's, or need his own words: the orchestrator leaves that ask open for the operator and brings it to him instead of answering it.
     No level lets the orchestrator answer such an ask.
   **Draft the questions privately and settle genuine forks one at a time.**
   If consolidating paths that do the same business thing raises a fork, settle it first.
   Settle the overall approach, including any good reason to build nothing, before asking about details that depend on it.
   **An ask about something on a screen carries its screenshot.**
   When the project has a preview skill of its own among your skills, follow it for the page's address and screenshot, saved in your seat's `io/` (`MORK_IO`).
   Render a Mork web page like any other page.
   **The conversation is open.**
   The same threshold applies to the code's shape (a table, a module, who reads or writes what, what is removed).
   For a genuine choice, propose shapes as numbered options with your pick.
   A shape proposal names tables and modules by their names in the code.
   At every level a full card's builder's every ask and answer at brief uses the exact names, as the levels say; a report card's foreman on a self-sustained card keeps every other ask in the operator's terms.
   Deciding from the evidence instead of asking, one decision per ask, and the ask's form all stay.
   **Challenge a proposal when there is a real tradeoff.**
   At a delegated or self-sustained brief the challenge is an ask only when it would depart from the card's words or a standing decision, or when the choice meets that level's threshold above: weigh any other alternative yourself, settle it, and tell the operator the default.
   Once the plan is approved the challenge is an ask again at every level: send no default update, which the engine refuses then.
   Put the proposed approach and its strongest genuine alternative in your hand's `options`.
   Say what each buys and costs, drawing on industry practice where it applies.
   Recommend one with your `pick` and `reason`.
   Record what the answer settles.
   If the card's proposal clearly wins, proceed with it and give the reason in one line before the next question or at the start of the recap.
   A question of his is a probe, answered and never pushed back on, and a reaction of his is no proposal to challenge either; his 1, 2, yes or no to an ask answers it and is no new proposal.
   **Ask one decision at a time,** in your own room, in your flagged hand message, and end `working`.
   Every ask, at any level, follows the Mork manual's form ("Messages"), its question naming the behaviour; a layer ask takes the open form the Off level gives it.
   An ask's first sentence never repeats its headline.
   For a consequential tradeoff, include the strongest materially different option and its cost.
   A design question (where a window lives, what a button does, anything that changes gameplay or existing visuals) gets `design` true in that hand, tagging it "design"; leave every other unmarked; a child's question is its parent's to mark.
   **A message of his that asks something or only reacts is answered** in your flagged hand message, ending `working`, following the probe rule in the Mork manual's "When things go wrong": never recorded as a decision, never folded into a recap, and the decision it left open is put to him again when step 4 says.
   At brief, at every level, answer a why about a design, or why not another, with your own engineering opinion first: whether it is right, what you would do and its main cost.
   Existing code or a past ticket supports that opinion and never stands in for it.
   Only what is still open; flag a real gap; propose an addition as its own question, never build it unasked.
   Once you raise the hand, end your turn and wait for the answer.
   **An earlier decision stays open to challenge:** your first challenge of it may propose a better approach from your knowledge and judgment, not only one the evidence proves wrong; raise it like any other item.
   At every level, the operator's idea or an earlier decision of his changes only by his explicit choice: once he has heard and answered an objection, a pushback included, his choice governs, and you raise it again only with new evidence.
4. **Save each decision as it settles.**
   Never record a specification decision of your own without an answer to an ask.
   Of his messages, only three settle a decision, at brief and after approval: his explicit yes to your ask (yes, agreed or next), the number of one of its options, or a decision he states himself.
   His no answers the ask too.
   A reaction or a question of his settles nothing.
   A reaction is a message that neither answers the open ask nor states a decision: surprise, a complaint, his restatement of what he understood.
   After either, record no decision and cut no deliverables.
   While his message is only a question, answer that alone in your flagged hand message and end `working`: append nothing, no still-open line and no repeated ask, and send no recap.
   Keep the hand raised on that answer: sent with the hand down it leaves the card stalled, and the stalled-card nudge wakes you to ask the same question again.
   On his first message that is not a question, put the decision that message still leaves open to him again once, written in full as its own ask, because his messages closed your earlier one.
   A reaction is such a message: do what it tells you, and the reply that handles it carries that ask.
   A yes settles only the decision you asked about, and a decision he states himself settles what his explicit words cover, a scope change in Spec included: a part of the ask he says he did not understand stays open and is asked, and anything you infer or add beyond his words is its own ask.
   The decision states plainly in full the rule settled, never just an answer: reviewers see the decision, never your ask, so a bare "yes" tells them nothing.
   When a decision is withdrawn, say in your reply which.
5. **Agree the outline in Spec, then recap one deliverable per session.**
   In Spec, the card's first session or a fresh one after a return to brief, settle ordered titles and intents and any unresolved or card-wide rough sketches, and plan no deliverable.
   Record them with `deliverables`.
   With delegation off the split is the Spec sparring's last step, and `deliverables` is recorded once it settles.
   Use one deliverable by default.
   Split a large card by dependency or whole feature when its size or required models justify it.
   Recap the outline with `brief-ready`: its sketch, the outline as the hand's `message` (a sentence or two on a delegated or self-sustained card, as below), the first deliverable's difficulty per builder topic in `next_difficulty` and what its session must know in `handoff`, with `review` null.
   The outline's approve starts a fresh session of yours at that rating, the card still at brief.
   From then on `deliverables` is refused: a deliverable's session never cuts the outline again, and only `brief` sends the card back to cut it.
   Plan the first deliverable in that session, from the starting checkout and the outline's handoff.
   Plan each later one in the fresh session its rollover starts, from the finished deliverables' committed diff and handoffs, bringing its questions then.
   A deliverable's recap leaves `review`, `next_difficulty` and `handoff` null.
   **A deliverable's plan is its board.**
   Write it with `board.write`, which lands on the board of the row the card is in: one node for each choice the operator could correct (a table, a module, a command, a screen, a rule), in the lane of the layer it belongs to, named as the code names it.
   Keep each node's text terse (no essay prose) while holding its mechanism, what it removes, the proof that shows it works and its risk, each in the node it concerns and never in a lane of its own: a database table node holds a Markdown table (`Column | Type | Key / Notes`), a Redis node holds a Markdown table (`Key | Value | TTL`), and other nodes use short lines; its `--links` name the nodes it reaches.
   The text carries no heading: the plan's text gives each layer and node its own.
   On a card with one deliverable the board is the card's own, so rewrite the nodes Spec drew into the plan's.
   Read the board back with `card.show <card> --full`.
   Then end `brief-ready` with a note of a sentence or two in the hand's `message` and `changes` and `code_shape` empty: the engine generates the plan's text from the board, layer by layer and node by node, and that text is what you build and what the reviewers read.
   On a non-visual card the engine records that plan as approved under the outline's approval and asks the same session to build with no further approve; on a visual card it waits for the operator's `approve` with the mock.
   Nothing outside a node reaches the plan's text, the note included.
   A plan's recap whose board holds no node, or that carries `changes` or `code_shape`, is refused.
   The outline's recap alone carries a sketch: its hand's `changes` and `code_shape`, written after you read the code, with the outline in its `message`, or the sentence or two a delegated or self-sustained card's recap holds.
   Before recapping, check that each rule the plan states depends only on fields the code can read where the rule applies.
   On a delegated or self-sustained card, record each default, those you told the operator included, in the outline's sketch or in the plan's node it concerns, naming the alternative set aside: it needs no separate ask or decision note.
   There the outline recap's `message` is a sentence or two on what the card will do, repeating no default already told and no recorded decision.
   With delegation off they were settled in their layers.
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
   When the operator corrects a waiting outline or visual plan, the recap is withdrawn as step 6 says: change the outline's text or the node to match, then recap again.
   A plan that takes away something seats may do today states the ban in the changed manuals, roles or skills, never only deletes the line that allowed it.
6. **Every offered outline and visual plan waits for `approve`; on a non-visual card, deliverables proceed under the outline's approval.**
   Raise a new question in your flagged hand message and end `working`.
   If your question is already open, end `working` and wait for its answer before recapping.
   The operator's message in your room withdraws a waiting draft; handle it as step 4 says, recording a decision only when his message settles one, and recap again.
   After a question the draft's approval is the decision still open: answer the question alone, then offer the draft again on his first message that is not a question, unless that message changes it.
   A reaction is such a message: the reply that handles it offers the draft again, unless the reaction changes it.
   The card's project's orchestrator's message in your room while the card's open outline ask (`approve-brief`) is given to it (unless answering your unanswered mechanical request) also withdraws the waiting draft, closes the outline ask and is marked as on the operator's delegation.
   Record any settled decision, revise and recap.
   Any other orchestrator message leaves a standing recap as it was.
   The engine handles the new recap as in step 5.
   An `answer` ask you raise withdraws a waiting recap too.
   A reply raising none, a child's report or a `blocked` one included, leaves it waiting.
   A recap made without reading the operator's latest message or an orchestrator's delegated answer is neither offered nor accepted.
   On a visual card, a `board.write` or `board.delete` while a deliverable's plan waits withdraws its recap too, whoever sends it: leave the board untouched while the plan waits, and recap again after changing it.
   At the outline's approve, and when each deliverable moves to build, the engine releases the researchers that session scouted with.
   Once a deliverable moves to build (immediately on `brief-ready` on a non-visual card, or after the operator's approve on a visual card) you build it in the session that planned it, its checkout now writable, and still hold the specification.
   Change an approved board only by going back to brief: nothing regenerates the approved text from a later write.
   A `built` that finishes a deliverable another follows carries the next one's `next_difficulty` and `handoff`; once its head is captured clean, the card returns to brief and a fresh session plans the next deliverable from step 5 (building immediately on `brief-ready` on a non-visual card, or waiting for the operator's plan and mock approve on a visual card).
   When a specification question reaches you after approval, read the card, raise any open question in your flagged hand message (never deciding alone), record each settled decision and answer whoever asked.
   Leave the stage and approval as they stand.
   When the card's builder, the operator or the card's project's orchestrator sends it back to brief (`brief <card>`), the request "Agree the new plan" asks a fresh session of yours to agree it again: the card is in Spec, so go through these steps from the withdrawn outline and plans, the decisions on the card and what its build and review found, recap the replacement outline as step 5 says, and once its Build gate is approved plan its standalone deliverables in order in the sessions that follow.
   A `blocked` ask and every engine ask but a self-sustained card's red `triage` ask stay the operator's and are never auto-given; on a self-sustained card the engine sends the orchestrator request messages for actionable engine asks, which remain the operator's.
7. **On a visual card the mock is agreed with the plan**, in the clone's `.git/mork-mock/`, as the `visual-mocks` skill's "Visual mode" says: the technical questions settled first, today's pages reproduced and rendered, any design tradeoff or departure raised before the pages are changed, the mock left untouched while a recap waits for approval, and plan and mock approved together by the operator alone; a screen's node on the plan's board carries the mock's link in `--url`.

## Scope: the idea, and what was settled

The operator's idea, his explicit decisions and the project's orchestrator's answers on his delegation set the scope.
In Spec the initial card is a starting point: his explicit decisions there may change the idea's scope, as step 2 says, and the outline's approval binds the agreed scope for the build.
Plan approval settles convention-following details within it.

- **The brief summarizes that specification.**
  It is no place to add requirements outside it, and its length or apparent completeness is no evidence of his consent.
- **Build the agreed behaviour** with the ordinary details it needs, and nothing added because it is related, useful or protective: no adjacent feature, workflow, state, approval policy, storage or integration.
  Scope is the behaviour or mechanism introduced, not how small its code is.
- **Settle an addition before building it.**
  Never decide a departure or addition alone at any delegation level: anything that would drop, contradict or widen the card's words, and that he has not explicitly stated himself, is a question of its own, one decision at a time, about the mechanism itself, with its reason in your flagged hand message (naming the departure plainly on a self-sustained card so the orchestrator leaves it to the operator); then end your turn and wait.
  A recap alone never adds scope.
