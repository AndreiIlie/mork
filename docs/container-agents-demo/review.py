"""The branch review's scenario of docs/container-agents-demo.sh: one branch reviewed again and again, each seat in a
container of its own and the project's commands in one that is made for them alone.

usage: review.py <scratch folder> <image> <the other build's commit>, as common.py says.
"""

import contextlib
import os
import signal
import sqlite3
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import builder
import common
from builder import (
    CHECKS, CLONE, FOUND, HAND, MARK, MIRROR, PLANTED, begun, ends, finding, found, holds, in_clone, numbers, ours,
    results, round_asked, rounds, there, work,
)
from common import (
    HOME, IMAGE, ROOT, SEATS, check, cleaned, container, ctl, did, docker, ends_without_mork, entities, environment,
    git, host_project, inside, kill_main, kill_mini, lay_out, line, log, messages, play, prompts, run_inside, scene,
    sign_in, skip, start, stuck, tell, turns, wait, within, write,
)

BRANCH = "reader"
REVIEW = f"branch-demo-{BRANCH}"
FOREMAN, REVIEWER = f"{REVIEW}/foreman", f"{REVIEW}/reviewer-1"
VERIFY = f"{REVIEW}/verify"  # What the container of the project's commands is recorded under: no seat has this key.
SUITE = "sh tools/test.sh"
# Each command notes the commit it runs on, and goes on once its container's home has a file that lets it.
COMMAND = """set -e
%(planted)s
echo "%(name)s $(git rev-parse HEAD)" >> "$HOME/runs"
while ! test -e "$HOME/go-%(name)s"; do sleep 0.1; done
%(does)s
"""
# The suite leaves a file that Git sees, which is no fault in a clone made for it alone.
COMMANDS = {
    "install": "echo installed > node_modules/installed",
    "checks": 'test "$#" -eq 0 && git merge-base --is-ancestor origin/master HEAD',
    "test": "test -e node_modules/installed && echo passed > report.txt",
}
CONTAINER = f'container = {{ image = "{IMAGE}" }}'


def card(of=REVIEW):
    return next(c for c in entities("card") if c["id"] == of)


def candidate(of=REVIEW):
    """The commit that the review's candidate is, and its container, once that has a clone and nothing older is left."""
    vkey = f"{of}/verify"

    def ready():
        # A held run gives its candidate a new tag at once, while the container it was in is only removed a little later.
        made = [c for c in entities("container") if c["agent"] == vkey]
        tag = (card(of).get("landing") or {}).get("clone")  # None before the review has a candidate.
        fits = lambda c: tag and c["candidate"] == tag and c["phase"] == "live" and c.get("stands")
        return len(made) == 1 and fits(made[0]) and made

    box = common.wait(f"{of}'s verification container", ready)[0]
    return box["stands"], box


def let(*names, of=REVIEW):
    vkey = f"{of}/verify"
    for name in names:
        code, said = inside(vkey, "sh", "-c", f': > "$HOME/go-{name}"')
        if code:
            raise RuntimeError(f"{of} {name} can't go on: {said}")


def noted(of=REVIEW):
    code, text = inside(f"{of}/verify", "sh", "-c", 'cat "$HOME/runs"')
    return text.splitlines() if code == 0 else []


def under_way(name, commit, of=REVIEW):
    common.wait(f"{of} {name} to begin", lambda: noted(of)[-1:] == [f"{name} {commit}"])


def gone(box, patience=30, losing=True):
    """Whether nothing is left of a container, in Docker, its network, Mork's records or its folder."""
    left = lambda: (any(c["name"] == box["name"] for c in entities("container"))
                    or docker("container", "inspect", box["id"], ok=False).returncode == 0
                    or docker("network", "inspect", box["name"], ok=False).returncode == 0
                    or os.path.exists(f"{HOME}/containers/{box['name']}"))
    try:
        return bool(common.wait(f"{box['name']} to go", lambda: not left(), patience=patience, losing=losing))
    except TimeoutError as e:
        print(e)
        return False


