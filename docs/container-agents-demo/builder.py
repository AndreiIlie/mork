"""The builder's scenario of docs/container-agents-demo.sh: a full card from its start to its landing, built and reviewed
in containers that each have a clone of their own.

usage: builder.py <scratch folder> <image> <the other build's commit>, as common.py says.
"""

import json
import os
import shutil
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import common
from common import (
    BIN, CARD, HOME, IMAGE, ROOT, SEATS, SOLO_PROJECT, check, cleaned, container, ctl, did, docker,
    ends_without_mork, entities, environment, git, held_with, host_project, idle, inside, kill_mini, lay_out, line, log,
    messages, play, prompts, quiet, resume, rows, run_inside, scene, sign_in, start, tell, turns, wait, within, write,
)

BUILDER, RESEARCHER = f"{CARD}/builder", f"{CARD}/researcher-1"
REVIEW = f"branch-demo-{CARD}"  # The card of its review, named after its branch.
FOREMAN, REVIEWER, SECOND = (f"{REVIEW}/{name}" for name in ("foreman", "reviewer-1", "reviewer-2"))
CLONE, MIRROR, SPARE = "/work/demo", f"{HOME}/mirrors/demo", f"{ROOT}/spare.git"
FOUND = ".git/mork/findings"  # Where a review seat's clone, and the builder's, has findings.
TAKEN = f"refs/cards/{CARD}"  # Where Mork's own repository has the last commit it took.
MARK = f"{ROOT}/set-off"  # What a hook or a setting of the clone would leave if the host ever ran it.
HAND = {"changes": ["One file is added."], "code_shape": ["No module changes."]}
# By the shell alone: Mork's own work on the host finds few programs here, and `touch` isn't one.
PLANTED = f"test -e /run/mork/container || : > {MARK}"
# What a seat plants in its clone, to go off wherever Git runs there.
HOOKS = ("reference-transaction", "post-checkout", "pre-push", "post-index-change")
BROUGHT = (*HOOKS, "post-merge")
TRACKED = ".githooks"  # Where a commit brings hooks, which the checkout it lands in has Git run.
PLANTING = ["mkdir -p .git/hooks",
            *(f"printf '#!/bin/sh\\n{PLANTED}\\n' > .git/hooks/{h}; chmod +x .git/hooks/{h}" for h in HOOKS),
            *(f"git config {k} '{PLANTED}; true'" for k in ("core.fsmonitor", "core.sshCommand", "core.pager",
                                                            "uploadpack.packObjectsHook", "filter.x.smudge"))]
