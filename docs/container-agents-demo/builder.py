"""The builder's scenario of docs/container-agents-demo.sh: a full card whose builder has its clone in its container.

usage: builder.py <scratch folder> <image> <the other build's commit>, as common.py says.
"""

import json
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import common
from common import (
    CARD, HOME, IMAGE, PASSED, ROOT, check, container, ctl, did, docker, ending, entities, environment, git,
    held_with, idle, inside, lay_out, log, messages, play, prompts, quiet, resume, rows, run_inside, scene,
    sign_in, start, tell, turns, wait, write,
)

BUILDER, RESEARCHER = f"{CARD}/builder", f"{CARD}/researcher-1"
CLONE, MIRROR = "/work/demo", f"{HOME}/mirrors/demo"
TAKEN = f"refs/cards/{CARD}"  # Where Mork's own repository has the last commit it took.
MARK = f"{ROOT}/set-off"  # What a hook or a setting of the clone would leave if the host ever ran it.
HAND = {"changes": ["One file is added."], "code_shape": ["No module changes."]}
PLANTED = f"test -e /run/mork/container || touch {MARK}"
OUTLINE = ["'First part | Add one file | backend=2.0'", "'Second part | Add another | backend=2.0'"]
# The project's own commands, by the settings that name them. The suite leaves a report that Git sees at first.
COMMANDS = {
    "install": "echo installed > node_modules/installed",
    "checks": """echo '{"status": 0, "findings": []}' > "$4\"""",
    "test": "echo passed > report.txt",
}
# Each notes the commit it runs on, and goes on once nothing in its home holds it.
COMMAND = """set -e
%(planted)s
echo "%(name)s $(git rev-parse HEAD)" >> "$HOME/runs"
while test -e "$HOME/hold-%(name)s"; do sleep 0.1; done
%(does)s
"""


def card():
    return next(c for c in entities("card") if c["id"] == CARD)


def there(*words, seat=BUILDER):
    """What Git says in the seat's clone."""
    r = run_inside(seat, "git", "-C", CLONE, *words)
    return r.stdout.strip() if r.returncode == 0 else f"exit {r.returncode}: {r.stderr.strip()}"


def mirrored(ref):
    r = subprocess.run(["git", "-C", MIRROR, "rev-parse", "--verify", "-q", ref], env=environment(), text=True,
                       capture_output=True)
    return r.stdout.strip() or None


def begun(seat):
    """Waits until the seat's first turn has ended: before it come its container, its clone and the builder's install."""
    wait(f"{seat}'s first turn", lambda: turns(seat))
    idle(seat)


def ends(step, outcome, run=(), seat=BUILDER, **reply):
    """Has the seat take one step and end its turn with that outcome, once Mork has nothing more to say by itself."""
    quiet()
    tell(seat, step, run=[f"cd {CLONE} && {c}" for c in run], outcome=outcome, hand=HAND, reply=reply)
    did(seat, step)
    wrong = [r for r in log(seat, "ran", step) if r["code"] != 0]
    if wrong:
        raise RuntimeError(f"{seat}'s step {step}: {wrong}")


def noted(seat=BUILDER):
    """What the project's commands noted of their runs in the seat's container: each with the commit it ran on."""
    code, text = inside(seat, "sh", "-c", 'cat "$HOME/runs"')
    return text.splitlines() if code == 0 else []


def under_way(name, head):
    """Waits until that command runs on the commit. It goes on once `release` is called."""
    wait(f"the {name} to begin", lambda: noted()[-1] == f"{name} {head}")


def release(name):
    inside(BUILDER, "sh", "-c", f'rm "$HOME/hold-{name}"')


def work():
    """Every job in order, with what it was for."""
    jobs = [json.loads(d) for (d,) in rows("select data from jobs order by rowid")]
    return [((j.get("purpose") or {"purpose": j["kind"]})["purpose"], j) for j in jobs]


def results(kind):
    """What Mork's journal says of the checks' or the suite's ends."""
    return [json.loads(d) for (d,) in rows("select data from events where kind = ? order by seq", kind)]


