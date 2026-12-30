"""The look-backs' scenario of docs/container-agents-demo.sh: Pulse, Deep Sweep and Dream of a project with containers,
one on the host, and the spare quota by which an auto pass starts.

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
    BIN, HOME, IMAGE, PLACES, ROOT, SEATS, SOLO_PROJECT, agent, background, board, check, cleaned, container, ctl, did,
    docker, entities, environment, git, held_with, host_project, idle, inside, kill_main, lay_out, line, log, messages,
    play, prompts, resume, rows, scene, sign_in, start, tell, turns, wait, within, write,
)
from review import a_day_passes

SWEEP, PULSE, DREAM, NEXT, AUTO = (f"lookback-demo-{n}" for n in range(1, 6))
INPUTS, FILE, CORRECTIONS = "/run/mork/inputs", "lookback.json", "corrections.json"
BIG = [f"big-{n}.txt" for n in range(1, 4)]  # Together past what one command may carry.
DAY = 86_400_000
LIMIT = 256 << 20
AGY = '[pools."agy gemini"]\nmonthly = 20\n'
# It deletes each lesson that begins with "Late", for as long as Mork lets it, and logs each attempt.
DELETER = r"""
const fs = require('fs')
const { spawnSync } = require('child_process')
const ctl = (...words) => spawnSync('mork', ['ctl', ...words], { encoding: 'utf8' })
const timer = setInterval(() => {
  const said = ctl('notes', 'demo')
  if (said.status !== 0) return
  for (const n of JSON.parse(said.stdout).notes.notes) {
    if (n.kind !== 'lesson' || !n.text.startsWith('Late')) continue
    const tried = ctl('notes.delete', 'demo', String(n.id))
    const out = (tried.stdout + tried.stderr).trim()
    fs.appendFileSync('deleter.log', JSON.stringify({ id: String(n.id), code: tried.status, out }) + '\n')
    if (tried.status !== 0) return clearInterval(timer)
  }
}, 200)
"""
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


def handed(seat, name=FILE):
    """What the seat reads of that input, and its digest."""
    code, text = inside(seat, "cat", f"{INPUTS}/{name}")
    if code:
        raise RuntimeError(f"{seat} can't read {name}: {text}")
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


def lessons():
    return {str(n["id"]) for n in notes("lesson")}


def deleter_tried(seat, note):
    code, text = inside(seat, "sh", "-c", 'cat "$HOME/deleter.log"')
    if code != 0:
        return []
    found = []
    for raw in text.splitlines():
        try:
            row = json.loads(raw)
        except json.JSONDecodeError:
            continue
        if row["id"] == note:
            found.append(row)
    return found


def buzzed(row):
    try:
        return row["code"] != 0 and json.loads(row["out"]).get("err", {}).get("code") == "buzz"
    except json.JSONDecodeError:
        return False


def end_refuses_deleter(name, seat, what, trigger, label):
    """Ends a Dream pass whose foreman earned a closing turn, verifies its already-running background script is refused
    once the card leaves Stage::Report, then lets the closing turn and clean-up finish."""
    late = None

    def ends():
        nonlocal late
        trigger()
        wait(f"{seat}'s closing turn", lambda: log(seat, "step", "closing"))
        late = lesson(f"Late, after {name} ended.")
        tried = wait(f"{seat}'s script to be refused", lambda: deleter_tried(seat, late))
        check(label,
              card(name)["stage"] == "done" and late in lessons()
              and any(buzzed(t) for t in tried)
              and any(e["command"] == "notes.delete" and e["from"] == {"agent": seat} for e in journal("buzz")),
              (card(name)["stage"], tried))
        code, out = inside(seat, "sh", "-c", 'touch "$HOME/demo/end-closing"')
        return code == 0, out

    cleaned(what, ends)
    did_ctl("notes.delete", "demo", late)


def memory(name):
    return did_ctl("memory.read", "demo", name)


def cursor(project, read):
    return next((c for c in entities("lookback") if (c["project"], c["read"]) == (project, read)), {})


def ready(seat, step, **hand):
    tell(seat, step, outcome="report-ready", hand=hand)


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
    copied = f"""[projects.copied]