# It fails on the finding's bug and passes on its fix, by a file beside it.
SCRIPT = '#!/bin/sh\ntest "$(cat one.txt)" = "$(cat "$(dirname "$0")/wanted")"\n'
OUTLINE = ["'First part | Add one file | backend=2.0'", "'Second part | Add another | backend=2.0'"]
SOLO, SOLO_SPARE = "solo-1", f"{ROOT}/solo-spare.git"  # The card of the project without containers, and its backup.
BACKED_UP = 'forge = { kind = "local", backup = "spare" }'
# The project's own commands, by the settings that name them. The suite leaves a report that Git sees at first.
CHECKS = 'test "$#" -eq 0 && sh tools/checks.sh'
COMMANDS = {
    "install": "echo installed > node_modules/installed",
    "checks": 'test "$#" -eq 0',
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


def bringing(mark):
    """The commands that add hooks to the next commit, each of which does what `mark` says."""
    return [f"mkdir {TRACKED}", *(f"printf '#!/bin/sh\\n{mark(h)}\\n' > {TRACKED}/{h}" for h in BROUGHT),
            f"chmod +x {TRACKED}/*", f"git add {TRACKED}"]


def in_clone(commands):
    return [f"cd {CLONE} && {c}" for c in commands]


def ends(step, outcome, run=(), seat=BUILDER, corrected=None, **reply):
    """Has the seat take one step and end its turn with that outcome, once Mork has nothing more to say by itself. If
    Mork sends that back, it does what `corrected` says."""
    quiet()
    spec = {"then": corrected} if corrected else {}
    tell(seat, step, run=in_clone(run), outcome=outcome, hand=HAND, reply=reply, **spec)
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


def rounds():
    """The rounds of the card's review, once one is asked."""
    made = [c["review"]["rounds"] for c in entities("card") if c["id"] == REVIEW]
    return made[0] if made else []


def round_asked(n):
    """Waits until its foreman was asked for that round and has ended the turn."""
    wait(f"round {n}", lambda: len(rounds()) == n and rounds()[-1].get("asked"))
    begun(FOREMAN)


def work():
    """Every job in order, with what it was for."""
    jobs = [json.loads(d) for (d,) in rows("select data from jobs order by rowid")]
    return [((j.get("purpose") or {"purpose": j["kind"]})["purpose"], j) for j in jobs]


def finding(name, file, summary, proof, **beside):
    """The commands by which its author writes a finding: what it says, and what stands beside that."""
    at, said = f"{FOUND}/new/{name}", f"file: {file}\nline: 1\nsummary: {summary}\n\n{proof}\n"
    files = {"finding.md": said, **{n.replace("_", "."): text for n, text in beside.items()}}
    return [f"mkdir -p {at}", *(f"printf %s '{text}' > {at}/{n}" for n, text in files.items())]


def found():
    """What Mork's record of the review has of each author's finding; each has one here."""
    made = [c["review"].get("registry", {}).get("entries", []) for c in entities("card") if c["id"] == REVIEW]
    return {e["by"]: e for e in made[0]}


def holds(seat, at):
    """What a finding's folder in the seat's clone holds: each file with its digest, and those that can be run."""
    return inside(seat, "sh", "-c", f"cd {CLONE}/{FOUND}/{at} && find . -type f | sort | xargs sha256sum"
                                    " && find . -type f -perm /111")[1]


def numbers(seat):
    """The findings in the seat's clone."""
    return sorted(inside(seat, "ls", f"{CLONE}/{FOUND}/existing")[1].split())


def counted(kind, head):
    """How many results of that kind the journal has for the commit."""
    return len([r for r in results(kind) if r["head"] == head])


def results(kind):
    """What Mork's journal says of what ended or happened so."""
    return [json.loads(d) for (d,) in rows("select data from events where kind = ? order by seq", kind)]


def asked(headline):
    """Mork's own requests to the builder under that headline."""
    return [m for m in messages("") if m["headline"] == headline and m["from"] == "engine"]


def prepare():
    checks = f"checks = '{CHECKS}'"
    alone = f'{SEATS}[seats.builder]\nwall = "none"\n[seats.review-foreman]\nwall = "none"\n{SOLO_PROJECT}{BACKED_UP}\n'
    lay_out("", f'install = "sh tools/install.sh"\n{checks}\n{BACKED_UP}', alone,
            ["A full card.", "Another full card.", "A visual full card."],
            own="", test="sh tools/test.sh")
    host_project(["A full card on the host."])
    git("init", "-q", "--bare", SOLO_SPARE)
    git("remote", "add", "spare", SOLO_SPARE, at="solo")
    # The host's own seats run the stand-in too, by the Node of the containers' image. Mork finds it beside itself.
    here = os.path.dirname(os.path.realpath(__file__))
    os.makedirs(f"{ROOT}/lib")
    shutil.copy(f"{here}/steps.js", f"{ROOT}/lib/")
    write(f"{ROOT}/bin/claude", open(f"{here}/claude").read().replace("/usr/bin/env node", f"{ROOT}/node", 1))
    os.chmod(f"{ROOT}/bin/claude", 0o755)
    write(f"{ROOT}/repo/.gitignore", "node_modules/\n")
    os.makedirs(f"{ROOT}/repo/tools")
    for name, does in COMMANDS.items():
        write(f"{ROOT}/repo/tools/{name}.sh", COMMAND % {"planted": PLANTED, "name": name, "does": does})
    git("add", "-A")
    git("commit", "-qm", "Add the project's commands")
    git("init", "-q", "--bare", SPARE)
    git("remote", "add", "spare", SPARE)
    sign_in("demo-access-1")
    # What the project's orchestrator would put beside the card, with a link that must not lead out of it.
    os.makedirs(f"{HOME}/work/{CARD}/notes")
    write(f"{HOME}/work/{CARD}/notes/brief.md", "Begin with one.txt.\n")
    os.symlink(f"{ROOT}/mork.toml", f"{HOME}/work/{CARD}/settings")


def cloning():
    scene("1. The builder's container has the card's one clone")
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
    scene("2. The checkout is opened for the build only as Mork left it")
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
    scene("3. A clean commit is taken into Mork's own repository, and nothing else")
    refused = "Commit your changes"
    seen = len(asked(refused))
    ends("one", "built", [*PLANTING, "echo one > one.txt", "git add one.txt", "git commit -qm One",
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
    scene("4. A researcher has a clone of its own, and nothing it writes there is the card's")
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
    scene("5. A newer base comes in as a commit, and no file moves")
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
    scene("6. A container that Docker lost is replaced on `resume`, from the last commit taken")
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
    scene("7. The last commit is checked and tested in its builder's clone, and a file that a run leaves there voids it")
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
    round_asked(1)
    common.PLACES[FOREMAN] = REVIEW
    check("the review's round, which began beside the suite in a container of its own, stays open",
          rounds()[0]["commit"] == head == there("rev-parse", "HEAD", seat=FOREMAN) and not rounds()[0].get("verdict"))


def joining():
    scene("8. The checks outlive their Mini-Mork, and a base that moves meanwhile comes back to the builder")
    ends("ignored", "built", ['touch "$HOME/hold-checks"', "echo report.txt >> .gitignore", "git add .gitignore",
                              "git commit -qm 'Ignore the report'"], review=2.0)
    head = there("rev-parse", "HEAD")
    under_way("checks", head)
    tip = move_base("newest.txt")
    kill_mini(BUILDER)
    release("checks")
    told = wait("the request to join the base", lambda: asked("Join the base"))
    idle(BUILDER)
    check("it is asked to merge the newer base, which its clone has beside its branch",
          len(told) == 1 and tip in told[0]["text"] and there("rev-parse", "refs/remotes/origin/master") == tip,
          told[0]["text"])
    check("the checks, whose Mini-Mork was killed while they ran, ran once and count once",
          noted().count(f"checks {head}") == 1 == counted("checks.result", head), noted())
    check("Mork merged nothing there, and no suite ran", noted()[-1] == f"checks {head}"
          and there("rev-parse", "HEAD") == head and there("status", "--porcelain") == "", noted()[-1])
    return tip


def ours(text):
    """A line for the stand-in, fit for a shell's single quotes."""
    return text.replace("'", "\\u0027")


def passing(tip):
    scene("9. The next round begins beside the suite, which ends while Mork is away, and what passes is tied to one"
          " commit, image and command")
    ends("joined", "built", ['touch "$HOME/hold-test"', "git merge -q --no-edit origin/master"], review=2.0)
    head = there("rev-parse", "HEAD")
    under_way("test", head)
    round_asked(2)
    check("while the suite runs, the review's foreman is asked for a round, in a clone of its own at that commit",
          noted()[-1] == f"test {head}" and rounds()[1]["commit"] == head == there("rev-parse", "HEAD", seat=FOREMAN)
          and there("branch", "--show-current", seat=FOREMAN) == "" and container(FOREMAN)["id"] != container(BUILDER)["id"],
          there("status", "-sb", seat=FOREMAN))
    first = prompts(FOREMAN, 0)[0]
    check("nothing was installed in it, and its first turn is told so and given the project's commands",
          not noted(FOREMAN) and "Mork installed nothing in your clone" in first
          and all(f"`{cmd}`" in first for cmd in ("sh tools/install.sh", CHECKS, "sh tools/test.sh")))
    tell(BUILDER, "meanwhile", outcome="working")
    sent = time.time() * 1000
    suites = lambda: [j for what, j in work() if what == "train-run"]
    before, requests = len(suites()), len(turns(FOREMAN))
    during = ends_without_mork(suites()[-1], lambda: release("test"))
    did(BUILDER, "meanwhile")
    check("Mork was killed during the suite, which ended without it: it ran once and counts once",
          during and noted().count(f"test {head}") == 1 == counted("suite.result", head) and len(suites()) == before,
          (noted(), len(suites()) - before))
    check("and the round isn't asked again", len(rounds()) == 2 and len(turns(FOREMAN)) == requests,
          len(turns(FOREMAN)) - requests)
    image = docker("image", "inspect", "--format", "{{.Id}}", IMAGE).stdout.strip()
    check("the commit is the one taken, with the newest base",
          head == card()["head"] == mirrored(TAKEN) and there("merge-base", head, tip) == tip)
    of = lambda kind: [(r["head"], r["image"], r["command"]) for r in results(kind)]
    check("the journal ties the checks of three commits, and the one suite that counts, to one image and their commands",
          len({at for at, _, _ in of("checks.result")}) == 3
          and {(i, c) for _, i, c in of("checks.result")} == {(image, CHECKS)}
          and of("suite.result") == [(head, image, "sh tools/test.sh")], of("checks.result") + of("suite.result"))
    ran, turn = suites()[-1], turns(BUILDER)[-1]
    check("a message sent to the builder during the suite waited for its end",
          sent < ran["settled_ms"] <= turn["spec"]["created_ms"], (sent, ran["settled_ms"], turn["spec"]["created_ms"]))
    return head


def failing(head):
    scene("10. A round fails: each finding is a folder that its author alone changes, and nothing else leaves a clone")
    proof = f"Run `sh {FOUND}/existing/<n>/index.sh` from the root: it exits 1."
    looks = {
        REVIEWER: [*finding("text", "one.txt", "one.txt has the wrong word", proof, index_sh=SCRIPT, wanted="fixed\n"),
                   f"chmod +x {FOUND}/new/text/index.sh", f"! sh {FOUND}/new/text/index.sh",
                   "echo mine > node_modules/mine", *PLANTING, "echo theirs > theirs.txt", "git add theirs.txt",
                   "git commit -qm Theirs", "echo loose > loose.txt", "echo more >> README.md"],
        SECOND: finding("text", "README.md", "README.md is short", "Reading it settles this: it must name one.txt."),
    }
    held = {REVIEWER: {"records": 1, "until": "go"}, SECOND: {}}
    task = lambda seat: "Read the change.\n" + ours(line(seat, "look", run=in_clone(looks[seat]), outcome="review-fail",
                                                         **held[seat]))
    ends("spawn", "working", [f"mork ctl spawn {REVIEW} reviewer '{task(seat)}' --topic {t} --difficulty {t}=2.0"
                              for seat, t in ((REVIEWER, "correctness"), (SECOND, "integrity"))], seat=FOREMAN)
    begun(SECOND)
    wait("the first reviewer to have written its finding", lambda: log(REVIEWER, "wrote", "look"))
    during = ends_without_mork(turns(REVIEWER)[-1], lambda: inside(REVIEWER, "sh", "-c", 'touch "$HOME/demo/go"'))
    for seat in (REVIEWER, SECOND):
        did(seat, "look")
        common.PLACES[seat] = f"{seat}/dm"
    quiet()
    brought = [r for r in results("review.collected") if r["by"] == "reviewer-1"]
    told = [m["text"] for m in messages("")
            if m["place"] == REVIEW and m["to"] == "foreman" and m["from"] == {"agent": REVIEWER}]
    check("Mork was killed during a reviewer's turn, which ended without it: one launch, one report, and its finding taken"
          " once", during and len(log(REVIEWER, "launch")) == len(turns(REVIEWER)) == len(brought) == len(told) == 1
          and len(found()["reviewer-1"]["versions"]) == 1, (len(log(REVIEWER, "launch")), brought, told))
    wrong, theirs = [r for r in log(REVIEWER, "ran") if r["code"]], there("rev-parse", "HEAD", seat=REVIEWER)
    check("each reviewer has a clone of its own, made at the same commit, where one runs its proof and commits",
          not wrong and there("rev-parse", "HEAD~1", seat=REVIEWER) == head == there("rev-parse", "HEAD", seat=SECOND)
          and len({container(s)["id"] for s in common.PLACES}) == 4, wrong)
    first, second = (found()[name]["n"] for name in ("reviewer-1", "reviewer-2"))
    wrote = holds(REVIEWER, "new/text")
    check("their folders of one name have a number each, and the foreman's clone has both as they were written",
          {first, second} == {1, 2} and holds(FOREMAN, f"existing/{first}") == wrote != holds(SECOND, "new/text")
          == holds(FOREMAN, f"existing/{second}") and wrote.endswith("./index.sh"), wrote)
    more = line(REVIEWER, "complete", outcome="review-fail", run=in_clone([
        f"echo 'The word in wanted must be all of one.txt.' >> {FOUND}/existing/{first}/finding.md"]))
    ask = f"mork ctl say {REVIEWER}/dm --to reviewer-1 --kind request --text 'Say what a fix must do.\n{ours(more)}'"
    ends("early", "review-fail", [f"echo Mine. >> {FOUND}/existing/{first}/finding.md", *finding(
        "1", "two.txt", "two.txt has one line", "Reading it settles this: it must have two.")], seat=FOREMAN,
         accepted=[str(first), "new/1", "9"], fix_difficulty="backend=2.0",
         corrected={"name": "ask", "run": in_clone([ask]), "outcome": "working"})
    said = [r["reason"] for r in results("reply.refused")][-1]
    check("a verdict that accepts a finding its foreman changed comes back whole, and says whose it is",
          f"`accepted` names `{first}`: you changed your copy of it (`finding.md`), and only reviewer-1 changes it" in said
          and "`accepted` names `9`: no finding has that number" in said and "foreman" not in found(), said)
    did(FOREMAN, "ask")
    did(REVIEWER, "complete")
    quiet()
    completed = holds(REVIEWER, f"existing/{first}")
    check("its author completes it under the same number, and the foreman has that version",
          found()["reviewer-1"]["n"] == first and len(found()["reviewer-1"]["versions"]) == 2
          and holds(FOREMAN, f"existing/{first}") == completed != wrote, found()["reviewer-1"])
    ends("fail", "review-fail", seat=FOREMAN, accepted=[f"#{first}", "new/1"], fix_difficulty="backend=2.0")
    told = wait("the findings", lambda: [m for m in messages("one.txt has the wrong word") if m["place"] == CARD])
    idle(BUILDER)
    own = found()["foreman"]["n"]
    check("the builder is told the two that the verdict accepts, once, with their proofs",
          own == 3 and len(told) == 1 and told[0]["to"] == "builder" and "must be all of one.txt." in told[0]["text"]
          and "it must have two." in told[0]["text"] and "README.md is short" not in told[0]["text"], told[0]["text"])
    check("and its clone has their folders alone, the reviewer's as completed",
          numbers(BUILDER) == [str(first), str(own)] and holds(BUILDER, f"existing/{first}") == completed, numbers(BUILDER))
    kept = os.listdir(f"{HOME}/findings/{REVIEW}")
    check("the host keeps each version once, and nothing of the turns that brought them", len(kept) == 4
          and not [n for _, _, names in os.walk(f"{HOME}/jobs") for n in names if n == "findings.pack"], kept)
    check("the reviewer's commit is in no other clone and not in Mork's repository",
          mirrored(f"{theirs}^{{commit}}") is None and mirrored(TAKEN) == head == there("rev-parse", "HEAD")
          and all(there("cat-file", "-e", theirs, seat=s).startswith("exit") for s in (BUILDER, FOREMAN)), theirs)
    return theirs, first, own, completed


def correcting(head, theirs, first, own, completed):
    scene("11. The correction is reviewed in the same clones, made again for it, by the proof that its builder ran")
    boxes = [container(s)["id"] for s in (FOREMAN, REVIEWER)]
    proof = f"sh {FOUND}/existing/{first}/index.sh"
    ends("fix", "built", [f"! {proof}", "echo fixed > one.txt", proof, "echo too >> two.txt", *bringing(lambda hook: PLANTED),
                          "git commit -qam 'Fix both files and bring hooks'"], review=2.0)
    round_asked(3)
    fixed = there("rev-parse", "HEAD")
    seen = lambda seat: (there("rev-parse", "HEAD", seat=seat), there("rev-parse", "refs/rounds/2", seat=seat))
    check("the foreman's clone moved to the new commit before the round was asked, with the last round beside it",
          rounds()[-1]["commit"] == fixed == card()["head"] and seen(FOREMAN) == (fixed, head), seen(FOREMAN))
    check("and has every finding again, the one that no verdict accepted too", numbers(FOREMAN) == ["1", "2", "3"],
          numbers(FOREMAN))
    again = line(REVIEWER, "again", outcome="review-pass", run=in_clone([proof, f"mork ctl resolve {REVIEW} {first}"]))
    ends("call", "working", [f"mork ctl say {REVIEWER}/dm --to reviewer-1 --kind request --text 'Check the fix.\n"
                             f"{ours(again)}'"], seat=FOREMAN)
    did(REVIEWER, "again")
    wrong = [r for r in log(REVIEWER, "ran", "again") if r["code"]]
    check("so did the reviewer's, with its own finding alone, as the builder had it, whose proof passes on the fix",
          not wrong and seen(REVIEWER) == (fixed, head) and numbers(REVIEWER) == [str(first)]
          and holds(REVIEWER, f"existing/{first}") == completed == holds(BUILDER, f"existing/{first}"),
          wrong or seen(REVIEWER))
    left = inside(REVIEWER, "sh", "-c", f"cd {CLONE} && cat node_modules/mine && ls -d theirs.txt loose.txt .git/hooks")[1]
    check("what Git ignores stayed too; its commit, files, changes, hooks and settings are gone",
          left.startswith("mine\n") and left.count("No such file") == 3
          and there("status", "--porcelain", seat=REVIEWER) == "" and there("cat-file", "-e", theirs, seat=REVIEWER).startswith("exit")
          and there("config", "core.fsmonitor", seat=REVIEWER).startswith("exit"), left)
    check("both in the containers they had", boxes == [container(s)["id"] for s in (FOREMAN, REVIEWER)])
    return fixed, own


def hook_in(at, does):
    write(at, f"#!/bin/sh\n{does}\n")
    os.chmod(at, 0o755)


def follows(repo, does):
    """Has a project's checkout run the hooks that a landed commit brings, and a file-system monitor that `does` this."""
    git("config", "core.hooksPath", TRACKED, at=repo)
    hook_in(f"{ROOT}/{repo}/.git/monitor", does)
    git("config", "core.fsmonitor", f"{ROOT}/{repo}/.git/monitor", at=repo)


def landing(fixed, own):
    scene("12. What passed lands and is backed up at the second try, and what the builder's clone still held is kept")
    wait("the suite on the fix", lambda: results("suite.result")[-1]["head"] == fixed)
    quiet()
    # Mork's look at the clone after the last turn has Git lock the files that this commit needs.
    wait("Mork's own work to end", lambda: all(j.get("settled") for _, j in work()))
    inside(BUILDER, "sh", "-c", f"cd {CLONE} && echo late > late.txt && git add late.txt && git commit -qm Late"
                                " && echo loose > loose.txt && echo note > .git/mork/handoff/note.md")
    late = there("rev-parse", "HEAD")
    follows("repo", PLANTED)
    # The backup takes nothing at the first try.
    hook_in(f"{SPARE}/hooks/pre-receive", f"test -e {ROOT}/refused || {{ : > {ROOT}/refused; echo not yet >&2; exit 1; }}")
    hook_in(f"{SPARE}/hooks/post-receive", f": > {ROOT}/received")

    def passes():
        # Its own finding's fix is its to check.
        seen = f'test "$(wc -l < two.txt)" = 2 && mork ctl resolve {REVIEW} {own}'
        tell(FOREMAN, "pass", outcome="review-pass", run=in_clone([seen]))
        wait("the landing", lambda: card()["stage"] == "done")
        # The landing can remove the foreman's container and its log before we see the card is done.
        resolved = [r for r in results("review.resolved") if r["from"] == FOREMAN and not r["declined"]]
        return [r["n"] for r in resolved] == [own], resolved

    cleaned("the landing", passes)
    held = wait("the refused backup", lambda: [a for a in entities("ask") if a["open"] and a["kind"] == "held"])
    # None of these commands has Git set off a hook or the file-system monitor.
    check("the backup refuses the first push: the card has landed, an ask names the push, and nothing was set off",
          len(held) == 1 and "backup push" in held[0]["text"] and "not yet" in held[0]["text"]
          and git("rev-parse", "master") == fixed and not git("for-each-ref", at="spare.git")
          and not os.path.exists(MARK), held[0]["text"])
    ok, said = ctl("action.retry", held[0]["action"])
    wait("the backup", lambda: os.path.exists(f"{ROOT}/received"))
    wait("the ask to close", lambda: not any(a["open"] and a["kind"] == "held" for a in entities("ask")))
    check("a retry brings it there", ok, said)
    backup = lambda: git("rev-parse", "--verify", "-q", "master", at="spare.git")
    check("the project's checkout and its backup have the commit that was checked, tested and reviewed",
          git("rev-parse", "master") == fixed == backup() and open(f"{ROOT}/repo/one.txt").read() == "fixed\n"
          and open(f"{ROOT}/repo/two.txt").read() == "two\ntoo\n", (git("rev-parse", "master"), fixed))
    brought = sorted(os.listdir(f"{ROOT}/repo/{TRACKED}"))
    check("that commit brought the hooks that the checkout is set to run",
          brought == sorted(BROUGHT) and git("config", "core.hooksPath") == TRACKED, brought)
    kept = {}
    for at, _, names in os.walk(f"{HOME}/records/demo/handoffs"):
        kept |= {n: f"{at}/{n}" for n in names}
    says = lambda name: open(kept[name], errors="replace").read() if name in kept else ""
    commits = subprocess.run(["git", "-C", MIRROR, "bundle", "list-heads", kept.get("commits.bundle", "")],
                             env=environment(), text=True, capture_output=True).stdout
    check("the records have the builder's handoff, commit and loose file, and nothing of the review's clones",
          says("note.md") == "note\n" and late in commits and "+loose" in says("changes.patch")
          and "theirs" not in says("changes.patch") and "index.sh" not in kept, sorted(kept))
    elsewhere = [(what, common.apart(what, j)) for what, j in work() if not j["spec"].get("container")]
    check(f"of all {len(work())} jobs of the three cards, turns or not, four ran in no seat's container: the candidates,"
          " which Git made in containers of their own", elsewhere == [("candidate", True)] * 4, elsewhere)
    check("nothing of those containers is left", within("them to go", lambda: not common.candidates_left()),
          common.candidates_left())
    check("no hook, setting, command or program of a clone or of the checkout was set off on the host",
          not os.path.exists(MARK))


def solo():
    scene("13. In a project without the section a card lands from the host, and the hooks that it brings run")
    builder, clone = f"{SOLO}/builder", f"{HOME}/clones/{SOLO}"
    this = lambda: next(c for c in entities("card") if c["id"] == SOLO)
    asked_there = lambda headline: [m for m in asked(headline) if m["place"] == SOLO]

    def takes(seat, step, outcome, run=(), **reply):
        idle(seat)
        tell(seat, step, run=[f"cd {clone} && {c}" for c in run], outcome=outcome, hand=HAND, reply=reply)

    ok, said = ctl("start", SOLO, "--mode", "full", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    wait("its builder's first turn", lambda: turns(builder))
    takes(builder, "outline", "brief-ready", [f"{BIN} ctl deliverables {SOLO} {OUTLINE[0]}"], handoff="Begin.")
    wait("the outline's approval to be asked",
         lambda: any(a["open"] and a["kind"] == "approve-brief" and a["place"] == SOLO for a in entities("ask")))
    ok, said = ctl("approve", SOLO)
    if not ok:
        raise RuntimeError(f"approve: {said}")
    wait("the planning turn", lambda: asked_there("Plan the next deliverable"))
    takes(builder, "plan", "brief-ready")
    wait("the request to build", lambda: asked_there("Build it"))
    takes(builder, "one", "built", ["echo one > one.txt", "git add one.txt", *bringing(lambda hook: f": > {ROOT}/solo-ran-{hook}"),
                                    "git commit -qm One"], review=2.0)
    review = lambda: [c for c in entities("card") if c["mode"] == "review" and c["branch"] == this()["branch"]
                      and c["project"] == "solo"]
    wait("its review's round", lambda: review()[0]["review"]["rounds"][-1].get("asked"))
    head = this()["head"]
    follows("solo", f": > {ROOT}/solo-ran-fsmonitor")
    takes(f"{review()[0]['id']}/foreman", "pass", "review-pass")
    wait("its landing", lambda: this()["stage"] == "done")
    wait("its backup", lambda: git("for-each-ref", at="solo-spare.git"))
    tips = git("rev-parse", "master", at="solo"), git("rev-parse", "master", at="solo-spare.git")
    check("its checkout and its backup have the commit", tips == (head, head), tips)
    ran = [hook for hook in (*BROUGHT, "fsmonitor") if os.path.exists(f"{ROOT}/solo-ran-{hook}")]
    check("the landing and the backup push set off the hooks it brought and the checkout's file-system monitor, as ever",
          {"post-merge", "pre-push", "reference-transaction", "fsmonitor"} <= set(ran), ran)
    check("and none of its seats had a container", len(turns(builder)) > 2
          and not [j["id"] for j in turns() if j["owner"].startswith((SOLO, "branch-solo")) and j["spec"].get("container")])
    check("the hooks of the project with containers still have set nothing off", not os.path.exists(MARK))


def visual():
    scene("14. A visual full card runs in containers with attachments, operator approvals, brief, toggles and rerun")
    cid, seat, rev = "demo-3", "demo-3/builder", "branch-demo-demo-3"
    foreman = f"{rev}/foreman"
    ref1, ref2 = f"{ROOT}/reference.txt", f"{ROOT}/reference-2.txt"
    write(ref1, "reference-v1\n")
    write(ref2, "reference-v2\n")
    this = lambda: next(c for c in entities("card") if c["id"] == cid)
    msgs = lambda headline: [m for m in messages("") if m["place"] == cid and m["headline"] == headline
                             and m["from"] == "engine"]
    open_brief = lambda: [a for a in entities("ask") if a["open"] and a["place"] == cid
                          and a["kind"] == "approve-brief"]

    def take(name, outcome, run=(), **reply):
        idle(seat)
        tell(seat, name, run=in_clone(run), outcome=outcome, hand=HAND, reply=reply)
        did(seat, name)
        wrong = [r for r in log(seat, "ran", name) if r["code"] != 0]
        if wrong:
            raise RuntimeError(f"{seat}'s step {name}: {wrong}")

    def check_ref(target, name, want, label):
        at = f"/run/mork/attachments/{cid}"
        code, text = inside(target, "cat", f"{at}/files/{name}")
        lst = inside(target, "cat", f"{at}/list.txt")
        ro = inside(target, "touch", f"{at}/files/nope")[0]
        check(label, code == 0 and text == want and lst[0] == 0 and name in lst[1] and ro != 0, (code, text, lst, ro))

    def require_operator(label):
        asks = wait(f"{cid}'s {label} approval", open_brief)
        check(f"{label}: approval stays unrouted for the operator", not asks[0].get("given"), asks[0])
        ok, said = ctl("--as", "orchestrator:demo", "approve", cid)
        check(f"{label}: orchestrator approve is refused", not ok, said)
        ok, said = ctl("approve", cid)
        check(f"{label}: operator approve succeeds", ok, said)

    ok, said = ctl("card.attach", cid, ref1)
    check("attaching a reference before start succeeds", ok, said)
    ok, said = ctl("start", cid, "--mode", "full", "--visual", "--difficulty", "2.0")
    check("a visual full card starts in containers", ok and this()["visual"] is True, said)
    begun(seat)
    check_ref(seat, "reference.txt", "reference-v1", "the builder container reads the attachment read-only")
    take("outline", "brief-ready", [f"mork ctl deliverables {cid} 'Part | Add visual.txt | backend=2.0'"],
         handoff="Read reference.txt.")
    require_operator("outline")
    ok, said = ctl("card.attach", cid, ref2)
    check("attachments are frozen after outline approval", not ok and "frozen" in said, said)
    wait("demo-3's planning turn", lambda: len(msgs("Plan the next deliverable")) == 1)
    idle(seat)
    check_ref(seat, "reference.txt", "reference-v1", "the planning session still reads the attachment read-only")
    take("plan", "brief-ready")
    asks = wait("demo-3's plan approval", open_brief)
    check("visual plan waits at brief with no Build it message",
          this()["stage"] == "brief" and not asks[0].get("given") and not msgs("Build it"), asks[0])
    ok, said = ctl("--as", "orchestrator:demo", "approve", cid)
    check("plan: orchestrator approve is refused", not ok, said)
    ok, said = ctl("approve", cid)
    check("plan: operator approve succeeds", ok, said)
    wait("demo-3's Build it", lambda: len(msgs("Build it")) == 1)
    idle(seat)
    check("demo-3 enters build", this()["stage"] == "build", this()["stage"])

    ok, said = ctl("brief", cid, "Check updated reference.")
    check("brief withdraws the visual card's approval", ok, said)
    wait("demo-3's replacement brief request", lambda: len(msgs("Agree the new plan")) == 1)
    idle(seat)
    ok, said = ctl("card.attach", cid, ref2)
    check("brief reopens attachments for updates", ok, said)
    wait("demo-3's attachment update", lambda: len(msgs("Attachments changed")) == 1)
    idle(seat)
    ok, said = ctl("visual", cid, "--off")
    check("visual --off works on a live container full card", ok and this().get("visual", False) is False, said)
    ok, said = ctl("visual", cid)
    check("visual turns back on on a live container full card", ok and this()["visual"] is True, said)
    wait("demo-3's visual approval request", lambda: len(msgs("Visual approval is on")) == 1)
    idle(seat)
    take("outline-2", "brief-ready", [f"mork ctl deliverables {cid} 'Part | Add visual.txt | backend=2.0'"],
         handoff="Read reference-2.txt.")
    require_operator("replacement outline")
    wait("demo-3's second planning turn", lambda: len(msgs("Plan the next deliverable")) == 2)
    idle(seat)
    take("plan-2", "brief-ready")
    asks = wait("demo-3's replacement plan approval", open_brief)
    check("replacement visual plan waits with no Continue the build message",
          this()["stage"] == "brief" and not asks[0].get("given") and not msgs("Continue the build"), asks[0])
    ok, said = ctl("--as", "orchestrator:demo", "approve", cid)
    check("replacement plan: orchestrator approve is refused", not ok, said)
    ok, said = ctl("approve", cid)
    check("replacement plan: operator approve succeeds", ok, said)
    wait("demo-3's Continue the build", lambda: len(msgs("Continue the build")) == 1)
    idle(seat)
    take("ship", "built", ["echo report.txt >> .gitignore", "git add .gitignore",
                           "echo visual > visual.txt", "git add visual.txt", "git commit -qm Visual"], review=2.0)
    rev_rounds = lambda: [c["review"]["rounds"] for c in entities("card") if c["id"] == rev]
    wait("demo-3's review round 1", lambda: (r := rev_rounds()) and r[0] and r[0][-1].get("asked"))
    begun(foreman)
    check_ref(foreman, "reference-2.txt", "reference-v2",
              "the linked review foreman's container reads the updated attachment read-only")

    left = lambda: [c for c in entities("container") if c["card"] in (cid, rev)]
    ok, said = ctl("close", cid, "visual exercise done")
    check("closing the visual card removes its containers",
          ok and within("demo-3's containers to go", lambda: not left()), said)
    before_turns = len(turns(seat))
    ok, said = ctl("start", cid, "--mode", "full", "--difficulty", "2.0")
    check("rerunning without --visual inherits visual mode",
          ok and this()["visual"] is True and this()["run"] == 2, said)
    wait("demo-3's rerun turn", lambda: len(turns(seat)) > before_turns)
    idle(seat)
    check_ref(seat, "reference-2.txt", "reference-v2",
              "the rerun builder container still reads the attached reference read-only")
    ok, said = ctl("close", cid, "rerun check done")
    check("closing the rerun removes its containers",
          ok and within("demo-3's rerun containers to go", lambda: not left()), said)


def run():
    prepare()
    start()
    common.PLACES.clear()
    common.PLACES[BUILDER] = CARD
    cloning()
    briefing()
    head = building()
    helping(head)
    tip = basing()
    losing(head, tip)
    voiding(tip)
    head = passing(joining())
    landing(*correcting(head, *failing(head)))
    solo()
    visual()


if __name__ == "__main__":
    play(run)
