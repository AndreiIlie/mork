"""What both scenarios of docs/container-agents-demo.sh share: a real Mork in a scratch folder, its seats' containers.

Both are run as `<script> <scratch folder> <image> <the other build's commit>`, with DOCKER_HOST naming the local
rootless Docker and MORK_BIN and OTHER_MORK_BIN the two builds.
"""

import hashlib
import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import threading
import time

ROOT, IMAGE, OTHER = os.path.realpath(sys.argv[1]), sys.argv[2], sys.argv[3]
HOME, TOOLS, BIN = f"{ROOT}/home", f"{ROOT}/tools", f"{ROOT}/bin/mork"
DOCKER = os.environ["DOCKER_HOST"].removeprefix("unix://")
CARD = "demo-1"
FOREMAN, RESEARCHER = f"{CARD}/foreman", f"{CARD}/researcher-1"
PLACES = {FOREMAN: CARD, RESEARCHER: f"{RESEARCHER}/dm"}
# With no wall for them on the host, which their containers don't care about.
SEATS = """[seats.foreman]
wall = "none"
[seats.researcher]
wall = "none"
"""
# A project without containers.
SOLO_PROJECT = f"""[projects.solo]
repo = "{ROOT}/solo"
test = "true"
board = {{ kind = "markdown", path = "{ROOT}/solo-board" }}
"""
# A model of each CLI in Mork's catalog, with an effort it takes.
MODELS = {"claude": ("claude-opus-5-5", "high"), "codex": ("gpt-6-luna", "high"), "agy": ("claude-opus-5-5", "high"),
          "vibe": ("mistral-5-flash", "max")}
SLICE, LIMIT = "agents.slice", "17179869184"
PATIENCE = 90
LOGINS = f"{HOME}/logins"
LOGIN = f"{LOGINS}/claude/main"
FAR = 4102444800000  # A time in 2100, in milliseconds.
counts = {"passed": 0, "failed": 0, "skipped": 0}
held_on_purpose = set()
main = None


def scene(title):
    print(f"\n==> {title}", flush=True)


def check(what, ok, saw=""):
    counts["passed" if ok else "failed"] += 1
    print(f"{'PASS' if ok else 'FAIL'}: {what}" + (f" [{str(saw)[:700]}]" if saw != "" else ""), flush=True)


def skip(what, why):
    counts["skipped"] += 1
    print(f"SKIP: {what} [{why}]", flush=True)


class Stuck(Exception):
    """Mork or a seat has stopped, so that what the scenario waits for can't come."""


def stuck():
    """The open red asks, in Mork's words, but those of seats that the scenario holds on purpose."""
    held = [a for a in entities("ask") if a["open"] and a["kind"] in ("error", "cut", "checks")
            and a["agent"] not in held_on_purpose]
    return [f"{a['id']}: {a['text']}" for a in held]


def wait(what, ready, patience=PATIENCE, losing=False):
    """Waits for `ready`, and gives up at once when Mork ended, or a seat is held behind a red ask and none is being
    lost."""
    end, missed = time.monotonic() + patience, None
    while time.monotonic() < end:
        try:
            missed = None
            if main.poll() is not None:
                raise Stuck(f"waiting for {what}: Mork ended with {main.returncode}, see {ROOT}/mork.log")
            if not losing and (asks := stuck()):
                raise Stuck(f"waiting for {what}: {'; '.join(asks)}")
            if value := ready():
                return value
        except (sqlite3.OperationalError, OSError, StopIteration, LookupError) as e:
            missed = e
        time.sleep(0.1)
    raise TimeoutError(f"after {patience} s still waiting for {what}{f', at last with {missed!r}' if missed else ''}")


# The host's side: Docker, processes, and what Mork keeps in the scratch folder.


def docker(*words, ok=True):
    r = subprocess.run(["docker", *words], capture_output=True, text=True)
    if ok and r.returncode:
        raise RuntimeError(f"docker {' '.join(words)[:200]}: {r.stderr.strip()}")
    return r


def inspect(container):
    return json.loads(docker("container", "inspect", container).stdout)[0]


