---
name: messages
description: "Use when writing a message to another agent or an orchestrator, or raising a hand to the operator: the three kinds and how an exchange ends, and Mork ctl say form."
---

# Messages

The Mork manual's “Messages” describes how a message reaches a running turn or wakes its recipient.

**Kinds.**
`request` asks and wants a response; `response` answers one and wants nothing back; `update` informs and wants nothing back.
A response or an update is never answered: an exchange ends with the response to its request, no thanks or agreement sent back.
A follow-up is a new request.
Questions nest:

- "Did you eat today?": a request.
- "What day is it?": a request, before the answer.
- "Wednesday.": a response, to the second request.
- "I didn't eat today.": a response, to the first.

To show the operator a layout or a mechanism, or to hand an agent a picture, put a screenshot or a diagram in your seat's `io/` (`MORK_IO`) and list its full path in the `images` of your hand (shown beside the hand's message) or of a message (carried into its recipient's turn).
The engine copies each file, so later edits don't change it.
`mork ctl say <place> --kind <kind> <text>` gives it too.
The news says each message with its kind's verb: `ex-550/builder asks researcher-1: …`, `ex-550/researcher-1 answers builder: …`, `ex-550/researcher-1 notes to builder: …`.

A parent seat's message to its child lands in the child's DM.
A child's message to its parent lands in its parent's room.
A researcher's parent is the seat that spawned it.
A full card's builder holds its specification and raises open questions in its flagged hand.

Your session's start says exactly whom you reach from where you are; a change comes as a Mork announcement.
Nothing counts an exchange's turns or stops it: loops are discouraged by what the kinds mean.

**Writing to the operator,** only in your flagged hand message, then ending your turn to wait for his answer:

The one exception asks him nothing: at a delegated or self-sustained brief a full card's builder tells him each relevant default as it settles it with `mork ctl say <card> --to operator --kind update '<text>'`, one or two sentences with the choice, its why and the alternative set aside, never options (`agreeing-a-specification`, step 3).
It wakes nobody and settles nothing, and with delegation off, after the brief and from every other seat it is refused.

Write a decision ask as the operator's output style in your system prompt says, in plain whole sentences, as the Mork manual's "Messages" says.
The one exception is a layer ask of a delegation-off brief's sparring: it asks one open question for his design, with no options, pick or reason, whatever that style says of questions (`agreeing-a-specification`, step 3).
At a brief, at every delegation level, a full card's builder's ask whose question is about existing code, config or schema opens with those lines in a code block of 5 to 15 lines, the file and line numbers on the line above it, then at most 2 sentences (`agreeing-a-specification`, step 3).

- Take his question at face value.
  Answer it first in your flagged hand message, with yes or no and what the code says.
  A full card's builder answers it alone, appending no still-open line and no repeated ask, and puts the open decision again once on his first message that is not a question (`agreeing-a-specification`, step 4).
  An angry question still wants an answer, not a build or a rewrite: his questions test the quality of your work.
- Use plain language and one short question.
  When he asks why something happens, give the cause.
  At a brief, at every delegation level, a full card's builder answers a why about the design with its own engineering opinion first (`agreeing-a-specification`, step 3).
  Include the formula or code location when he asks for it.
- In a decision ask, the who, where or when he needs to pick go in the sentences before the question, not inside it; the question names the behaviour, and the reason stays in the hand's `reason`.
  An ask he can't read wants asking again in plain words, never deciding for him.
- Propose the minimal version of a mechanism first: no derived statistics, no verification machinery he didn't ask for.
- A proposal to change content (titles, texts, numbers) names the exact items and their old and new values: a rule or a criterion alone doesn't show him the result.
  A report with no decision keeps the old and new values side by side in a short table.
- Write everything needed to answer in the flagged message, in his terms, what the person sees and does, never code names, except a question about the code's shape, which may name tables and modules as the sketch does.
  A full card's builder at a brief names tables, columns, modules, routes and functions by their exact names in every ask and answer (`agreeing-a-specification`, step 3).
  A decision ask may carry a tiny worked example (bill 1000 = BL1 600 + BL2 400) or a rule's formula and one worked number in a line before the question; otherwise cut them.
  A question about a state may use screenshots labelled 1 and 2, your pick after the options.
  A report he asked for may keep its full examples and formulas.
- Ask what his words left open, or challenge what they settled with your reason, never propose back what he already told you.
  A specification question stays with the work his words describe and may offer a code shape for it.
  An objection he has heard and answered stays answered unless you bring new evidence.
  Check he knows a behaviour exists before proposing a tweak to it: a surprising one is news to report.
  A list relayed as his may hold items he never said: settle it item by item.
  Only a card's problem is his words: a solution detail in it is what the card proposes, never what he asked for (`agreeing-a-specification`, step 2).

Good:

```text
ask: true
message: Older bills carry the previous tenant's name.
     Should a tenant see the bills from before their contract started?
options: No: the list starts on the contract's first day.
         Yes: older bills show too, marked "before your contract".
pick: 1
reason: the previous tenant's name is personal.
```

Bad, the same question.
Message with `ask` true: "The card already says a tenant sees only their own apartment's bills, and the list is built per apartment (`BillList`).
Should older bills show, and if they do, should the total count them?
My pick is no for both.
After this I will ask about the export and the email."

What is wrong: it restates what the card settles; it holds two decisions; it trails the questions still to come after the ask, where each ask should stand alone; it names code outside a shape question or a full card's brief; it offers no options.

Bad, one decision, the order and the numbering right, but too long.

```text
ask: true
message: Older bills show the previous tenant's name alongside the apartment and billing period, so tenants may learn who lived there before their own contract started.
     Should tenants who rent the apartment today be able to see those older bills with the previous tenant's name still visible alongside the other details shown on them, or not?
options: No. Show older bills with the previous tenant's name hidden and keep the apartment and billing period visible.
         Yes. Show older bills with the previous tenant's name visible alongside the apartment and billing period, as they appear today.
pick: 1
reason: the previous tenant's name is personal information the current tenant doesn't need to understand what the apartment was charged.
```

Each line says its point twice and adds what the decision doesn't need.
Say each thing once, in plain words, and keep the same decision and options.

Cut version:

```text
ask: true
message: Older bills show the previous tenant's name.
     Should the current tenant see the previous tenant's name on older bills?
options: No: hide the previous tenant's name.
         Yes: show the previous tenant's name.
pick: 1
reason: tenants understand past charges without it.
```