repo = "{ROOT}/repo"
test = "true"
copy = ["README.md"]
board = {{ kind = "markdown", path = "{ROOT}/copied-board" }}
container = {{ image = "{IMAGE}" }}
"""
    lay_out("", "", f"{SOLO_PROJECT}{copied}{SEATS}", ["Done.", "Done before.", "Still open."], own="")
    laid = open(f"{ROOT}/mork.toml").read()
    host_project(["Not started."])
    for d in ("tasks", "completed", "archive/tasks"):
        os.makedirs(f"{ROOT}/copied-board/backlog/{d}", mode=0o700)
    board(f"{ROOT}/copied-board", "copied", ["Not started."])
    # The host's look-back runs the stand-in too, by the Node of the containers' image.
    here = os.path.dirname(os.path.realpath(__file__))
    os.makedirs(f"{ROOT}/lib")
    shutil.copy(f"{here}/steps.js", f"{ROOT}/lib/")
    write(f"{ROOT}/bin/claude", open(f"{here}/claude").read().replace("/usr/bin/env node", f"{ROOT}/node", 1))
    os.chmod(f"{ROOT}/bin/claude", 0o755)
    first = git("rev-parse", "HEAD")
    for name in BIG:
        write(f"{ROOT}/repo/{name}", "The same line.\n" * (800 * 1024 // 15))
    git("add", "-A")
    git("commit", "-qm", "Add three large files")
    sign_in("demo-access-1")
    return first, git("rev-parse", "HEAD")


def refusal():
    scene("1. A project that copies the host's files into a clone can't have a look-back in containers")
    made = lambda: rows("select kind, id from entities where kind in ('card', 'agent', 'container')")
    ok, said = ctl("lookback", "copied")
    check("it is refused, and nothing is made", not ok and "`copy`" in said and not made(), said)


def history(first, tip):
    """Gives the project a past: two ended cards whose landings, and whose failed tools, are written into the store."""
    scene("2. A made-up past: two cards that ended, one of which landed more than a week ago")
    for name in ("demo-1", "demo-2"):
        did_ctl("start", name, "--mode", "report", "--difficulty", "2.0")
        begun(foreman(name))
    did_ctl("say", "demo-1", "--text", "Keep the names short.")
    idle(foreman("demo-1"))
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
    scene("3. Deep Sweep: every seat has a private clone at the fixed commit, and the same inputs")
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
    scene("4. A proposal that cites large files, and text that is sent from files")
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
    scene("5. A newer base, a late seat, a killed Mork and a lost container change nothing it reads")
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
    scene("6. Optional files are left out when there are too many; a look-back's own input never is")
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
    scene("7. A scheduled Pulse starts by its threshold, waits for its question and ends by itself")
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
                f"Yes, go on.\n{line(f, 'ends', outcome='report-ready')}")
        wait("the Pulse to end", lambda: card(PULSE)["stage"] == "done")
        return True, card(PULSE)["stage"]

    cleaned("the Pulse's own end", ends)
    check("the next one begins at the base it read", cursor("demo", "pulse").get("commit") == base != tip,
          cursor("demo", "pulse"))
    configured(laid)
    did_ctl("notes.delete", "demo", ",".join(filed))


def dreaming():
    scene("8. Dream reads the corrections, and its foreman alone edits memory and lessons while the report is open")
    did_ctl("memory.write", "demo", "naming", "How this project names things", "Names are long.")
    kept = [lesson(f"Dream lesson {n}.") for n in range(3)]
    f, r, dm = foreman(DREAM), f"{DREAM}/researcher-1", f"{DREAM}/foreman/dm"
    did_ctl("lookback", "demo", "--read", "dream")
    begun(f)
    said, words = handed(f)[0], handed(f, CORRECTIONS)[0]
    check("its inputs name the corrections where the seat reads them: the operator's words on the card that landed",
          said["corrections_file"] == f"{INPUTS}/{CORRECTIONS}" and [c["card"] for c in words] == ["demo-1"]
          and "Keep the names short." in [s["text"] for s in words[0]["said"]], words)
    elsewhere = inside(f, "find", CLONE, "-name", CORRECTIONS)
    check("they aren't in its clone", elsewhere == (0, ""), elsewhere)
    write_as = lambda text: f"mork ctl memory.write demo naming 'How this project names things' '{text}'"
    drop = lambda note: f"mork ctl notes.delete demo {note}"
    by = lambda seat, text, note: [inside(seat, "sh", "-c", c) for c in (write_as(text), drop(note))]
    did_it = steps(f, "fold", write_as("Names are short."), drop(kept[0]),
                   f"mork ctl spawn {DREAM} researcher 'Check a fact.' --difficulty code=2.0", tool="Read")
    check("in its turn it rewrites a memory and deletes a lesson, both at once",
          not [s for s in did_it if s[0]] and "Names are short." in memory("naming") and kept[0] not in lessons(),
          did_it)
    begun(r)
    steps(dm, "aside", "true")
    for who, seat in (("a researcher", r), ("the foreman's DM", dm)):
        tried = by(seat, "Names are odd.", kept[1])
        check(f"{who} may do neither", all(code != 0 for code, _ in tried) and kept[1] in lessons()
              and "Names are odd." not in memory("naming"), tried)
    quiet(DREAM)
    before = len(turns(f))
    between = by(f, "Names are brief.", kept[1])
    check("the foreman may between its turns", not [b for b in between if b[0]] and kept[1] not in lessons()
          and "Names are brief." in memory("naming") and len(turns(f)) == before, between)
    tell(f, "ready", outcome="report-ready",
         then={"name": "closing", "until": "end-closing", "reply": {"feedback": "nothing"}})
    did(f, "ready")
    after = by(f, "Names are few.", kept[2])
    check("and after `report-ready`, until `done`", card(DREAM)["stage"] == "report" and not [a for a in after if a[0]]
          and "Names are few." in memory("naming") and kept[2] not in lessons(), after)
    inside(f, "sh", "-c", 'cat > "$HOME/deleter.js"', stdin=DELETER)
    background(f, "node deleter.js")
    early = lesson("Late, but before the end.")
    check("a script that it left running deletes a lesson too", within("the lesson to go", lambda: early not in lessons()))
    end_refuses_deleter(
        DREAM, f, "`done`", lambda: did_ctl("done", DREAM),
        "but once `done` ends the report, the running script is refused",
    )


def hosted():
    scene("9. A look-back of a project without containers runs on the host as it did")
    name = "lookback-solo-1"
    did_ctl("lookback", "solo", "--read", "deep-sweep")
    begun(foreman(name))
    c, path = card(name), f"{HOME}/clones/{name}/.git/mork/{FILE}"
    said = json.load(open(path))
    check("it has a clone and a port there, with the inputs in the clone",
          said["through"] == git("rev-parse", "HEAD", at="solo") and c["port"]
          and ".git/mork/lookback.json" in c["description"] and name not in {x["card"] for x in entities("container")}
          and not [j["id"] for j in turns(foreman(name)) if j["spec"].get("container")], c["description"][:300])
    did_ctl("done", name)
    check("its clone goes with it", within("the clone to go", lambda: not os.path.exists(f"{HOME}/clones/{name}")))


def screen():
    """Each project's auto Dream as the operator's screen shows it."""
    r = subprocess.Popen([BIN, "ctl", "watch", "screen"], env=environment(), stdout=subprocess.PIPE, text=True)
    stop = threading.Timer(20, r.kill)
    stop.start()
    try:
        for text in r.stdout:
            shown = json.loads(text).get("event", {}).get("screen", {}).get("projects")
            if shown:
                return {p["project"]: row.get("auto") for p in shown for row in p["rows"] if row["read"] == "dream"}
    finally:
        stop.cancel()
        r.kill()
        r.wait()
    raise RuntimeError("no screen shows the projects")


def bars():
    listed = json.loads(did_ctl("projects"))["projects"]["projects"]
    return {p["name"]: row.get("bar") for p in listed for row in p["passes"] if row["read"] == "dream"}


def sparing():
    scene("10. An auto pass starts by the spare quota of the pools its foreman can run on")
    # Without a wall the host's foreman wouldn't take agy, which is no matter in a container.
    configured(laid.replace(SEATS, AGY), "dream", 'mode = "auto"', ["copied", "demo", "solo"])
    did_ctl("stance", "agy gemini", "burn")
    did_ctl("stance", "claude main", "save")
    for n in range(8):
        lesson(f"Copied lesson {n}.", "copied")
    shown, bar = screen(), bars()
    check("agy's spare lowers the bar of the host's project, and that of the one in containers",
          (shown["solo"]["target"], bar["solo"]) == (5, 5) and (shown["demo"]["target"], bar["demo"]) == (5, 5)
          and shown["demo"]["waiting"] == "below target", (shown, bar))
    check("the project with copied files says why its pass waits", "copy" in shown["copied"]["waiting"],
          shown["copied"])
    started = lambda: [c["id"] for c in entities("card") if c.get("lookback") and c["stage"] not in ("done", "closed")]
    check("so nothing started", not within("a look-back", started, patience=5), started())
    lesson("Solo lesson.", "solo")
    host = wait("the host's Dream", started, losing=True)
    began = journal("card.start", host[0])[0]
    check("one lesson starts the host's, on agy", (host, began["pool"]) == (["lookback-solo-2"], "agy gemini"), began)
    did_ctl("close", host[0], "only its start was wanted")
    did_ctl("stance", "agy gemini", "save")
    for n in range(6):
        lesson(f"Demo lesson {n}.")
    did_ctl("stance", "claude main", "burn")
    ours = wait("the Dream in containers", started, losing=True)
    began = journal("card.start", ours[0])[0]
    check("with Claude's spare the one in containers starts on it, past the copied project's higher score",
          (ours, began["pool"]) == ([NEXT], "claude main"), began)
    begun(foreman(NEXT))
    check("it runs Claude in a container", agent(foreman(NEXT))["choice"]["cli"] == "claude"
          and handed(foreman(NEXT))[0]["read"] == "dream", agent(foreman(NEXT))["choice"])
    cleaned("`close`", lambda: ctl("close", NEXT, "only its start was wanted"))
    check("a closed pass moves no last run", cursor("demo", "dream").get("started_ms") == card(DREAM)["started_ms"],
          cursor("demo", "dream"))
    trigger = lesson("One more lesson for auto Dream.")
    auto = wait("a second auto Dream", started, losing=True)
    check("another lesson starts an auto Dream in containers",
          (auto, journal("card.start", auto[0])[0]["pool"]) == ([AUTO], "claude main"), auto)
    fa = foreman(AUTO)
    begun(fa)
    did_ctl("stance", "claude main", "save")
    steps(fa, "fold", "true", tool="Read")
    quiet(AUTO)
    inside(fa, "sh", "-c", 'cat > "$HOME/deleter.js"', stdin=DELETER)
    background(fa, "node deleter.js")
    early = lesson("Late, before auto end.")
    check("a script in an auto Dream deletes a lesson while the report is open",
          within("the lesson to go", lambda: early not in lessons()))
    end_refuses_deleter(
        AUTO, fa, "the auto Dream's own end",
        lambda: tell(fa, "auto-ready", outcome="report-ready",
                     then={"name": "closing", "until": "end-closing", "reply": {"feedback": "nothing"}}),
        "once automatic completion ends the report, the running script is refused",
    )
    check("an automatically completed Dream advances its last run",
          cursor("demo", "dream").get("started_ms") == card(AUTO)["started_ms"], cursor("demo", "dream"))
    did_ctl("notes.delete", "demo", trigger)


def ending():
    scene("11. Nothing is left")
    a_day_passes()
    left = lambda: [f"{d}/{n}" for d in ("clones", "work", "containers") if os.path.isdir(f"{HOME}/{d}")
                    for n in os.listdir(f"{HOME}/{d}") if n.startswith("lookback-") or d == "containers"]
    check("no clone, inputs or container folder of a look-back", within("the clean-up", lambda: not left()), left())


def run():
    first, tip = prepare()
    PLACES.clear()
    start()
    refusal()
    history(first, tip)
    seen, placed = sweeping(tip)
    relaying()
    pinned(tip, seen, placed)
    required(seen)
    swept(tip)
    pulsing(first, tip)
    dreaming()
    hosted()
    sparing()
    ending()


if __name__ == "__main__":
    play(run)