def environment():
    dropped = ("MORK_", "DBUS_", "ANTHROPIC_", "CLAUDE_", "OPENAI_", "CODEX_", "AGY_", "ANTIGRAVITY_", "GEMINI_",
               "GOOGLE_")
    env = {k: v for k, v in os.environ.items() if not k.startswith(dropped)}
    closed = "http://127.0.0.1:9"
    return env | {
        "PATH": TOOLS,
        "HOME": f"{ROOT}/user",
        "XDG_RUNTIME_DIR": f"{ROOT}/run",
        "GIT_CONFIG_NOSYSTEM": "1",
        "MORK_HOME": HOME,
        "MORK_CONFIG": f"{ROOT}/mork.toml",
        "MORK_ACCESS": "",
        "HTTPS_PROXY": closed,
        "HTTP_PROXY": closed,
        "ALL_PROXY": closed,
    }


def git(*words, at="repo"):
    who = ["-c", "user.name=Demo", "-c", "user.email=demo@example.invalid"]
    # Fixed dates make the same commit IDs in every run, so that the other build can be made for one beforehand.
    env = environment() | {"GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z", "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z"}
    r = subprocess.run(["git", *who, *words], cwd=f"{ROOT}/{at}", env=env, capture_output=True, text=True)
    if r.returncode:
        raise RuntimeError(f"git {' '.join(words)}: {r.stderr.strip()}")
    return r.stdout.strip()


def ctl(*words):
    r = subprocess.run([BIN, "ctl", *words], env=environment(), capture_output=True, text=True)
    return r.returncode == 0, (r.stdout + r.stderr).strip()


def rows(query, *values):
    c = sqlite3.connect(f"file:{HOME}/state.db?mode=ro", uri=True, timeout=5)
    try:
        return c.execute(query, values).fetchall()
    finally:
        c.close()


def entities(kind):
    return [json.loads(d) for (d,) in rows("select data from entities where kind = ?", kind)]


def agent(seat):
    return next(a for a in entities("agent") if a["key"] == seat)


def container(seat):
    return next(c for c in entities("container") if c["agent"] == seat)


def turns(seat=None):
    jobs = [json.loads(d) for (d,) in rows("select data from jobs order by rowid")]
    return [j for j in jobs if j["kind"] == "turn" and seat in (None, j["owner"])]


def messages(text):
    return [m for m in (json.loads(d) for (d,) in rows("select data from messages order by seq")) if text in m["text"]]


def folder(job):
    return f"{HOME}/jobs/{job['id']}"


def apart(what, job):
    """Whether Git made a candidate in a container for that job alone, which Mork records as no seat's."""
    spec = job["spec"]
    return (what == "candidate" and spec["wall"] == "none" and spec["argv"][1:2] == ["container-candidate"]
            and spec["env"].get("MORK_CANDIDATE_IMAGE") == IMAGE)


def candidate_box(job):
    """The name of the container that makes that job's candidate."""
    return "mork-candidate-" + hashlib.sha256(f"{HOME}\n{job['id']}".encode()).hexdigest()[:16]


def candidates_left():
    """What is left of the containers that made this run's candidates, and of what they were handed."""
    ours = {candidate_box(json.loads(d)) for (d,) in rows("select data from jobs")}
    made = docker("ps", "-a", "--filter", "label=mork.candidate", "--format", "{{.Names}}").stdout.split()
    folders = os.listdir(f"{HOME}/candidates") if os.path.isdir(f"{HOME}/candidates") else []
    return [name for name in made if name in ours] + folders


def processes(kind):
    """The live processes of this run's own binaries: `mini` for its Mini-Morks."""
    found = {}
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            words = open(f"/proc/{pid}/cmdline").read().split("\0")
            state = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0]
        except OSError:
            continue
        if words[1:2] == [kind] and words[2].startswith(f"{HOME}/") and state != "Z":
            found[words[2]] = int(pid)
    return found