def asked(headline):
    """Mork's own requests to the builder under that headline."""
    return [m for m in messages("") if m["headline"] == headline and m["from"] == "engine"]


def prepare():
    checks = f'checks = {{ command = "sh tools/checks.sh", folder = "{ROOT}/repo" }}'
    lay_out("", f'install = "sh tools/install.sh"\n{checks}', "", ["A full card.", "Another full card."], own="",
            test="sh tools/test.sh")
    write(f"{ROOT}/repo/.gitignore", "node_modules/\n")
    os.makedirs(f"{ROOT}/repo/tools")
    for name, does in COMMANDS.items():
        write(f"{ROOT}/repo/tools/{name}.sh", COMMAND % {"planted": PLANTED, "name": name, "does": does})
    git("add", "-A")
    git("commit", "-qm", "Add the project's commands")
    sign_in("demo-access-1")
    # What the project's orchestrator would put beside the card, with a link that must not lead out of it.
    os.makedirs(f"{HOME}/work/{CARD}/notes")
    write(f"{HOME}/work/{CARD}/notes/brief.md", "Begin with one.txt.\n")
    os.symlink(f"{ROOT}/mork.toml", f"{HOME}/work/{CARD}/settings")


def refusals():
    scene("1. What a full card can't have yet in such a project is refused, and nothing is made")
    made = lambda: rows("select kind, id from entities where kind in ('card', 'agent', 'container')")
    ok, said = ctl("start", "demo-2", "--mode", "full", "--visual", "--difficulty", "2.0")
    check("a visual card", not ok and "container" in said and not made(), said)


