"""The look-backs' scenario of docs/container-agents-demo.sh: Pulse and Deep Sweep, and the spare quota
by which an auto pass starts.

usage: lookback.py <scratch folder> <image> <the other build's commit>, as common.py says.
"""

import contextlib
import hashlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
from builder import CLONE, begun, there, work
from common import (
    BIN, HOME, PLACES, ROOT, SOLO_PROJECT, agent, check, cleaned, container, ctl, did,
    docker, entities, environment, git, held_with, idle, inside, kill_main, lay_out, line, log, messages,
    other_project, play, prompts, resume, rows, scene, sign_in, start, tell, turns, wait, within, write,
)
from review import a_day_passes

SWEEP, PULSE, NEXT, AUTO = (f"lookback-demo-{n}" for n in range(1, 5))
INPUTS, FILE = "/run/mork/inputs", "lookback.json"
BIG = [f"big-{n}.txt" for n in range(1, 4)]  # Together past what one command may carry.
DAY = 86_400_000
READ_ALL = {"unread": []}
LIMIT = 256 << 20
AGY = '[pools."agy gemini"]\nmonthly = 20\n'
laid = ""  # The configuration without a pass.


def did_ctl(*words):
    ok, said = ctl(*words)
    if not ok:
        raise RuntimeError(f"{' '.join(words)[:200]}: {said}")
    return said


def foreman(card):
    return f"{card}/foreman"


def card(of):
    return next(c for c in entities("card") if c["id"] == of)


def handed(seat):
    """What the seat reads of its input, and its digest."""
    code, text = inside(seat, "cat", f"{INPUTS}/{FILE}")
    if code:
        raise RuntimeError(f"{seat} can't read {FILE}: {text}")
    return json.loads(text), hashlib.sha256(text.encode()).hexdigest()


def steps(seat, step, *commands, **spec):
    """Has the seat take one step, and returns what each command of it ended with and said."""
    tell(seat, step, run=list(commands), **spec)
    did(seat, step)
    return ran(seat, step)


def ran(seat, step):
    return [(e["code"], e["out"].strip()) for e in log(seat, "ran", step)]


def journal(kind, of=None):
    found = rows("select card, data from events where kind = ? order by seq", kind)
    return [json.loads(data) for name, data in found if of in (None, name)]


def notes(kind, project="demo"):
    return [n for n in json.loads(did_ctl("notes", project))["notes"]["notes"] if n["kind"] == kind]


def lesson(text, project="demo"):
    """Files it as the operator would, and returns its number."""
    return str(json.loads(did_ctl("notes.add", "lesson", text, "--project", project))["notes.add"]["id"])


def cursor(project, read):
    return next((c for c in entities("lookback") if (c["project"], c["read"]) == (project, read)), {})


def ready(seat, step, **hand):
    tell(seat, step, outcome="report-ready", hand=hand, reply=READ_ALL)


def quiet(of):
    """Every seat of the card is idle, and Mork has already asked its foreman, once, to carry on."""
    wait(f"{of} to be quiet", lambda: card(of).get("stalled"))
    for seat in [a["key"] for a in entities("agent") if a["key"].startswith(f"{of}/")]:
        idle(seat)


def configured(text, read=None, mode="", projects=()):
    """Starts Mork again with that configuration, in which the projects have this pass, counting from now on."""
    kill_main()
    write(f"{ROOT}/mork.toml", text + "".join(f"[projects.{p}.passes.{read}]\n{mode}\n" for p in projects))
    start()
    counted = lambda: {b["project"] for b in entities("pass-baseline") if b["read"] == read}
    wait("the passes to be counted", lambda: counted() >= set(projects))


def advance(name):
    write(f"{ROOT}/repo/{name}.txt", f"{name}\n")
    git("add", "-A")
    git("commit", "-qm", f"Add {name}.txt")
    return git("rev-parse", "HEAD")