def start(losing=False):
    global main
    log = open(f"{ROOT}/mork.log", "a")
    main = subprocess.Popen([BIN, "--no-browser"], env=environment(), cwd=ROOT, stdout=log, stderr=log)
    ready(losing)


def ready(losing=False):
    wait("Mork to answer", lambda: ctl("status")[0], losing=losing)


def reload(target):
    """Has Mork go over to that build, also when it is its own."""
    began = lambda: open(f"/proc/{main.pid}/cmdline").read()
    before = began()
    ok, said = ctl("reload", "--target", target)
    if not ok:
        raise RuntimeError(f"reload: {said}")
    wait("Mork to have reloaded", lambda: began() != before)
    ready()


def kill_main():
    main.kill()
    main.wait()


def ends_without_mork(job, go):
    """Kills Mork, has what the job does go on, and starts Mork again once a Mini-Mork has recorded the job's end. It
    returns whether the job had not ended before."""
    ended = lambda: os.path.exists(f"{folder(job)}/exit.json")
    kill_main()
    during = not ended()
    go()
    end = time.monotonic() + PATIENCE
    while not ended():
        if time.monotonic() > end:
            raise TimeoutError(f"after {PATIENCE} s {job['id']} hasn't ended while Mork is away")
        time.sleep(0.1)
    start()
    return during


# The seats' side.


def run_inside(seat, *words, user=None, stdin=None):
    who = ["-u", user] if user else []
    given = ["-i"] if stdin is not None else []
    return subprocess.run(
        ["docker", "exec", *given, *who, container(seat)["id"], *words], input=stdin, capture_output=True, text=True
    )


def inside(seat, *words, user=None, stdin=None):
    r = run_inside(seat, *words, user=user, stdin=stdin)
    return r.returncode, (r.stdout + r.stderr).strip()


def line(seat, step, **spec):
    return f"@demo {seat.split('/')[-1]} {step} {json.dumps(spec)}"


def place(seat):
    if seat.endswith("/dm"):
        return seat
    return seat.split("/")[0] if seat.endswith(("/foreman", "/builder")) else f"{seat}/dm"


def tell(seat, step, **spec):
    to = seat.removesuffix("/dm").split("/")[-1]
    ok, said = ctl("say", place(seat), "--to", to, "--text", f"Go on.\n{line(seat, step, **spec)}")
    if not ok:
        raise RuntimeError(f"say to {seat}: {said}")


def idle(seat):
    def still():
        a = agent(seat)
        return a["status"]["state"] != "working" and not a["owed"] and all(j.get("settled") for j in turns(seat))

    wait(f"{seat} to be idle", still)


def quiet():
    """Every seat is idle, and Mork has already asked the card's own, once, to carry on a card where nothing moves. It
    doesn't while a review of the card is open."""
    wait("the card to be quiet", lambda: any(c["mode"] == "review" or c["id"] == CARD and c.get("stalled")
                                             for c in entities("card")))
    for seat in PLACES:
        idle(seat)


def background(seat, command):
    inside(seat, "sh", "-c", f'cd "$HOME"; setsid nohup {command} > /dev/null 2>&1 < /dev/null &')


def within(what, ready, patience=20, losing=False):
    """Whether it came true in that time."""
    try:
        return bool(wait(what, ready, patience, losing=losing))
    except TimeoutError as e:
        print(e)
        return False


def no_login(seat):
    left = lambda: inside(seat, "ls", "-A", "/run/mork")[1].split()
    return within("the login to go", lambda: "mork.sock" in left() and "login" not in left())


def pick(seat, model, effort, *cli):
    """Picks the seat's model, on the CLI that `--cli` names when several CLIs offer that model."""
    ok, said = ctl("pick", seat, *cli, "--model", model, "--effort", effort)
    if not ok:
        raise RuntimeError(f"pick for {seat}: {said}")