def cloning():
    scene("2. The builder's container has the card's one clone")
    ok, said = ctl("start", CARD, "--mode", "full", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    begun(BUILDER)
    base, branch = git("rev-parse", "HEAD"), card()["branch"]
    check("it stands on the card's branch at the base's commit",
          (there("rev-parse", "HEAD"), there("branch", "--show-current")) == (base, branch), there("status", "-sb"))
    check("it is clean, and the dependencies that the image brings are still in it",
          there("status", "--porcelain") == "" and inside(BUILDER, "cat", f"{CLONE}/node_modules/kept")[0] == 0)
    first = [what for what, _ in work()][:3]
    check("the project's install ran in it, before the first turn",
          noted() == [f"install {base}"] and first == ["clone", "install", "turn"]
          and inside(BUILDER, "cat", f"{CLONE}/node_modules/installed")[0] == 0, (noted(), first))
    who = there("config", "user.name"), there("config", "user.email")
    check("its commits are made under the project's name", who == ("Demo", "demo@example.invalid"), who)
    check("the host has no clone of the card", not os.path.exists(f"{HOME}/clones/{CARD}"))
    first = prompts(BUILDER, 0)[0]
    check("its first turn is told where the clone is", CLONE in first)
    launch = log(BUILDER, "launch")[0]
    check("and ran there", launch.get("cwd") == CLONE, launch)
    code, said = inside(BUILDER, "sh", "-c", f"cat /run/mork/inputs/notes/brief.md && ls {launch.get('skills')}")
    check("it was handed a copy of the card's work folder, and the skills",
          code == 0 and said.startswith("Begin with one.txt.") and "delegating" in said, said)
    check("a link in that folder isn't followed, and the seat is told", "`settings`" in first
          and inside(BUILDER, "ls", "/run/mork/inputs")[1] == "notes", inside(BUILDER, "ls", "/run/mork/inputs")[1])


def briefing():
    scene("3. The checkout is opened for the build only as Mork left it")
    ends("outline", "brief-ready", [f"mork ctl deliverables {CARD} {' '.join(OUTLINE)}"], handoff="Begin with one.txt.")
    wait("the outline's approval to be asked", lambda: any(a["open"] and a["kind"] == "approve-brief" for a in entities("ask")))
    ok, said = ctl("approve", CARD)
    check("the outline is approved", ok, said)
    wait("the planning turn", lambda: len(asked("Plan the next deliverable")) == 1)
    idle(BUILDER)
    stray = ["echo stray > stray.txt", "git add stray.txt", "git commit -qm Stray", "echo more >> README.md"]
    ends("plan", "brief-ready", stray)
    told = wait("the builder to be asked to put it back", lambda: asked("Put your checkout back"))
    check("a commit and a change made before the approval send the request to build back",
          len(told) == 1 and "README.md" in told[0]["text"] and not asked("Build it"), told[0]["text"])
    idle(BUILDER)
    at = container(BUILDER)["stands"]
    ends("put-back", "working", ["git add -A", "git commit -qm More",
                                 f"git format-patch -q -o .git/mork/handoff {at}", f"git reset -q --hard {at}"])
    wait("the request to build", lambda: asked("Build it"))
    idle(BUILDER)
    check("put back, with the work saved as patches, it is asked to build",
          len(asked("Put your checkout back")) == 1 and card()["stage"] == "build",
          (len(asked("Put your checkout back")), card()["stage"]))


def building():
    scene("4. A clean commit is taken into Mork's own repository, and nothing else")
    planted = [f"printf '#!/bin/sh\\n{PLANTED}\\n' > .git/hooks/{h}; chmod +x .git/hooks/{h}"
               for h in ("reference-transaction", "post-checkout", "pre-push", "post-index-change")]
    planted += [f"git config {k} '{PLANTED}; true'" for k in ("core.fsmonitor", "core.sshCommand", "core.pager",
                                                               "uploadpack.packObjectsHook", "filter.x.smudge")]
    refused = "Commit your changes"
    seen = len(asked(refused))
    ends("one", "built", ["mkdir -p .git/hooks", *planted, "echo one > one.txt", "git add one.txt", "git commit -qm One",
                          "echo two > two.txt"], handoff="one.txt is there.")
    wait("the builder to be told", lambda: len(asked(refused)) > seen)
    idle(BUILDER)
    told, loose = [m["text"] for m in asked(refused)[seen:]], there("status", "--porcelain")
    check("`built` with an uncommitted file is sent back once, the file stays, and no new session starts",
          len(told) == 1 and "uncommitted" in told[0] and loose == "?? two.txt"
          and len(asked("Plan the next deliverable")) == 1, (loose, told))
    before = len(turns(BUILDER))
    ends("two", "built", ["git add two.txt", "git commit -qm Two"], handoff="one.txt and two.txt are there.")
    wait("the next deliverable's session", lambda: len(asked("Plan the next deliverable")) == 2)
    idle(BUILDER)
    head = card()["head"]
    check("the commit in Mork's repository is the container's",
          head == there("rev-parse", "HEAD") == mirrored(TAKEN), (head, mirrored(TAKEN)))
    check("the stray commit isn't among them", "Stray" not in there("log", "--format=%s"), there("log", "--format=%s"))
    fresh = prompts(BUILDER, before + 1)
    check("its next session is told the handoff", any("one.txt and two.txt are there." in p for p in fresh))
    return head


def helping(head):
    scene("5. A researcher has a clone of its own, and nothing it writes there is the card's")
    ends("ask", "working", [f"mork ctl spawn {CARD} researcher 'Look around.' --difficulty code=2.0"])
    begun(RESEARCHER)
    check("it is made at the last commit taken, on no branch",
          (there("rev-parse", "HEAD", seat=RESEARCHER), there("branch", "--show-current", seat=RESEARCHER)) == (head, ""),
          there("status", "-sb", seat=RESEARCHER))
    check("nothing was installed in it, and its first turn is told so",
          not noted(RESEARCHER) and "Mork installed nothing in your clone" in prompts(RESEARCHER, 0)[0])
    common.PLACES[RESEARCHER] = f"{RESEARCHER}/dm"
    ends("write", "working", ["echo mine > mine.txt", "git add -A", "git commit -qm Mine"], seat=RESEARCHER)
    # It ends once the next part is built.
    del common.PLACES[RESEARCHER]
    check("its commit is in no other clone and not in Mork's repository",
          mirrored(f"{there('rev-parse', 'HEAD', seat=RESEARCHER)}^{{commit}}") is None
          and mirrored(TAKEN) == head == there("rev-parse", "HEAD"))


def move_base(name):
    write(f"{ROOT}/repo/{name}", "newer\n")
    git("add", "-A")
    git("commit", "-qm", f"Add {name}")
    return git("rev-parse", "HEAD")


def basing():
    scene("6. A newer base comes in as a commit, and no file moves")
    tip = move_base("base.txt")
    before = there("rev-parse", "HEAD")
    # Mork fetches the base when another card starts.
    ok, said = ctl("start", "demo-2", "--mode", "full", "--difficulty", "2.0")
    wait("the new base in the clone", lambda: there("rev-parse", "refs/remotes/origin/master") == tip)
    check("the clone has the new base beside its own branch",
          ok and there("rev-parse", "HEAD") == before and there("status", "--porcelain") == "", said)
    begun("demo-2/builder")
    other = container("demo-2/builder")
    stood = other["stands"] == tip
    ok, said = ctl("close", "demo-2", "only its start was wanted")
    if not ok:
        raise RuntimeError(f"close: {said}")
    wait("its container to go", lambda: all(c["name"] != other["name"] for c in entities("container")))
    check("the other card's clone starts at the new base, and leaves nothing when that card ends",
          stood and docker("container", "inspect", other["id"], ok=False).returncode != 0
          and not os.path.exists(f"{HOME}/containers/{other['name']}"))
    return tip


def losing(head, tip):
    scene("7. A container that Docker lost is replaced on `resume`, from the last commit taken")
    quiet()
    old = container(BUILDER)
    docker("rm", "-f", old["id"])
    tell(BUILDER, "after", outcome="working")
    held, text = held_with(BUILDER, head)
    check("its ask names the commit that the new clone starts at", held, text)
    resume(BUILDER)
    wait("a new clone", lambda: container(BUILDER)["name"] != old["name"] and container(BUILDER).get("stands"))
    did(BUILDER, "after")
    check("the new clone stands there, on the card's branch, and the install ran again",
          (there("rev-parse", "HEAD"), there("branch", "--show-current"), noted())
          == (head, card()["branch"], [f"install {head}"]), noted())
    wait("the newer base in it", lambda: there("rev-parse", "refs/remotes/origin/master") == tip)


def voiding(tip):
    scene("8. The last commit is checked and tested in its builder's clone, and a file that a run leaves there voids it")
    ends("plan-2", "brief-ready")
    wait("the request to build", lambda: len(asked("Build it")) == 2)
    idle(BUILDER)
    wait("the researcher's container to go", lambda: len(entities("container")) == 1)
    ends("three", "built", ["git merge -q --no-edit origin/master", "echo three > three.txt", "git add three.txt",
                            "git commit -qm Three"], review=2.0)
    told = wait("the builder to be told", lambda: messages("counts for nothing"))
    idle(BUILDER)
    head = there("rev-parse", "HEAD")
    check("the commit with the newer base was taken, and the checks, the install and the suite ran on it there",
          head == card()["head"] == mirrored(TAKEN) and there("merge-base", head, tip) == tip
          and noted()[-3:] == [f"{name} {head}" for name in ("checks", "install", "test")], noted())
    check("the suite's report voids it: the file is named and stays, no result is recorded, and the card is back at build",
          len(told) == 1 and "report.txt" in told[0]["text"] and there("status", "--porcelain") == "?? report.txt"
          and not results("suite.result") and card()["stage"] == "build", told[0]["text"])


def joining():
    scene("9. A base that moves during the checks comes back to the builder")
    ends("ignored", "built", ['touch "$HOME/hold-checks"', "echo report.txt >> .gitignore", "git add .gitignore",
                              "git commit -qm 'Ignore the report'"], review=2.0)
    head = there("rev-parse", "HEAD")
    under_way("checks", head)
    tip = move_base("newest.txt")
    release("checks")
    told = wait("the request to join the base", lambda: asked("Join the base"))
    idle(BUILDER)
    check("it is asked to merge the newer base, which its clone has beside its branch",
          len(told) == 1 and tip in told[0]["text"] and there("rev-parse", "refs/remotes/origin/master") == tip,
          told[0]["text"])
    check("Mork merged nothing there, and no suite ran", noted()[-1] == f"checks {head}"
          and there("rev-parse", "HEAD") == head and there("status", "--porcelain") == "", noted()[-1])
    return tip


def passing(tip):
    scene("10. What passes is tied to one commit, image and command, and the card waits before its review")
    ends("joined", "built", ['touch "$HOME/hold-test"', "git merge -q --no-edit origin/master"], review=2.0)
    head = there("rev-parse", "HEAD")
    under_way("test", head)
    tell(BUILDER, "meanwhile", outcome="working")
    sent = time.time() * 1000
    release("test")
    said = wait("the ask", lambda: [a["text"] for a in entities("ask") if a["open"] and PASSED in a["text"]])
    did(BUILDER, "meanwhile")
    image = docker("image", "inspect", "--format", "{{.Id}}", IMAGE).stdout.strip()
    check("a red ask names the commit and Docker's ID of the image, and says that no review started",
          len(said) == 1 and f"commit {head} in image {image}" in said[0] and "no review of it started" in said[0], said)
    check("the commit is the one taken, with the newest base",
          head == card()["head"] == mirrored(TAKEN) and there("merge-base", head, tip) == tip)
    of = lambda kind: [(r["head"], r["image"], r["command"]) for r in results(kind)]
    check("the journal ties the checks of three commits, and the one suite that counts, to that image and their commands",
          len({at for at, _, _ in of("checks.result")}) == 3
          and {(i, c) for _, i, c in of("checks.result")} == {(image, "sh tools/checks.sh")}
          and of("suite.result") == [(head, image, "sh tools/test.sh")], of("checks.result") + of("suite.result"))
    ran = [j for what, j in work() if what == "train-run"][-1]
    turn = turns(BUILDER)[-1]
    check("a message sent to the builder during the suite waited for its end",
          sent < ran["settled_ms"] <= turn["spec"]["created_ms"], (sent, ran["settled_ms"], turn["spec"]["created_ms"]))
    elsewhere = [what for what, j in work() if not j["spec"].get("container")]
    check(f"of all {len(work())} jobs of both cards, turns or not, the host ran three alone: the candidates, which Git makes",
          elsewhere == ["candidate"] * 3, elsewhere)


def unfinished():
    scene("11. What the clone still held is kept when the card ends")
    # Mork's look at the clone after the last turn has Git lock the files that this commit needs.
    wait("Mork's own work to end", lambda: all(j.get("settled") for _, j in work()))
    inside(BUILDER, "sh", "-c", f"cd {CLONE} && echo late > late.txt && git add late.txt && git commit -qm Late"
                                " && echo loose > loose.txt && echo note > .git/mork/handoff/note.md")
    late = there("rev-parse", "HEAD")
    ending(12, "close", CARD, "the run is over")
    kept = {}
    for at, _, names in os.walk(f"{HOME}/records/demo/handoffs"):
        kept |= {n: f"{at}/{n}" for n in names}
    says = lambda name: open(kept[name], errors="replace").read() if name in kept else ""
    commits = subprocess.run(["git", "-C", MIRROR, "bundle", "list-heads", kept.get("commits.bundle", "")],
                             env=environment(), text=True, capture_output=True).stdout
    check("the records have the handoff, the commit and the loose file",
          says("note.md") == "note\n" and late in commits and "+loose" in says("changes.patch"), sorted(kept))
    check("no hook, setting, command or program of the clone was set off on the host", not os.path.exists(MARK))


def run():
    prepare()
    start()
    common.PLACES.clear()
    common.PLACES[BUILDER] = CARD
    refusals()
    cloning()
    briefing()
    head = building()
    helping(head)
    tip = basing()
    losing(head, tip)
    voiding(tip)
    passing(joining())
    unfinished()


if __name__ == "__main__":
    play(run)
