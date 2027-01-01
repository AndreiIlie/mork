---
name: dream
description: "Use for a project's Dream pass to verify and consolidate project memory and fold lesson notes."
---

# Dream

Read the card and its input file for the project, fixed commit, last completed Dream cursor and corrections.
List the project's files with `mork ctl memory.stats <project> --full`.
Compare each file’s last write with the memory’s reviewed_ms to identify changes since the last operator review.
Use writer and origin to trace the lesson.
Read each file with `mork ctl memory.read <project> <name>`, except those that already count as read.
Reads by this run's seats leave usage tallies unchanged.

The input file's `unfinished` lists the Dreams since the last completed one that left something unread, oldest first.
Each entry has its `card`, `started_ms` and `unread`, and its report is in that card's room (`mork ctl history <card>`).
The last entry's `unread` is what remained when it ended, so read that first.
Any other memory file counts as read unless its last write is later than that `started_ms` and isn't by that Dream's foreman (`<card>/foreman`).
Other corrections on cards that landed before that `started_ms` count as read too.

Spawn each researcher with `--difficulty`, rated per topic (`code`, `web`) as the instance's guideline in your skills folder says; the engine chooses its model and effort.
Give researchers groups of about fifteen files to check against the fixed commit.
Ask for a verdict of true, stale, contradicted, obsolete or duplicate, with a file and line for each code claim.
The foreman alone edits, from its room.
The right to edit project memory at once and to delete the project's lesson notes lasts until the report ends, between turns too.
Rewrite stale entries that can be made accurate and delete contradicted or obsolete entries.
Merge entries that teach the same lesson into a surviving file before deleting the others.
Keep valid lessons regardless of read count or recency.
If the engine reports a name changed during the run, leave it for the next Dream; it isn't unread.

Read the project's lesson notes with `mork ctl notes <project>`.
Verify a sound lesson, fold it into project memory, then delete the note with `mork ctl notes.delete <project> <id>`.
Delete a lesson already covered.
Leave lessons intended for general memory or a skill and name them in the report.

Read the file the input's `corrections_file` names, under `/run/mork/inputs/`: for each card landed since the last completed Dream started, its withdrawn decisions, the findings the operator declined in triage and his words in its room.
Fold a correction into project memory when it states a lasting rule another session on other work would hit, the bar a lesson note meets.
Check what it says of the code against the fixed commit, and write the rule itself.
Leave a correction that concerns only its card.

Keep every edit within project memory.
Leave code, manuals, skills and cleanup proposals to Pulse or Deep Sweep.
File no proposals, smell notes or feedback notes during the pass.

Report what you merged, rewrote, deleted, folded or left, including anything you could not verify.
Flag lessons that belong in code comments, docs, or deterministic checks and say where they belong.
End with `report-ready`.
List in `unread`, one item each, every memory file, lesson note and correction that has not been read, by this Dream or by an earlier one whose reading still counts.
A file seen only by its name or description, or never checked against the fixed commit, is unread.
Give an empty list when nothing is left, even if you edited nothing.
An empty list completes the Dream.
Anything listed ends it unfinished, and the next Dream covers the same range again.
The card journal keeps each edit's previous contents for restoration.