def view(seat):
    """The whole view of the seat's place as it is now, and the seat in it."""
    r = subprocess.Popen([BIN, "ctl", "watch", place(seat), "--full"], env=environment(), stdout=subprocess.PIPE,
                         text=True)
    stop = threading.Timer(20, r.kill)
    stop.start()
    try:
        for text in r.stdout:
            whole = json.loads(text).get("event", {}).get("view", {})
            if row := next((a for a in whole.get("agents", []) if a["agent"] == seat), None):
                return whole, row
    finally:
        stop.cancel()
        r.kill()
        r.wait()
    raise RuntimeError(f"no view shows {seat}")


def offers(seat):
    """Compares the CLIs whose models the picker offers the seat with those that a pick takes, and leaves its model."""
    a = agent(seat)
    offer, had = view(seat)[1], a.get("pending") or a["choice"]
    # As the window does, which leaves out a Claude model that no account allows.
    shown = {m["cli"] for m in offer["choices"] if m["cli"] != "claude"
             or any(m["model"] not in c["exclude_models"] for c in offer.get("accounts", ()))}
    said = {cli: ctl("pick", seat, "--cli", cli, "--model", model, "--effort", effort)
            for cli, (model, effort) in MODELS.items()}
    ok, back = ctl("pick", seat, "--cli", had["cli"], "--model", had["model"], "--effort", had["effort"])
    if not ok:
        raise RuntimeError(f"pick for {seat}: {back}")
    taken = {cli for cli, (ok, _) in said.items() if ok}
    check(f"the picker offers {seat} models of the CLIs that a pick takes", shown == taken,
          (sorted(shown), sorted(taken)))
    return shown, {cli: why for cli, (ok, why) in said.items() if not ok}


def asks(seat):
    return [a["text"] for a in entities("ask") if a["open"] and a["agent"] == seat]


def held_with(seat, words):
    """Waits for the seat's red ask, and whether it says so."""
    text = wait(f"an ask of {seat}", lambda: asks(seat), losing=True)[0]
    return words in text, text


def resume(seat):
    ctl("resume", "--agent", seat)
    wait("the ask to close", lambda: not asks(seat), losing=True)


def kill_mini(seat):
    at = f"{HOME}/containers/{container(seat)['name']}"
    old = processes("mini")[at]
    os.kill(old, signal.SIGKILL)
    wait("another Mini-Mork", lambda: processes("mini").get(at, old) != old)


# What the stand-in CLIs left in their homes.


def log(seat, event=None, step=None):
    code, text = inside(seat, "sh", "-c", 'cat "$HOME/demo/log"')
    lines = [json.loads(line) for line in text.splitlines()] if code == 0 else []
    return [e for e in lines if event in (None, e["event"]) and step in (None, e.get("step"))]


def prompts(seat, since):
    return [open(f"{folder(j)}/stdin").read() for j in turns(seat)[since:]]


def did(seat, step):
    wait(f"{seat} to do `{step}`", lambda: log(seat, "done", step))
    idle(seat)


# Before the first scene and after the last.


def write(path, text):
    with open(path, "w") as f:
        f.write(text)


def replace(path, value):
    write(f"{path}.new", json.dumps(value))
    os.replace(f"{path}.new", path)


def board(at, prefix, cards):
    write(f"{at}/backlog/config.yml",
          f'project_name: "{prefix}"\ntask_prefix: "{prefix}"\nstatuses: ["Backlog", "In Progress", "Done"]\n')
    for n, text in enumerate(cards, 1):
        write(f"{at}/backlog/tasks/{prefix}-{n} - Card-{n}.md", f"""---
id: {prefix.upper()}-{n}
title: Card {n}
status: Backlog
assignee: []
created_date: '2026-01-01 00:00'
labels: []
dependencies: []
priority: p3
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
A disposable card.
{text}
<!-- SECTION:DESCRIPTION:END -->
""")


CLAUDE_POOL = """[pools.main]
cli = "claude"
monthly = 200
"""