def prepare():
    """Returns the base's first commit and the one it is at."""
    global laid
    lay_out("", "", SOLO_PROJECT, ["Done.", "Done before.", "Still open."], own="")
    laid = open(f"{ROOT}/mork.toml").read()
    other_project(["Not started."])
    first = git("rev-parse", "HEAD")
    for name in BIG:
        write(f"{ROOT}/repo/{name}", "The same line.\n" * (800 * 1024 // 15))
    git("add", "-A")
    git("commit", "-qm", "Add three large files")
    sign_in("demo-access-1")
    return first, git("rev-parse", "HEAD")


def history(first, tip):
    """Gives the project a past: two ended cards whose landings, and whose failed tools, are written into the store."""
    scene("1. A made-up past: two cards that ended, one of which landed more than a week ago")
    for name in ("demo-1", "demo-2"):
        did_ctl("start", name, "--mode", "report", "--difficulty", "2.0")
        begun(foreman(name))
    for name in ("demo-1", "demo-2"):
        did_ctl("done", name)
    wait("both to end", lambda: not entities("container"))
    kill_main()
    now = int(time.time() * 1000)
    db = sqlite3.connect(f"{HOME}/state.db")
    for name, at, before, after in (("demo-2", now - 10 * DAY, None, first), ("demo-1", now - DAY // 24, first, tip)):
        data = {"head": after, "after": after} | ({"before": before} if before else {})
        db.execute("insert into events (time, card, kind, data) values (?, ?, 'card.landed', ?)",
                   (at, name, json.dumps(data)))
        seq, cost = db.execute("select seq, data from events where kind = 'cost' and card = ? order by seq limit 1",
                               (name,)).fetchone()
        db.execute("update events set data = ? where seq = ?",
                   (json.dumps(json.loads(cost) | {"tools": {"by": {"Read": 2}}}), seq))
    db.commit()
    db.close()
    start()
    check("both have ended", all(card(n)["stage"] == "done" for n in ("demo-1", "demo-2")))


def sweeping(tip):
    scene("2. Deep Sweep: every seat has a private clone at the fixed commit, and the same inputs")
    f, r = foreman(SWEEP), f"{SWEEP}/researcher-1"
    did_ctl("lookback", "demo", "--read", "deep-sweep")
    begun(f)
    c, seen = card(SWEEP), handed(f)
    check("its inputs say what it reads, at the base's commit, with the open card",
          (seen[0]["read"], seen[0]["through"]) == ("deep-sweep", tip)
          and [o["card"] for o in seen[0]["open_cards"]] == ["demo-3"], seen[0])
    check("its description and its first prompt name the file where the seat reads it",
          f"{INPUTS}/{FILE}" in c["description"] and f"{INPUTS}/{FILE}" in prompts(f, 0)[0]
          and ".git/mork/lookback.json" not in prompts(f, 0)[0], c["description"][:300])
    placed = lambda seat: (there("rev-parse", "HEAD", seat=seat), there("branch", "--show-current", seat=seat),
                           there("remote", seat=seat))
    check("the foreman's clone is detached at that commit, with no remote", placed(f) == (tip, "", ""), placed(f))
    jobs = [what for what, j in work() if what in ("clone", "install") and not j["spec"].get("container")]
    check("the host has no clone, port, clone job or install of it",
          not os.path.exists(f"{HOME}/clones/{SWEEP}") and c["port"] is None and not jobs, (c["port"], jobs))
    check("the inputs can't be changed from inside, not even by its root",
          inside(f, "sh", "-c", f"echo x >> {INPUTS}/{FILE}", user="0")[0] != 0 and handed(f) == seen)
    said = steps(f, "ask", f"mork ctl spawn {SWEEP} researcher 'Read the code.' --difficulty code=2.0")
    begun(r)
    check("a researcher has the same inputs, in a container and a clone of its own",
          said[0][0] == 0 and handed(r) == seen and placed(r) == (tip, "", "")
          and container(r)["id"] != container(f)["id"], said)
    return seen, placed


def relaying():
    scene("3. A proposal that cites large files, and text that is sent from files")
    f = foreman(SWEEP)
    size = sum(os.path.getsize(f"{ROOT}/repo/{name}") for name in BIG)
    cited = " ".join(f"--file {name}" for name in BIG)
    said = steps(f, "cite", f"cd {CLONE} && mork ctl notes.add proposal 'They repeat.' --title 'Share it' {cited}")
    filed = [n for n in notes("proposal") if n["title"] == "Share it"]
    check(f"the proposal is filed with the names of three files of {size} bytes together",
          said[0][0] == 0 and [n["files"] for n in filed] == [BIG], said)
    task = f"Read a file.\n{line(f'{SWEEP}/researcher-2', 'told', run=['echo by-task-file'])}"
    say = f"mork ctl say {SWEEP} --to researcher-1 --kind update --text-file"
    arrived = lambda text: [m["to"] for m in messages(text) if m["text"].strip() == text]
    said = steps(f, "attach", 'cd "$HOME" && echo "Said from a file." > said.txt', f'cd "$HOME" && {say} said.txt',
                 f'echo "Said on standard input." | {say} -',
                 f"printf '%s\\n' '{task}' > \"$HOME/task.txt\"",
                 f'cd "$HOME" && mork ctl spawn {SWEEP} researcher --task-file task.txt --difficulty code=2.0')
    check("text from a file, from standard input and a task from a file still arrive",
          not [s for s in said if s[0]] and all(arrived(t) for t in
                                                ("Said from a file.", "Said on standard input.")), said)
    late = f"{SWEEP}/researcher-2"
    did(late, "told")
    check("and the task's own step ran", ran(late, "told") == [(0, "by-task-file")], ran(late, "told"))


def pinned(tip, seen, placed):
    scene("4. A newer base, a late seat, a killed Mork and a lost container change nothing it reads")
    f, r, late, dm = foreman(SWEEP), *(f"{SWEEP}/{s}" for s in ("researcher-1", "researcher-3", "foreman/dm"))
    newer = advance("later")
    did_ctl("start", "demo-3", "--mode", "report", "--difficulty", "2.0")
    begun(foreman("demo-3"))
    moved = there("rev-parse", "HEAD", seat=foreman("demo-3"))
    did_ctl("done", "demo-3")
    wait("demo-3's container to go", lambda: all(c["card"] != "demo-3" for c in entities("container")))
    steps(f, "more", f"mork ctl spawn {SWEEP} researcher 'Read the code too.' --difficulty code=2.0")
    begun(late)
    steps(dm, "aside", "true")
    at = [placed(s) for s in (late, dm)]
    check("a report started now has the newer base, and the look-back's late researcher and foreman's DM the old one",
          moved == newer and at == [(tip, "", "")] * 2 and handed(late) == handed(dm) == seen, at)
    quiet(SWEEP)
    before = os.stat(f"{HOME}/work/{SWEEP}/{FILE}")
    kill_main()
    start()
    steps(f, "again", "true")
    after = os.stat(f"{HOME}/work/{SWEEP}/{FILE}")
    check("after Mork was killed and started again the inputs aren't written anew",
          handed(f) == seen and (before.st_ino, before.st_mtime_ns) == (after.st_ino, after.st_mtime_ns))
    old = container(r)
    docker("rm", "-f", old["id"])
    tell(r, "recovered", run=["true"])
    held, text = held_with(r, tip)
    resume(r)
    wait("its next container", lambda: container(r)["name"] != old["name"] and container(r).get("stands"))
    did(r, "recovered")
    check("a container that Docker lost is replaced by one with the same clone and inputs",
          held and handed(r) == seen and placed(r) == (tip, "", ""), text)


@contextlib.contextmanager
def without(path):
    """Has the file aside while something else, or nothing, stands in its place."""
    aside = f"{ROOT}/aside.json"
    os.rename(path, aside)
    try:
        yield
    finally:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(path)
        os.rename(aside, path)


def holds(seat, step, *words):
    """Asks a quiet seat for a turn that can't be made: whether the seat is held in those words, and no turn began."""
    before = len(turns(seat))
    tell(seat, step, run=["true"])
    status = wait(f"{seat} to be held", lambda: (s := agent(seat)["status"])["state"] == "error" and s, losing=True)
    said = status["words"]
    began = within("a turn to begin", lambda: len(turns(seat)) > before, patience=3)
    unmade = [e["reason"] for e in journal("turn.unmade") if e["agent"] == seat][-1:]
    return all(w in said for w in words) and unmade == [said] and not began, said


def required(seen):
    scene("5. Optional files are left out when there are too many; a look-back's own input never is")
    f, folder = foreman(SWEEP), f"{HOME}/work/{SWEEP}"
    os.makedirs(f"{folder}/a-many")
    for n in range(5001):
        write(f"{folder}/a-many/{n}", "")
    quiet(SWEEP)
    since = len(turns(f))
    steps(f, "crowded", "true")
    count = inside(f, "sh", "-c", f"find {INPUTS} -type f | wc -l")[1]
    told = prompts(f, since)[0]
    check("5,001 more files leave it in place, and the seat is told which were left out",
          handed(f) == seen and int(count) <= 5000 and "a-many/" in told, (count, told[-300:]))
    shutil.rmtree(f"{folder}/a-many")
    path = f"{folder}/{FILE}"
    quiet(SWEEP)
    with without(path):
        ok, said = holds(f, "missing", path, "is missing", "resume")
        check("without it no turn starts, and the seat says which file to put right", ok, said)
    did_ctl("resume", "--agent", f)
    did(f, "missing")
    check("once it is back `resume` has the turn run", handed(f) == seen)
    quiet(SWEEP)
    with without(path):
        write(path, "")
        os.truncate(path, LIMIT + 1)
        ok, said = holds(f, "oversized", path, str(LIMIT + 1), str(LIMIT), "close")
        check("one that is too large starts no turn, with its size and the limit", ok, said)
    did_ctl("resume", "--agent", f)
    did(f, "oversized")
    check("none of this moved the project's last Deep Sweep", handed(f) == seen and not cursor("demo", "deep-sweep"))


def swept(tip):
    f = foreman(SWEEP)
    quiet(SWEEP)
    ready(f, "ready")
    did(f, "ready")
    check("the report waits for the operator, and `done` alone records it",
          card(SWEEP)["stage"] == "report" and not cursor("demo", "deep-sweep"), card(SWEEP)["stage"])
    cleaned("`done`", lambda: ctl("done", SWEEP))
    last = cursor("demo", "deep-sweep")
    check("the last Deep Sweep is now the commit it read, not the newer base", last.get("commit") == tip, last)


def pulsing(first, tip):
    scene("6. A scheduled Pulse starts by its threshold, waits for its question and ends by itself")
    base, f = git("rev-parse", "HEAD"), foreman(PULSE)
    configured(laid, "pulse", 'mode = "scheduled"\nnotes = 3', ["demo"])
    filed = [lesson(f"Pulse lesson {n}.") for n in range(3)]
    wait("the Pulse", lambda: card(PULSE))
    begun(f)
    said, began = handed(f)[0], journal("card.start", PULSE)
    check("three lessons started it", began and (began[0]["trigger"], began[0]["threshold"]) == ("scheduled", "notes"),
          began)
    landed = [x["card"] for x in said["landings"]]
    check("it reads from the landing before last week to the base, with the landing between",
          (said["from"], said["through"], landed) == (first, base, ["demo-1"]), (said["from"], said["through"], landed))
    check("it has the cards that ended and the tool that failed on two of them",
          {"demo-1", "demo-2", SWEEP} <= {e["card"] for e in said["ended_cards"]}
          and [(t["tool"], t["cards"], t["failed"]) for t in said["tool_failures"]] == [("Read", 2, 4)],
          (said["ended_cards"], said["tool_failures"]))
    ready(f, "asks", ask=True, message="Shall this go on?")
    did(f, "asks")
    check("an open question holds its end", card(PULSE)["stage"] == "report" and not cursor("demo", "pulse"))

    # A message closes a question only when it names it.
    asked = next(a["id"] for a in entities("ask") if a["open"] and a["kind"] == "answer" and a["agent"] == f)

    def ends():
        did_ctl("say", PULSE, "--to", "foreman", "--ask", asked, "--text",
                f"Yes, go on.\n{line(f, 'ends', outcome='report-ready', reply=READ_ALL)}")
        wait("the Pulse to end", lambda: card(PULSE)["stage"] == "done")
        return True, card(PULSE)["stage"]

    cleaned("the Pulse's own end", ends)
    check("the next one begins at the base it read", cursor("demo", "pulse").get("commit") == base != tip,
          cursor("demo", "pulse"))
    configured(laid)
    did_ctl("notes.delete", "demo", ",".join(filed))


def screen():
    """Each project's auto Pulse as the operator's screen shows it."""
    r = subprocess.Popen([BIN, "ctl", "watch", "screen"], env=environment(), stdout=subprocess.PIPE, text=True)
    stop = threading.Timer(20, r.kill)
    stop.start()
    try:
        for text in r.stdout:
            shown = json.loads(text).get("event", {}).get("screen", {}).get("projects")
            if shown:
                return {p["project"]: row.get("auto") for p in shown for row in p["rows"] if row["read"] == "pulse"}
    finally:
        stop.cancel()
        r.kill()
        r.wait()
    raise RuntimeError("no screen shows the projects")


def bars():
    listed = json.loads(did_ctl("projects"))["projects"]["projects"]
    return {p["name"]: row.get("bar") for p in listed for row in p["passes"] if row["read"] == "pulse"}


def landed(project, count):
    """Has Mork count that many more landings of the project, as if they had just happened."""
    kill_main()
    db = sqlite3.connect(f"{HOME}/state.db")
    row = db.execute("select data from entities where kind = 'landings' and id = ?", (project,)).fetchone()
    before = json.loads(row[0])[1] if row else 0
    db.execute("insert or replace into entities (kind, id, data) values ('landings', ?, ?)",
               (project, json.dumps([project, before + count])))
    db.commit()
    db.close()
    start()


def sparing():
    scene("7. An auto pass starts by the spare quota of the pools its foreman can run on")
    configured(f"{laid}{AGY}", "pulse", 'mode = "auto"', ["demo", "solo"])
    did_ctl("stance", "agy gemini", "burn")
    did_ctl("stance", "claude main", "save")
    shown, bar = screen(), bars()
    check("agy's spare lowers the bar of both projects",
          (shown["solo"]["target"], bar["solo"]) == (50, 50) and (shown["demo"]["target"], bar["demo"]) == (50, 50)
          and shown["demo"]["waiting"] == "below target", (shown, bar))
    started = lambda: [c["id"] for c in entities("card") if c.get("lookback") and c["stage"] not in ("done", "closed")]
    check("so nothing started", not within("a look-back", started, patience=5), started())
    landed("solo", 20)
    other = wait("the other project's Pulse", started, losing=True)
    began = journal("card.start", other[0])[0]
    check("twenty landings start the other project's, on agy",
          (other, began["pool"]) == (["lookback-solo-1"], "agy gemini"), began)
    did_ctl("close", other[0], "only its start was wanted")
    did_ctl("stance", "agy gemini", "save")
    did_ctl("stance", "claude main", "burn")
    landed("demo", 20)
    ours = wait("the first project's Pulse", started, losing=True)
    began = journal("card.start", ours[0])[0]
    check("with Claude's spare the first project's starts on it",
          (ours, began["pool"]) == ([NEXT], "claude main"), began)
    begun(foreman(NEXT))
    check("it runs Claude in a container", agent(foreman(NEXT))["choice"]["cli"] == "claude"
          and handed(foreman(NEXT))[0]["read"] == "pulse", agent(foreman(NEXT))["choice"])
    cleaned("`close`", lambda: ctl("close", NEXT, "only its start was wanted"))
    check("a closed pass moves no last run", cursor("demo", "pulse").get("started_ms") == card(PULSE)["started_ms"],
          cursor("demo", "pulse"))
    landed("demo", 20)
    auto = wait("a second auto Pulse", started, losing=True)
    check("twenty more landings start another auto Pulse",
          (auto, journal("card.start", auto[0])[0]["pool"]) == ([AUTO], "claude main"), auto)
    fa = foreman(AUTO)
    begun(fa)

    def ends():
        ready(fa, "auto-ready")
        wait("the auto Pulse to end", lambda: card(AUTO)["stage"] == "done")
        return True, card(AUTO)["stage"]

    cleaned("the auto Pulse's own end", ends)
    check("an automatically completed Pulse advances its last run",
          cursor("demo", "pulse").get("started_ms") == card(AUTO)["started_ms"], cursor("demo", "pulse"))


def ending():
    scene("8. Nothing is left")
    a_day_passes()
    left = lambda: [f"{d}/{n}" for d in ("clones", "work", "containers") if os.path.isdir(f"{HOME}/{d}")
                    for n in os.listdir(f"{HOME}/{d}") if n.startswith("lookback-") or d == "containers"]
    check("no clone, inputs or container folder of a look-back", within("the clean-up", lambda: not left()), left())


def run():
    first, tip = prepare()
    PLACES.clear()
    start()
    history(first, tip)
    seen, placed = sweeping(tip)
    relaying()
    pinned(tip, seen, placed)
    required(seen)
    swept(tip)
    pulsing(first, tip)
    sparing()
    ending()


if __name__ == "__main__":
    play(run)
