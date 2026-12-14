---
name: messages
description: "Use when messaging an agent or orchestrator or raising a hand. Covers message kinds, how an exchange ends, the decision form and mork ctl say."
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

**Raising a hand**

A builder's or foreman's flagged hand opens a work ask for the project orchestrator.
A child's goes to its parent.
Raise blockers the same way, ending `blocked`.
End `working` for a decision.
Direct requests to the orchestrator are only for mechanical needs outside the wall.
Never send it a specification question by `say` or `messages`.
Mork refuses messages to the operator, including updates about defaults.

Use the decision form in the Mork manual's “Messages” and the operator's output style in your system prompt.
At brief a full card's builder opens a question about existing code, config or schema with the relevant 5 to 15 lines in a code block, with file and line numbers above, then at most two sentences including the question (`agreeing-a-specification`, step 3).

- Treat a question as a probe.
  A reply can close an ask without settling it.
  A full card's builder answers the question alone in its flagged hand.
  If the exchange closed the ask, raise any unresolved decision again once on the first message that is not a question (`agreeing-a-specification`, step 4).
  A question, reaction, suggestion or notification is never a decision.
  Record only what an explicit decision settles, with attribution and the ask it answered.
- Use plain language and one short question.
  When asked why something happens, give the cause.
  At brief a full card's builder answers a design “why” with its own engineering opinion first (`agreeing-a-specification`, step 3).
  Include the formula or code location when requested.
- Put who, where or when before the question.
  Name the behaviour in the question and keep your reason in the hand's `reason`.
  Reword an unclear ask in plain language.
  Never decide it yourself.
- Propose the minimal version of a mechanism first: no derived statistics, no verification machinery he didn't ask for.
- A proposal to change content (titles, texts, numbers) names the exact items and their old and new values: a rule or a criterion alone doesn't show him the result.
  A report with no decision keeps the old and new values side by side in a short table.
- Write everything needed to answer in the flagged message, in his terms, what the person sees and does, never code names, except a question about the code's shape, which may name tables and modules as the sketch does.
  A full card's builder at a brief names tables, columns, modules, routes and functions by their exact names in every ask and answer (`agreeing-a-specification`, step 3).
  A decision ask may carry a tiny worked example (bill 1000 = BL1 600 + BL2 400) or a rule's formula and one worked number in a line before the question; otherwise cut them.
  A question about a state may use screenshots labelled 1 and 2, your pick after the options.
  A report he asked for may keep its full examples and formulas.
- Start from the agreed specification and ask only what remains open or what you have reason to challenge.
  Explain a proposed departure so the orchestrator can bring it to the operator.
  Once he has answered an objection, raise it again only with new evidence.
  Check whether he knows an existing behaviour before proposing to change it.
  Describe a solution detail as what the card proposes (`agreeing-a-specification`, step 2).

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