def lay_out(mork, project, other, cards, own='project = "demo"', test="true", pools=CLAUDE_POOL):
    """Mork's home, its configuration with the settings given, a board with the cards and a repository."""
    for d in ("home/agent-home", "user", "run", "tools", "bin", "repo", "board/backlog/tasks",
              "board/backlog/completed", "board/backlog/archive/tasks", "home/logins/claude/main", "home/logins/codex"):
        os.makedirs(f"{ROOT}/{d}", mode=0o700)
    # Mork finds only these programs, so that nothing there can start a CLI the scenario doesn't know of.
    for tool in ("git", "sh", "tar", "true"):
        os.symlink(shutil.which(tool), f"{TOOLS}/{tool}")
    shutil.copy2(os.environ["MORK_BIN"], BIN)
    write(f"{ROOT}/mork.toml", f"""[mork]
{own}
update_check_url = ""
{mork}
[git]
author = "Demo <demo@example.invalid>"
{pools}[projects.demo]
repo = "{ROOT}/repo"
test = "{test}"
board = {{ kind = "markdown", path = "{ROOT}/board" }}
{project}
[projects.demo.container]
image = "{IMAGE}"
{other}
""")
    board(f"{ROOT}/board", "demo", cards)
    write(f"{ROOT}/repo/README.md", "A disposable repository.\n")
    git("init", "-q", "-b", "master", "--object-format=sha1")
    git("add", "-A")
    git("commit", "-qm", "Start")


def access(token, expires=FAR):
    """Puts new access in the pool's login, as a renewal does."""
    oauth = {"accessToken": token, "refreshToken": "demo-refresh", "expiresAt": expires, "scopes": ["user:inference"]}
    replace(f"{LOGIN}/.credentials.json", {"claudeAiOauth": oauth, "mcpOAuth": {"other": "demo-refresh"}})


def sign_in(token, account="0"):
    """Signs the pool in, in the order `claude auth login` writes its files."""
    replace(f"{LOGIN}/.claude.json", {})
    access(token)
    replace(f"{LOGIN}/.claude.json", {"oauthAccount": {
        "accountUuid": f"00000000-0000-4000-8000-00000000000{account}", "emailAddress": "demo@example.invalid",
        "organizationUuid": "00000000-0000-4000-8000-000000000001"}})


def install(subject, protocols=None, beside=(), at="repo", bin_path=None, expected=OTHER):
    """Installs a build for the repository's next commit, or as a build that speaks only `protocols`, with the
    programs `beside` it: Mork finds a CLI of the host's beside its own running binary first."""
    git("commit", "-q", "--allow-empty", "-m", subject, at=at)
    commit = git("rev-parse", "HEAD", at=at)
    if protocols is None and commit != expected:
        raise RuntimeError(f"the build `{subject}` is for {expected}, and the repository's commit is {commit}")
    at_dir = f"{HOME}/builds/{commit}"
    os.makedirs(at_dir)
    shutil.copy2(bin_path or os.environ["OTHER_MORK_BIN"], f"{at_dir}/mork")
    for program in beside:
        shutil.copy2(program, at_dir)
    code = open(f"{at_dir}/mork", "rb").read()
    manifest = json.loads(subprocess.check_output([f"{at_dir}/mork", "version", "--json"], env=environment()))
    manifest |= {"format": 1, "commit": commit, "dirty": False, "built_ms": 1, "time_ms": 1,
                 "sha256": hashlib.sha256(code).hexdigest(), "size": len(code), "subject": subject}
    if protocols is not None:
        manifest["mini_protocols"] = protocols
    write(f"{at_dir}/manifest.json", json.dumps(manifest))
    return commit


def host_project(cards):
    """Another project, `solo`, whose seats run on the host: its board and repository."""
    for d in ("solo", "solo-board/backlog/tasks", "solo-board/backlog/completed", "solo-board/backlog/archive/tasks"):
        os.makedirs(f"{ROOT}/{d}", mode=0o700)
    board(f"{ROOT}/solo-board", "solo", cards)
    write(f"{ROOT}/solo/README.md", "Another disposable repository.\n")
    git("init", "-q", "-b", "master", at="solo")
    git("add", "-A", at="solo")
    git("commit", "-qm", "Start", at="solo")


