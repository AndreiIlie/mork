---
name: dream
description: "Use for a project's Dream pass to verify and consolidate project memory and fold lesson notes."
---

# Dream

Read the card and its input file for the project, fixed commit, previous Dream cursor, file budget and corrections.
List the project's files with `mork ctl memory.stats <project> --full`.
Compare each file’s last write with the memory’s reviewed_ms to identify changes since the last operator review.
Use writer and origin to trace the lesson, and reads and last read to prioritize pruning.
Read each file with `mork ctl memory.read <project> <name>`.
Reads by this run's seats leave usage tallies unchanged.

Spawn each researcher with `--difficulty`, rated per topic (`code`, `web`) as the instance's guideline in your skills folder says; the engine chooses its model and effort.
Give researchers groups of about fifteen files to check against the fixed commit.
Ask for a verdict of true, stale, contradicted or duplicate, with a file and line for each code claim.
The foreman alone edits.
Rewrite stale entries that can be made accurate and delete contradicted entries.
Merge duplicates into a surviving file before deleting the others.
If the engine reports a name changed during the run, leave it for the next Dream.

Read the project's lesson notes with `mork ctl notes <project>`.
Verify a sound lesson, fold it into project memory, then delete the note with `mork ctl notes.delete <project> <id>`.
Delete a lesson already covered.
Leave lessons intended for general memory or a skill and name them in the report.

Read the file the input's `corrections_file` names, in your card's work folder: for each card landed since the previous Dream started, its withdrawn decisions, the findings the operator declined in triage and his words in its room.
Fold a correction into project memory when it states a lasting rule another session on other work would hit, the bar a lesson note meets.
Check what it says of the code against the fixed commit, and write the rule itself.
Leave a correction that concerns only its card.

After folding, prune verified files to the budget, least read first and longest unread first among ties.
Keep every edit within project memory.
Leave code, manuals, skills and cleanup proposals to Pulse or Deep Sweep.
File no proposals, smell notes or feedback notes during the pass.

Report what you merged, rewrote, deleted, folded or left, including anything you could not verify.
Name any mechanical invariant in project memory that keeps recurring and could become a deterministic project check instead of prose.
End with `report-ready`.
The card journal keeps each edit's previous contents for restoration.