def commit(at, branch, message, **files):
    """Commits the files to the branch of the project's checkout, whose own branch stays the base."""
    git("checkout", "-q", branch, at=at)
    for name, text in files.items():
        write(f"{ROOT}/{at}/{name}.txt", text)
    git("add", "-A", at=at)
    git("commit", "-qm", message, at=at)
    head = git("rev-parse", "HEAD", at=at)
    git("checkout", "-q", "master", at=at)
    return head


def review(project="demo", branch=BRANCH):
    ok, said = ctl("review.branch", project, branch, "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"review.branch {project} {branch}: {said}")


def held():
    """The words of the red ask that the review waits behind."""
    return wait("a red ask", stuck, losing=True)[0]


def resumed():
    ok, said = ctl("resume", REVIEW)
    wait("the ask to close", lambda: not stuck(), losing=True)
    return ok, said


def ruled(step, outcome, run=(), **reply):
    """The foreman's last turn of a run, whose containers may be gone before its log can be read."""
    common.quiet()
    tell(FOREMAN, step, run=in_clone(run), outcome=outcome, hand=HAND, reply=reply)
    wait("the review to end", lambda: card()["stage"] == "done")


def checked(step, outcome, run):
    """Has the foreman ask the reviewer to look once more, and waits for its verdict."""
    ask = ours(line(REVIEWER, step, outcome=outcome, run=in_clone(run)))
    ends(f"ask-{step}", "working", [f"mork ctl say {REVIEWER}/dm --to reviewer-1 --kind request --text 'Look again.\n"
                                    f"{ask}'"], seat=FOREMAN)
    did(REVIEWER, step)
    common.PLACES[REVIEWER] = f"{REVIEWER}/dm"
    wrong = [r for r in log(REVIEWER, "ran", step) if r["code"]]
    if wrong:
        raise RuntimeError(f"{REVIEWER}'s step {step}: {wrong}")


def kept():
    """The versions of findings that the host has of the review."""
    at = f"{HOME}/findings/{REVIEW}"
    return sorted(os.listdir(at)) if os.path.isdir(at) else []


def a_day_passes():
    """Has Mork do its daily clean-up as it starts."""
    kill_main()
    db = sqlite3.connect(f"{HOME}/state.db")
    db.execute("insert or replace into meta (key, value) values ('last_prune', '1')")
    db.commit()
    db.close()
    start()
    read = lambda: common.rows("select value from meta where key = 'last_prune'")[0][0]
    wait("the clean-up", lambda: read() != "1")
    # Mork notes the day before it cleans up, and answers nothing until it has.
    common.ready()


def prepare():
    # Two more projects with containers: one whose reviews would need the host's own files, and one with a suite alone.
    more = "\n".join(f"""[projects.{name}]
repo = "{ROOT}/{at}"
test = "true"
{CONTAINER}
board = {{ kind = "markdown", path = "{ROOT}/solo-board" }}
{own}""" for name, at, own in (("copied", "copied", 'copy = ["settings.local"]'), ("bare", "solo", "")))
    lay_out("", f"install = \"sh tools/install.sh\"\nchecks = '{CHECKS}'",
            f'{SEATS}[seats.review-foreman]\nwall = "none"\n{more}', ["Not started."], own="", test=SUITE)
    host_project(["Not started."])
    git("init", "-q", "-b", "master", f"{ROOT}/copied")
    write(f"{ROOT}/repo/.gitignore", "node_modules/\n")
    os.makedirs(f"{ROOT}/repo/tools")
    for name, does in COMMANDS.items():
        write(f"{ROOT}/repo/tools/{name}.sh", COMMAND % {"planted": PLANTED, "name": name, "does": does})
    git("add", "-A")
    git("commit", "-qm", "Add the project's commands")
    git("branch", BRANCH)
    git("branch", BRANCH, at="solo")
    sign_in("demo-access-1")


def refusals():
    scene("1. A review that would need files of the host's checkout is refused, and nothing is made")
    made = lambda: common.rows("select kind, id from entities where kind in ('card', 'agent', 'container')")
    ok, said = ctl("review.branch", "copied", "any", "--difficulty", "2.0")
    check("a branch of a project that copies files of the host's checkout", not ok and "`copy`" in said and not made(),
          said)


def verifying():
    scene("2. The branch, merged with the newer base, is verified in a container that no seat has")
    head = commit("repo", BRANCH, "Add one.txt", one="one\n", two="two\n")
    base = commit("repo", "master", "Move the base", base="newer\n")
    review()
    at, box = candidate()
    under_way("install", at)
    seen = {ref: there("rev-parse", ref, seat=VERIFY) for ref in ("HEAD^1", "HEAD^2", "origin/master")}
    check("its clone stands at the candidate, which has the branch's commit and the base's",
          there("rev-parse", "HEAD", seat=VERIFY) == at and {seen["HEAD^1"], seen["HEAD^2"]} == {head, base}
          and seen["origin/master"] == base, seen)
    check("it is on the branch, clean, with the dependencies that the image brings",
          there("branch", "--show-current", seat=VERIFY) == BRANCH and there("status", "--porcelain", seat=VERIFY) == ""
          and inside(VERIFY, "cat", f"{CLONE}/node_modules/kept")[0] == 0, there("status", "-sb", seat=VERIFY))
    check("no seat has it, and it was handed no login", all(a["key"] != VERIFY for a in entities("agent"))
          and inside(VERIFY, "ls", "/run/mork/login")[0] != 0, inside(VERIFY, "ls", "-A", "/run/mork")[1])
    asked = run_inside(VERIFY, "mork", "ctl", "status")
    check("what it asks Mork is refused", asked.returncode != 0 and "no longer in use" in asked.stdout + asked.stderr,
          (asked.stdout + asked.stderr).strip())
    mounts = [m["Source"] for m in docker_mounts(box)]
    check("no checkout or clone of the host's is in it",
          not [m for m in mounts if m.startswith(tuple(f"{at}/" for at in (f"{ROOT}/repo", f"{HOME}/clones",
                                                                         f"{HOME}/trains", MIRROR)))], mounts)
    let("install")
    under_way("checks", at)
    check("no review round is asked before the checks passed", not rounds() and not turns(FOREMAN))
    kill_mini(VERIFY)
    let("checks")
    under_way("test", at)
    round_asked(1)
    common.PLACES[FOREMAN] = REVIEW
    ran = [f"{name} {at}" for name in ("install", "checks", "install", "test")]
    check("the checks and the suite ran on that commit, each once and after an install, though the container's Mini-Mork"
          " was killed during the checks", noted() == ran, noted())
    check("the round began beside the suite, in a container and a clone of the foreman's own, with nothing installed",
          there("rev-parse", "HEAD", seat=FOREMAN) == at and container(FOREMAN)["id"] != box["id"]
          and inside(FOREMAN, "ls", f"{CLONE}/node_modules")[1] == "kept")
    suites = lambda: [j for what, j in work() if what == "train-run" and j["purpose"].get("test")]
    during = ends_without_mork(suites()[-1], lambda: let("test"))
    wait("the suite's result", lambda: results("suite.result"))
    check("Mork was killed during the suite, which ended without it: it ran once and counts once",
          during and len(suites()) == len(results("suite.result")) == 1, len(suites()))
    check("the container went with the suite's end, while the round is still open",
          gone(box) and not rounds()[0].get("verdict") and container(FOREMAN)["phase"] == "live")
    image = docker("image", "inspect", "--format", "{{.Id}}", IMAGE).stdout.strip()
    tied = [(r["image"], r["command"]) for r in results("checks.result") + results("suite.result")]
    check("the journal ties both results to the commit, the image and the commands",
          tied == [(image, CHECKS), (image, SUITE)] and results("checks.result")[0]["head"] == at
          == results("suite.result")[0]["commit"], tied)
    said = [m["text"] for m in messages("its verification container") if m["place"] == REVIEW]
    check("and so does the review's room", len(said) == 2 and all(at in t and image in t for t in said), said)
    return at


def docker_mounts(box):
    return common.inspect(box["id"])["Mounts"]


def failing():
    scene("3. The review fails and ends: its containers go, and its findings stay on the host")
    look = finding("text", "one.txt", "one.txt has the wrong word", f"Run `sh {FOUND}/existing/<n>/index.sh`.",
                   index_sh=builder.SCRIPT, wanted="fixed\n")
    # Each new session of the reviewer is told this first task again: what it does once comes in a message of its own.
    ends("spawn", "working", [f"mork ctl spawn {REVIEW} reviewer 'Read the change.' --topic correctness"
                              " --difficulty correctness=2.0"], seat=FOREMAN)
    begun(REVIEWER)
    checked("look", "review-fail", look)
    common.quiet()
    n = found()["reviewer-1"]["n"]
    wrote = holds(REVIEWER, "new/text")
    check("the reviewer's finding, in a clone of its own, has a number and is in the foreman's clone",
          n == 1 and holds(FOREMAN, f"existing/{n}") == wrote, wrote)
    own = finding("lines", "two.txt", "two.txt has one line", "Reading it settles this: it must have two.")

    def fails():
        ruled("fail", "review-fail", own, accepted=[str(n), "new/lines"])
        return len(found()) == 2, found()

    cleaned("the failed review's end", fails)
    check("the foreman's own is numbered after it", found()["foreman"]["n"] == 2, found()["foreman"])
    told = [m["text"] for m in messages("one.txt has the wrong word") if m["to"] == "operator"]
    check("the operator is told both, once", len(told) == 1 and "two.txt has one line" in told[0], told)
    before = kept()
    a_day_passes()
    check("the daily clean-up leaves the folders of findings that nobody settled", len(before) == 2 and kept() == before,
          kept())
    return wrote


def distrusting(wrote):
    scene("4. The next review keeps seats and findings; a run that can't be trusted or is lost waits for `resume`")
    commit("repo", BRANCH, "Correct one.txt", one="fixed\n")
    common.PLACES.clear()
    review()
    at, box = candidate()
    let("install")
    under_way("checks", at)
    inside(VERIFY, "sh", "-c", f"echo more >> {CLONE}/README.md")
    let("checks")
    words = held()
    check("a run that changed a tracked file is discarded behind a red ask, which names the commit and the command",
          "discarded" in words and "its verification container" in words and at in words and CHECKS in words, words)
    check("its checks count for nothing, no round is asked, and its container goes",
          results("checks.result")[-1]["result"] == "void" and len(rounds()) == 1 and gone(box),
          results("checks.result")[-1])
    ok, said = resumed()
    again, second = candidate()
    under_way("install", at)
    check("`resume` runs it in a new container, at the same commit and clean",
          ok and again == at and second["name"] != box["name"] and noted() == [f"install {at}"]
          and there("status", "--porcelain", seat=VERIFY) == "", said)
    let("install", "checks")
    under_way("test", at)
    round_asked(2)
    common.PLACES[FOREMAN] = REVIEW
    check("the foreman, in a new container and session, has both findings as they were written",
          not log(FOREMAN, "launch")[0]["resumed"] and numbers(FOREMAN) == ["1", "2"]
          and holds(FOREMAN, "existing/1") == wrote, numbers(FOREMAN))
    docker("rm", "-f", second["id"])
    words = held()
    check("a container that Docker lost during the suite holds the review too", REVIEW in words and "resume" in words,
          words)
    ok, said = resumed()
    third = candidate()[1]
    let("install")
    under_way("test", at)
    check("`resume` runs the suite alone in another one, and the round isn't asked again",
          ok and third["name"] not in (box["name"], second["name"])
          and noted() == [f"install {at}", f"test {at}"] and len(rounds()) == 2, noted())
    check("nothing is left of the lost one", gone(second))
    checked("fixed", "review-pass", [f"sh {FOUND}/existing/1/index.sh", f"mork ctl resolve {REVIEW} 1"])
    check("the reviewer of before checks its finding's fix, in a new container of its own, with its original task",
          [r["n"] for r in results("review.resolved")] == [1] and numbers(REVIEWER) == ["1"]
          and "Read the change." in prompts(REVIEWER, 0)[-1], numbers(REVIEWER))
    return at, third


def superseding(old, box):
    scene("5. A new commit during the review is verified afresh, and the seats' containers stay")
    seats = {s: container(s)["id"] for s in (FOREMAN, REVIEWER)}
    commit("repo", BRANCH, "Add three.txt", three="three\n")
    review()
    wait("the old container to go", lambda: all(c["name"] != box["name"] for c in entities("container")))
    at, new = candidate()
    check("the round is superseded, and the old commit's container went with its suite",
          rounds()[1]["verdict"] == "superseded" and gone(box) and at != old and new["name"] != box["name"],
          rounds()[1]["verdict"])
    let("install", "checks", "test")
    round_asked(3)
    check("the next round is asked at the new commit, in the containers the seats had",
          there("rev-parse", "HEAD", seat=FOREMAN) == at and seats == {s: container(s)["id"] for s in seats})
    wait("the suite's end", lambda: gone(new))
    checked("more", "review-fail", finding("third", "three.txt", "three.txt is misnamed", "Reading it settles this."))
    check("a new finding is numbered past every one before, and no earlier one came again", entries() == ALL, entries())
    common.quiet()
    check("the foreman's clone has it as its reviewer wrote it, beside the other open one",
          numbers(FOREMAN) == ["2", "3"] and holds(FOREMAN, "existing/3") == holds(REVIEWER, "new/third"),
          numbers(FOREMAN))

    def fails():
        ruled("fail-again", "review-fail", accepted=["3"])
        return rounds()[-1]["verdict"] == "failed", rounds()[-1]["verdict"]

    cleaned("the second review's end", fails)
    told = [m["text"] for m in messages("three.txt is misnamed") if m["to"] == "operator"]
    check("the operator is told the one that the foreman accepted", len(told) == 1 and settled() == [1], told)


# Every finding of the reviews: its number, its author and the name of its folder.
ALL = [(1, "reviewer-1", "text"), (2, "foreman", "lines"), (3, "reviewer-1", "third")]


def entries():
    return [(e["n"], e["by"], e["name"]) for e in card()["review"]["registry"]["entries"]]


def settled():
    return [x["n"] for x in card()["review"]["raised"] if x.get("resolved")]


def passing():
    scene("6. The corrected branch passes, and its findings' folders go")
    commit("repo", BRANCH, "Correct two files", two="two\ntoo\n", three="3\n")
    common.PLACES.clear()
    review()
    box = candidate()[1]
    let("install", "checks", "test")
    round_asked(4)
    common.PLACES[FOREMAN] = REVIEW
    wait("the suite's end", lambda: gone(box))
    seen = f"grep -q '^file: three.txt' {FOUND}/existing/3/finding.md"
    checked("last", "review-pass", [seen, f"mork ctl resolve {REVIEW} 3"])

    def passes():
        ruled("pass", "review-pass", ['test "$(wc -l < two.txt)" = 2', f"mork ctl resolve {REVIEW} 2"])
        return card()["review"]["finished"].get("clean"), card()["review"]["finished"]

    cleaned("the clean review's end", passes)
    a_day_passes()
    check("the daily clean-up takes the folders, now that every finding is settled",
          not kept() and entries() == ALL and settled() == [1, 2, 3], (kept(), entries(), settled()))


@contextlib.contextmanager
def changed_image(does="true"):
    """Has the project's image name another image, in which root did that, and the first one again after. Gives its ID."""
    first, other = f"{IMAGE}-first", f"{IMAGE}-other"
    docker("tag", IMAGE, first)
    try:
        draft = docker("create", "--network", "none", "--user", "0", "--entrypoint", "sh", IMAGE, "-c", does)
        draft = draft.stdout.strip()
        try:
            docker("start", "-a", draft)
            docker("commit", "--change", "LABEL demo.image=other", "--change", "USER node", draft, other)
        finally:
            docker("rm", draft)
        docker("tag", other, IMAGE)
        yield docker("image", "inspect", "--format", "{{.Id}}", IMAGE).stdout.strip()
    finally:
        docker("tag", first, IMAGE)
        docker("image", "rm", "-f", first, other, ok=False)


def remembering():
    scene("7. A suite's pass is remembered for its tree, command and image")
    before, asked = len(results("suite.result")), len(rounds())
    review()
    at, box = candidate()
    let("install", "checks")
    wait("the review to end", lambda: card()["stage"] == "done")
    check("the same commit's checks run again, its suite and its round don't",
          results("checks.result")[-1]["head"] == at and len(results("suite.result")) == before
          and gone(box) and not entities("container"), len(results("suite.result")) - before)
    with changed_image() as image:
        review()
        at, box = candidate()
        let("install", "checks", "test")
        wait("the review to end", lambda: card()["stage"] == "done")
        last = results("suite.result")[-1]
        check("with another image under the same name the suite runs again on that commit, and its result names the image",
              len(results("suite.result")) == before + 1 and (last["commit"], last["image"]) == (at, image)
              and results("checks.result")[-1]["image"] == image and len(rounds()) == asked
              and gone(box) and not entities("container"), last)


def closing():
    scene("8. `close` during the verification leaves nothing")
    commit("repo", BRANCH, "Change one.txt", one="other\n")
    common.PLACES.clear()
    review()
    at, _ = candidate()
    under_way("install", at)
    common.PLACES[VERIFY] = REVIEW
    cleaned("`close`", lambda: ctl("close", REVIEW, "only its start was wanted"))
    common.PLACES.clear()


def bare():
    scene("9. With no checks and a remembered suite no container is made")
    this, foreman = f"branch-bare-{BRANCH}", f"branch-bare-{BRANCH}/foreman"
    commit("solo", BRANCH, "Add one.txt", one="one\n")
    review("bare")
    wait("its round", lambda: card(this)["review"]["rounds"][0].get("asked"))
    wait("its suite", lambda: [r for r in results("suite.result") if r["commit"] == container(foreman)["stands"]])
    begun(foreman)
    tell(foreman, "pass", outcome="review-pass", hand=HAND)
    wait("its end", lambda: card(this)["stage"] == "done" and not entities("container"))
    named = len(results("container.named"))
    review("bare")
    wait("its second run", lambda: card(this)["run"] == 2 and card(this)["stage"] == "done")
    check("the same branch reviewed again ends with no container and no turn",
          card(this)["review"]["finished"].get("clean") and len(results("container.named")) == named, card(this)["run"])


# A Git that waits until its container has a file that lets it go on.
SLOW = '''at=$(command -v git) && mv "$at" "$at.real" && cat > "$at" <<END && chmod 755 "$at"
#!/bin/sh
: > /tmp/begun
while ! test -e /tmp/go; do sleep 0.1; done
exec "$at.real" "\\$@"
END'''


def making():
    """The last candidate's job and its container, once Git has begun in it."""

    def begun_in():
        job = [j for what, j in work() if what == "candidate"][-1]
        box = common.candidate_box(job)
        begun = docker("exec", box, "test", "-e", "/tmp/begun", ok=False).returncode == 0
        return begun and (job, box)

    return wait("Git to begin", begun_in)


def host_side(job):
    """The process of the host that made the container for the job."""
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            words = open(f"/proc/{pid}/cmdline").read().split("\0")
        except OSError:
            continue
        if words[1:4] == ["container-candidate", HOME, job["id"]]:
            return int(pid)
    raise LookupError(job["id"])


def making_candidates():
    scene("10. A candidate is made in a container of its own, which goes however it ends")
    git("branch", "clash", BRANCH)
    clash, this = commit("repo", "clash", "Add another base.txt", base="mine\n"), "branch-demo-clash"
    named = len(results("container.named"))
    review(branch="clash")
    wait("the conflict", lambda: results("entry.conflict"))
    told = results("entry.conflict")[-1]
    check("a branch that conflicts with the base has the path and both commits named, and no container for its commands",
          (told["files"], told["head"], told["on"]) == (["base.txt"], clash, git("rev-parse", "master"))
          and len(results("container.named")) == named, told)
    wait("that review's end", lambda: card(this)["stage"] == "done")

    commit("repo", BRANCH, "Change one.txt again", one="again\n")
    aside = f"{IMAGE}-aside"
    docker("tag", IMAGE, aside)
    docker("image", "rm", IMAGE)
    try:
        review()
        words = held()
    finally:
        docker("tag", aside, IMAGE)
        docker("image", "rm", aside)
    check("without the project's image the candidate isn't made, and the red ask says why",
          "candidate" in words and f"Docker has no image `{IMAGE}`" in words, words)

    with changed_image(SLOW):
        ok, said = resumed()
        job, box = making()
        seen = common.inspect(box)
        mounts = [(m["Source"], m["Destination"], m["RW"]) for m in seen["Mounts"]]
        files = docker("exec", box, "find", "/run/mork", "-type", "f", "-printf", "%P\n").stdout.split()
        given = {f"work/{job['id']}/{name}" for name in ("order.json", "head.bundle", "on.bundle")}
        check("`resume` makes it in a new container with one read-only folder: Mork's program, the order and the commits",
              ok and mounts == [(f"{HOME}/candidates/{job['id']}/run", "/run/mork", False)]
              and set(files) == {"mork", *given}, (said, mounts, files))
        env = {e.split("=", 1)[0] for e in seen["Config"]["Env"]}
        check("it has no network and nothing of Mork's in its environment, and shares the containers' memory limit",
              seen["HostConfig"]["NetworkMode"] == "none" and seen["HostConfig"]["CgroupParent"] == common.SLICE
              and "GIT_AUTHOR_NAME" in env and not [e for e in env if e.startswith("MORK_")], sorted(env))
        os.kill(host_side(job), signal.SIGKILL)
        words = held()
        check("its host's process is killed: the review waits behind a red ask, and the container and its folder go",
              "candidate" in words and within("them to go", lambda: not common.candidates_left(), losing=True),
              (words, common.candidates_left()))
        docker_away()

    ok, said = resumed()
    at, _ = candidate()
    under_way("install", at)
    parents = {there("rev-parse", ref, seat=VERIFY) for ref in ("HEAD^1", "HEAD^2")}
    check("`resume` makes the candidate again, of the branch and the base",
          ok and parents == {git("rev-parse", BRANCH), git("rev-parse", "master")}, (said, parents))
    common.PLACES[VERIFY] = REVIEW
    cleaned("`close`", lambda: ctl("close", REVIEW, "only its candidate was wanted"))
    common.PLACES.clear()
    check("nothing of any candidate's container is left", within("them to go", lambda: not common.candidates_left()),
          common.candidates_left())


def docker_away():
    title = "Docker stops while a candidate is made"
    if os.environ.get("DEMO_RESTART_DOCKER") != "1":
        return skip(title, "it stops every container of this Docker: set DEMO_RESTART_DOCKER=1")
    if others := docker("ps", "-q").stdout.split():
        return skip(title, f"{len(others)} other containers run here")
    resumed()
    making()
    service = lambda does: subprocess.run(["systemctl", "--user", does, "docker"], check=True)
    service("stop")
    try:
        first = held()
        ok, said = ctl("resume", REVIEW)
        second = wait("another red ask", lambda: [w for w in stuck() if w != first], losing=True)[0]
    finally:
        service("start")
    end = time.monotonic() + common.PATIENCE
    while docker("info", ok=False).returncode and time.monotonic() < end:
        time.sleep(0.5)
    check(f"{title}: the review waits behind a red ask, and so does a `resume` without it, which names Docker",
          ok and "candidate" in first and "connection to Docker failed" in second, (first, said, second))


def host():
    scene("11. The host ran nothing of the project's")
    elsewhere = {(what, common.apart(what, j)) for what, j in work() if not j["spec"].get("container")}
    check(f"of all {len(work())} jobs, turns or not, those in no recorded container were candidates, each made in one of"
          " its own", elsewhere == {("candidate", True)}, elsewhere)
    left = lambda: [n for d in ("clones", "trains") if os.path.isdir(f"{HOME}/{d}") for n in os.listdir(f"{HOME}/{d}")]
    check("no command of the project ran there, and no clone is left",
          within("every clone to go", lambda: not left()) and not os.path.exists(MARK), left())
    heads = subprocess.run(["git", "-C", MIRROR, "branch", "--list", "master", "--format=%(objectname)"],
                           env=environment(), capture_output=True, text=True).stdout.strip()
    check("nothing landed: the base is where it was moved to", heads == git("rev-parse", "master"), heads)


def run():
    # The builder's helpers, on this review's seats.
    builder.REVIEW, builder.FOREMAN = REVIEW, FOREMAN
    prepare()
    start()
    common.PLACES.clear()
    refusals()
    verifying()
    superseding(*distrusting(failing()))
    passing()
    remembering()
    closing()
    bare()
    making_candidates()
    host()


if __name__ == "__main__":
    play(run)