def told_by_docker(seat, own):
    """What Docker tells of the seat's container, by source, without the variables `own` that its image has."""
    at = container(seat)["id"]
    whole = json.loads(docker("container", "inspect", at).stdout)[0]
    whole["Config"]["Env"] = [e for e in whole["Config"]["Env"] or [] if e not in own]
    logs = docker("container", "logs", at)
    return {f"{seat}'s inspect, {part}": json.dumps(held).encode() for part, held in whole.items()} \
        | {f"{seat}'s logs": (logs.stdout + logs.stderr).encode()}


def traces(after, secrets, printed=(), beside=(), own=()):
    """Looks for the tokens, by what each begins with, wherever Mork keeps or shows anything, but in the folders `beside`
    of its home. One that a command printed may be in what the CLIs said, in later turns too: Codex tells a resumed
    thread's past again. `own` are whole variables, `NAME=value`, that the image itself has. It names each place and
    what a token there begins with, never the token."""
    found = []
    note = lambda place, held: found.extend((place, s.decode()) for s in secrets if s in held)
    for at, folders, names in os.walk(HOME):
        folders[:] = [f for f in folders if f"{at}/{f}" not in [f"{HOME}/{b}" for b in ("logins", "builds", *beside)]]
        for name in names:
            path = f"{at}/{name}"
            # A host read or renewal can be using or replacing its private login while we look.
            if at == f"{HOME}/login-runs/codex" and re.fullmatch(r"auth\.(json(\.new)?|[0-9a-f-]{36})", name):
                continue
            if at == f"{HOME}/login-home/.gemini/antigravity-cli" and "oauth-token" in name:
                continue
            if at == f"{HOME}/login-home/.vibe" and "oidc_tokens" in name:
                continue
            # A running turn's own copy is where its access belongs, and a link leads to the logins.
            if os.path.islink(path) or not os.path.isfile(path) or "/agent/login/" in path:
                continue
            held = open(path, "rb").read()
            for token in printed if name in ("out.jsonl", "err.log") else ():
                held = held.replace(token, b"")
            note(path, held)
    note("mork.log", open(f"{ROOT}/mork.log", "rb").read())
    for seat in PLACES:
        for place, held in told_by_docker(seat, own).items():
            note(place, held)
    check(f"after {after} no token is in Mork's home outside its logins, in its log or in what Docker tells",
          not found, found)


def ending(number, *words):
    """The card ends by command `words`, and nothing of it is left in Docker."""
    scene(f"{number}. The end")
    cleaned(f"`{words[0]}`", lambda: ctl(*words))


def cleaned(what, end):
    """`end` ends the card, which leaves nothing of its seats' containers. It returns whether it went well, and what it
    said."""
    existing = entities("container")
    ours = [(c["id"], c["name"]) for c in existing if c.get("id")]
    cards = tuple(f"{c}/" for c in {CARD, *(c["card"] for c in existing), *(s.split("/")[0] for s in PLACES)})
    ok, said = end()
    left = lambda: (entities("container"), list(processes("mini")), os.listdir(f"{HOME}/containers"),
                    [n for i, n in ours if docker("container", "inspect", i, ok=False).returncode == 0],
                    [n for _, n in ours if docker("network", "inspect", n, ok=False).returncode == 0])
    try:
        wait("the clean-up", lambda: not any(left()))
    except TimeoutError:
        pass
    after = left()
    check(f"{what} leaves no container, network, Mini-Mork or folder", ok and not any(after),
          after if any(after) else said)
    ran = [j for j in turns() if j["owner"].startswith(cards)]
    elsewhere = [j["id"] for j in ran if not j["spec"].get("container")]
    check(f"all {len(ran)} turns of the card ran in containers, none on the host", not elsewhere, elsewhere)


def play(run):
    try:
        run()
    except Exception as e:
        check("the run goes to its end", False, f"{type(e).__name__}: {e}")
    finally:
        if main and main.poll() is None:
            main.terminate()
            try:
                main.wait(20)
            except subprocess.TimeoutExpired:
                main.kill()
    print(f"\n{counts['passed']} passed, {counts['failed']} failed, {counts['skipped']} skipped")
    sys.exit(1 if counts["failed"] else 0)
