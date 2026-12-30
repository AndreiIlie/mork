"""The scenario of docs/container-agents-demo.sh with stand-in CLIs: a real Mork, its seats in real containers.

usage: run.py <scratch folder> <image> <the other build's commit>, as common.py says.
"""

import base64
import http.client
import ipaddress
import json
import os
import signal
import socket
import subprocess
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import common
from common import (
    BIN, CARD, DOCKER, FAR, FOREMAN, HOME, IMAGE, LOGINS, PATIENCE, PLACES, RESEARCHER, ROOT, SEATS, access, agent,
    asks, background, board, check, cleaned, container, ctl, did, docker, entities, environment, folder, git,
    held_with, idle, inside, inspect, install, kill_main, kill_mini, lay_out, line, log, messages, no_login, offers,
    pick, play, processes, prompts, quiet, ready, reload, replace, resume, rows, run_inside, scene, sign_in, skip,
    start, tell, traces, turns, wait, within, write,
)

SLICE, LIMIT = "agents.slice", "17179869184"
DM, RESEARCHER2 = f"{CARD}/foreman/dm", f"{CARD}/researcher-2"
CARD2, FOREMAN2 = "demo-2", "demo-2/foreman"
CODEX_LOGIN = f"{LOGINS}/codex/auth.json"
MADE_UP = [b"demo-access-", b"demo-renewed-", b"demo-refresh", b"demo-identity", b"demo-key"]
printed = []  # The access that a dying CLI said it had.
listeners = {}  # The host's dummy listeners: their port by name.


# The host's side: Docker, processes, and what Mork keeps in the scratch folder.


def api(method, path, body):
    c = http.client.HTTPConnection("docker")
    c.sock = socket.socket(socket.AF_UNIX)
    c.sock.settimeout(30)
    c.sock.connect(DOCKER)
    c.request(method, path, json.dumps(body), {"Content-Type": "application/json"})
    r = c.getresponse()
    return r.status, r.read().decode(errors="replace")


def listen(name, address="127.0.0.1"):
    """A dummy service of the host: it speaks first, repeats what it reads, and says when the other side has ended."""
    server = socket.create_server((address, 0), backlog=128)

    def serve(c):
        with c:
            c.sendall(f"HELLO {name}\n".encode())
            while got := c.recv(4096):
                c.sendall(got)
            c.sendall(b"END\n")

    def accept():
        while True:
            threading.Thread(target=lambda c: quietly(serve, c), args=(server.accept()[0],), daemon=True).start()

    threading.Thread(target=accept, daemon=True).start()
    listeners[name] = server.getsockname()[1]


def quietly(act, *given):
    try:
        act(*given)
    except OSError:
        pass


def lan():
    """The host's own address on its private network, or none. Choosing a route sends nothing."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        try:
            s.connect(("192.0.2.1", 9))
        except OSError:
            return None
        address = s.getsockname()[0]
    return address if ipaddress.ip_address(address).is_private else None


# The seats' side.


def records(seat, step):
    """The step's numbered records as Mork saved them, over all the seat's turns."""
    found = []
    for job in turns(seat):
        for text in open(f"{folder(job)}/out.jsonl", errors="replace"):
            v = json.loads(text) if text.endswith("\n") else {}
            item = v.get("params", {}).get("item", {}) if v.get("method") == "item/completed" else {}
            text = v["message"]["content"][0].get("text", "") if v.get("type") == "assistant" else item.get("text", "")
            words = text.split()
            if len(words) == 2 and words[0] == step:
                found.append(int(words[1]))
    return found


def said_inside(seat, text, to):
    return inside(seat, "mork", "ctl", "say", CARD, text, "--to", to, "--kind", "update")


# One request as the bytes `mork` would send, so that an ID can be used again and a reply left unread.
RAW = """
const [body, mode] = process.argv.slice(1)
const s = require('net').connect('/run/mork/mork.sock')
s.on('error', (e) => { console.log(String(e)); process.exit(1) })
s.write(body + '\\n', () => { if (mode === 'drop') setTimeout(() => process.exit(0), 50) })
let all = ''
s.on('data', (d) => { all += d })
s.on('close', () => { console.log(all); process.exit(0) })
"""


def raw(seat, request, text, to, mode="read"):
    words = ["ctl", "say", CARD, text, "--to", to, "--kind", "update"]
    body = json.dumps({"id": request, "request": {"words": words, "cwd": "/", "files": {}}})
    return inside(seat, "node", "-e", RAW, body, mode)[1]


# What the network checks run in the containers, each as `node <file> <words>` from the user's home.
SCRIPTS = {
    # One exchange: what the other side said, or how the try ended.
    "reach.js": """
const [host, port] = process.argv.slice(2)
const s = require('net').connect({ host, port, allowHalfOpen: true })
let all = ''
const over = (how) => { console.log(JSON.stringify({ all, how })); process.exit(0) }
s.setTimeout(5000, () => over('timeout'))
s.on('connect', () => s.end('ping'))
s.on('data', (d) => { all += d })
s.on('error', (e) => over(e.code))
s.on('close', () => over('closed'))
""",
    # A connection that stays open and is used all the time.
    "hold.js": """
const [port, file] = process.argv.slice(2)
const put = (text) => require('fs').appendFileSync(file, text)
const s = require('net').connect(port, '127.0.0.1')
s.on('data', put)
s.on('error', () => {})
s.on('close', () => { put('CLOSED'); process.exit(0) })
setInterval(() => s.write('ping\\n'), 200)
""",
    # Many connections open at once, until the file `release` is there.
    "many.js": """
const [port, count] = process.argv.slice(2)
const fs = require('fs')
let greeted = 0
for (let i = 0; i < count; i++) {
  const s = require('net').connect(port, '127.0.0.1')
  s.on('error', () => {})
  s.once('data', () => fs.writeFileSync('many', String(++greeted)))
}
setInterval(() => { if (fs.existsSync('release')) process.exit(0) }, 100)
""",
    # Public sites, asked at the given time, in milliseconds.
    "web.js": """
const [at, ...sites] = process.argv.slice(2)
const ask = async (site) => {
  const from = Date.now()
  try {
    const { address } = await require('dns').promises.lookup(site)
    const { status } = await fetch('https://' + site, { signal: AbortSignal.timeout(15000) })
    return { site, address, status, from, to: Date.now() }
  } catch (e) {
    return { site, status: String(e.cause ?? e), from, to: Date.now() }
  }
}
setTimeout(async () => console.log(JSON.stringify(await Promise.all(sites.map(ask)))), Math.max(0, at - Date.now()))
""",
    "server.js": "require('net').createServer((s) => { s.on('error', () => {}); s.end('HELLO peer\\n') }).listen(8080, '0.0.0.0')",
}
SITES = ["example.com", "www.iana.org"]


def answer(seat, command):
    """The JSON a command in the user's home prints, or none unless it ended well, and all that it said."""
    r = run_inside(seat, "sh", "-c", f'cd "$HOME" && {command}')
    saw = {"exit": r.returncode, "stdout": r.stdout.strip(), "stderr": r.stderr.strip()}
    try:
        return (json.loads(r.stdout) if r.returncode == 0 else None), saw
    except ValueError:
        return None, saw


def reach(seat, host, port):
    """What `reach.js` heard there, none when it couldn't tell, and all that it said."""
    said, saw = answer(seat, f"node reach.js {host} {port}")
    return said and said["all"], saw


def carried(seat, name):
    """Whether the port leads to the host's listener of that name: greeted first, then answered after a half-close."""
    heard, saw = reach(seat, "127.0.0.1", listeners[name])
    return heard == f"HELLO {name}\npingEND\n", saw


def silent(seat, name):
    """Whether a connection to that port was tried and brought nothing."""
    heard, saw = reach(seat, "127.0.0.1", listeners[name])
    return heard == "", saw


def held(seat, name):
    """Whether the connection `hold.js` opened is still answered."""
    read = lambda: inside(seat, "sh", "-c", f'cat "$HOME/held-{name}"')[1]
    before = read()
    time.sleep(1)
    after = read()
    return len(after) > len(before) and "CLOSED" not in after, after[-20:]


def fetched(sites):
    return bool(sites) and [s["status"] for s in sites] == [200] * len(SITES)


def online(seat):
    sites, saw = answer(seat, f"node web.js 0 {' '.join(SITES)}")
    return fetched(sites), saw


# The scenes.


def prepare():
    for name in ("kept", "removed", "protected", "unlisted"):
        listen(name)
    opened = [listeners[n] for n in ("kept", "removed", "protected")]
    look = "Look around.\n" + line(RESEARCHER, "arrive", run=[
        f"mork ctl spawn {CARD} researcher more --difficulty code=2.0", "echo of-researcher > $HOME/mine"])
    spawn = f"mork ctl spawn {CARD} researcher '{look}' --difficulty code=2.0"
    card2 = line(FOREMAN2, "card2", run=["git rev-parse HEAD", "cat version.txt", "cat later.txt"])
    copied = f"""[projects.copied]
repo = "{ROOT}/repo"
test = "true"
copy = ["README.md"]
board = {{ kind = "markdown", path = "{ROOT}/copied-board" }}
[projects.copied.container]
image = "{IMAGE}"
"""
    lay_out("", f'host_ports = {opened}\ninstall = "sh tools/install.sh"', f"""[tunnels.demo]
alias = "demo.invalid"
port = {listeners["protected"]}
remote_port = 80
url = "http://demo.invalid"
{copied}
{SEATS}""", [line(FOREMAN, "open", run=[spawn, "echo of-foreman > $HOME/mine"]), card2])
    for d in ("copied-board/backlog/tasks", "copied-board/backlog/completed", "copied-board/backlog/archive/tasks"):
        os.makedirs(f"{ROOT}/{d}", mode=0o700)
    board(f"{ROOT}/copied-board", "copied", ["Refused copy project."])
    sign_in("demo-access-1")
    renewers = [f"{ROOT}/bin/{cli}" for cli in ("claude", "codex")]
    for path, program in zip(renewers, (RENEWER, CODEX_RENEWER)):
        write(path, program)
        os.chmod(path, 0o755)
    good = install("The other build", beside=renewers)
    bad = install("A build with another protocol", [1000], renewers)
    # Add report fixture files after `install(...)` so OTHER_COMMIT stays fixed.
    os.makedirs(f"{ROOT}/repo/tools", exist_ok=True)
    write(f"{ROOT}/repo/version.txt", "v1\n")
    write(f"{ROOT}/repo/tools/install.sh", "#!/bin/sh\necho installed > installed.marker\n")
    os.chmod(f"{ROOT}/repo/tools/install.sh", 0o755)
    git("add", "-A")
    git("commit", "-qm", "Report fixture v1")
    start_commit = git("rev-parse", "HEAD")
    os.makedirs(f"{HOME}/work/{CARD}/notes", exist_ok=True)
    write(f"{HOME}/work/{CARD}/notes/brief.md", "report-input-v1\n")
    os.symlink(f"{ROOT}/mork.toml", f"{HOME}/work/{CARD}/secret-link")
    return good, bad, start_commit


# Claude on the host, where Mork runs it only to renew a login: asked as Mork asks, it puts new access there. Mork
# closes its input once it sees that.
RENEWER = f"""#!{sys.executable} -I
import json, os, sys, time
asked = json.loads(sys.stdin.readline())
if asked["request"] != {{"subtype": "initialize"}} or "CLAUDE_CONFIG_DIR" in os.environ:
    sys.exit("asked for something else")
path = os.environ["CLAUDE_SECURESTORAGE_CONFIG_DIR"] + "/.credentials.json"
login = json.load(open(path))
login["claudeAiOauth"].update(accessToken=f"demo-renewed-{{time.time_ns()}}", expiresAt={FAR})
with open(path + ".new", "w") as f:
    json.dump(login, f)
os.replace(path + ".new", path)
sys.stdin.read()
"""

# Codex there: Mork also asks it for the usage each minute, which it doesn't know. It renews when it is told to, and
# holds the access for a day.
CODEX_RENEWER = f"""#!{sys.executable} -I
import base64, json, os, sys, time
if "OPENAI_API_KEY" in os.environ or sys.argv[1:] != ["app-server"]:
    sys.exit("asked for something else")
path = os.environ["CODEX_HOME"] + "/auth.json"
for line in sys.stdin:
    asked = json.loads(line)
    if "id" not in asked:
        continue
    answer = {{"result": {{}}}}
    if asked["method"] not in ("initialize", "account/read"):
        answer = {{"error": {{"code": -32600, "message": "no usage here"}}}}
    if asked.get("params") == {{"refreshToken": True}}:
        login = json.load(open(path))
        ends = base64.urlsafe_b64encode(json.dumps({{"exp": int(time.time()) + 86400}}).encode()).decode().rstrip("=")
        login["tokens"]["access_token"] = f"e30.{{ends}}.demo-renewed-{{time.time_ns()}}"
        with open(path + ".new", "w") as f:
            json.dump(login, f)
        os.replace(path + ".new", path)
    print(json.dumps({{"id": asked["id"]}} | answer), flush=True)
"""


def refusals():
    scene("1. A project with containers refuses what it can't run in them")
    made = lambda: (rows("select kind, id from entities where kind in ('card', 'agent', 'container')"), turns())
    before = made()
    ok, said = ctl("lookback", "copied")
    check("a look-back of a project listing copy files is refused, nothing made",
          not ok and "`copy`" in said and made() == before, said)
    ok, said = ctl("start", "copied-1", "--mode", "report", "--difficulty", "2.0")
    check("a report on a project listing copy files is refused, nothing made",
          not ok and "copy" in said and made() == before and not os.path.exists(f"{HOME}/clones/copied-1"), said)


def card(card_id=CARD):
    return next(c for c in entities("card") if c["id"] == card_id)


def clone_state(seat):
    probe = ("cd /work/demo && printf '%s\\n%s\\n%s\\n%s\\n%s\\n' "
             '"$(git rev-parse HEAD)" "$(git symbolic-ref -q HEAD || echo DETACHED)" '
             '"$(git remote | tr "\\n" ",")" "$(cat version.txt)" '
             '"$(test -e installed.marker && cat installed.marker || echo NO_INSTALL)"')
    code, text = inside(seat, "sh", "-c", probe)
    return code, text.splitlines()


def opening(start_commit):
    scene("2. Two seats of one card, each in a container of its own with a detached clone")
    ok, said = ctl("start", CARD, "--mode", "report", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    wait("the foreman's container", lambda: container(FOREMAN)["id"])
    wait("the researcher's container", lambda: container(RESEARCHER)["id"])
    did(FOREMAN, "open")
    did(RESEARCHER, "arrive")
    a, b = container(FOREMAN), container(RESEARCHER)
    check("the foreman and the researcher it spawned have a container and a Mini-Mork each",
          a["id"] != b["id"] and len(entities("container")) == 2 == len(processes("mini")), (a["name"], b["name"]))
    files = [inside(s, "sh", "-c", 'echo "$HOME"; id -un; cat "$HOME/mine"')[1].split() for s in PLACES]
    check("each sees only its own files, as the image's own user",
          [f[1:] for f in files] == [["node", "of-foreman"], ["node", "of-researcher"]], files)
    tried = log(RESEARCHER, "ran", "arrive")[0]
    check("the researcher's `spawn`, a foreman's command, is refused", tried["code"] == 1 and "own seat" in tried["out"],
          tried["out"])
    c = card()
    all_jobs = [json.loads(d) for (d,) in rows("select data from jobs order by rowid")]
    host_prep = [j["id"] for j in all_jobs if (p := j.get("purpose") or {}).get("card") == CARD
                 and p.get("purpose") in ("clone", "install")]
    check("no host clone, host preview port, or automatic clone/install job ran for the report",
          not os.path.exists(f"{HOME}/clones/{CARD}") and c["port"] is None and c.get("seeded") == start_commit
          and not host_prep, (c.get("port"), c.get("seeded"), host_prep))
    for seat in PLACES:
        code, parts = clone_state(seat)
        check(f"{seat} has a detached clone at the starting commit with no remote and no automatic install",
              code == 0 and parts == [start_commit, "DETACHED", "", "v1", "NO_INSTALL"], (code, parts))
        has_skill = inside(seat, "test", "-f", "/run/mork/skills/delegating/SKILL.md")[0] == 0
        got_input = inside(seat, "cat", "/run/mork/inputs/notes/brief.md")
        no_link = inside(seat, "test", "!", "-e", "/run/mork/inputs/secret-link")[0] == 0
        ro_skills = inside(seat, "touch", "/run/mork/skills/x", user="0")[0] != 0
        ro_inputs = inside(seat, "touch", "/run/mork/inputs/x", user="0")[0] != 0
        check(f"{seat} receives read-only skills and inputs with symlinks skipped",
              has_skill and got_input == (0, "report-input-v1") and no_link and ro_skills and ro_inputs,
              (has_skill, got_input, no_link, ro_skills, ro_inputs))
    f_prompt = open(f"{folder(turns(FOREMAN)[0])}/stdin").read()
    r_prompt = open(f"{folder(turns(RESEARCHER)[0])}/stdin").read()
    check("the foreman's prompt describes the fixed detached clone, skipped inputs, and manual install",
          "/work/demo" in f_prompt and "detached head" in f_prompt and "Mork installed nothing" in f_prompt
          and "sh tools/install.sh" in f_prompt and "secret-link" in f_prompt
          and "It was empty when it was made" not in f_prompt)
    check("the researcher's prompt describes private clone isolation and manual install",
          "nothing you write there reaches any other seat's" in r_prompt and "sh tools/install.sh" in r_prompt
          and "Mork installed nothing" in r_prompt and "It was empty when it was made" not in r_prompt)
    code, out = inside(FOREMAN, "sh", "-c", "cd /work/demo && sh tools/install.sh")
    check("manual install inside the foreman's container works without affecting the researcher's clone",
          code == 0 and clone_state(FOREMAN)[1][4] == "installed" and clone_state(RESEARCHER)[1][4] == "NO_INSTALL",
          (code, out, clone_state(FOREMAN), clone_state(RESEARCHER)))


def placement():
    scene("3. The shared memory limit, the mounts and the isolation")
    parents = []
    for seat in PLACES:
        id = container(seat)["id"]
        path = open(f"/proc/{inspect(id)['State']['Pid']}/cgroup").read().strip().split("::", 1)[1]
        parents.append(path.removesuffix(f"/docker-{id}.scope"))
        own = [open(f"/sys/fs/cgroup{path}/memory.{k}").read().strip() for k in ("high", "max")] \
            if os.path.exists(f"/sys/fs/cgroup{path}/memory.max") else "unreadable"
        check(f"{seat}'s container has no memory limit of its own", own == ["max", "max"], own)
    high = open(f"/sys/fs/cgroup{parents[0]}/memory.high").read().strip()
    check(f"both are in one {SLICE} limited to 16 GiB",
          parents[0] == parents[1] and parents[0].endswith(f"/{SLICE}") and high == LIMIT, (parents, high))
    for seat in PLACES:
        name = container(seat)["name"]
        mounts = [(m["Source"], m["Destination"], m["RW"]) for m in inspect(name)["Mounts"]]
        wanted = [(f"{HOME}/containers/{name}/agent", "/run/mork", False),
                  (f"{HOME}/containers/{name}/bin/mork", "/usr/local/bin/mork", False)]
        check(f"{seat} has two mounts, both read-only", sorted(mounts) == sorted(wanted), mounts)
        table = [m.split() for m in inside(seat, "cat", "/proc/self/mountinfo")[1].splitlines()]
        options = {m[4]: m[5].split(",") for m in table if m[4] in ("/run/mork", "/usr/local/bin/mork")}
        check(f"the kernel has both of {seat}'s mounts read-only",
              len(options) == 2 and all("ro" in o for o in options.values()), options)
        # The program is running, so this refusal alone wouldn't prove its mount read-only.
        for what, write_to in (("socket folder", "touch /run/mork/x"), ("program", "echo x >> /usr/local/bin/mork")):
            code, said = inside(seat, "sh", "-c", write_to, user="0")
            check(f"root in {seat}'s container can't write to its {what}", code != 0, said)
        probe = ("ls /sys/class/net; find / -xdev -type s 2>/dev/null; ls -d /run/mork/*.sock; "
                 f"ls -d '{ROOT}' '{DOCKER}' 2>/dev/null; true")
        code, said = inside(seat, "sh", "-c", probe, user="0")
        check(f"{seat} sees one network, no Docker or operator socket and nothing of Mork's home",
              said.split() == ["eth0", "lo", "/run/mork/mork.sock"], said.split())
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(30)
    s.connect(f"{HOME}/containers/{container(FOREMAN)['name']}/agent/mork.sock")
    s.sendall(b'{"id":"host","request":{"words":["ctl","status"],"cwd":"/","files":{}}}\n')
    said = b""
    try:
        while more := s.recv(4096):
            said += more
    except ConnectionResetError:
        pass
    said = said.decode()
    check("a process of the host is refused on a seat's socket", "its own container" in said, said.strip())


def requests():
    scene("4. Requests: whose they are, and each effect once")
    for seat, to in ((FOREMAN, "researcher-1"), (RESEARCHER, "foreman")):
        for user in ("0", "node"):
            text = f"from-{seat.split('/')[1]}-as-{user}."
            code, said = inside(seat, "mork", "ctl", "say", CARD, text, "--to", to, "--kind", "update", user=user)
            sent = [m["from"] for m in messages(text)]
            check(f"{seat}'s message as user {user} is its own", code == 0 and sent == [{"agent": seat}], sent or said)
    first, second = raw(FOREMAN, "same", "one-a.", "researcher-1"), raw(RESEARCHER, "same", "one-b.", "foreman")
    check("one request ID used by two seats has two effects",
          len(messages("one-a.")) == 1 == len(messages("one-b.")) and '"code":0' in first and '"code":0' in second,
          (first[-120:], second[-120:]))
    changed = raw(FOREMAN, "same", "changed.", "researcher-1")
    check("a used ID with another body is refused", "already used" in changed and not messages("changed."), changed)
    raw(FOREMAN, "lost", "lost-reply.", "researcher-1", "drop")
    wait("the message whose reply is lost", lambda: messages("lost-reply."))
    again = raw(FOREMAN, "lost", "lost-reply.", "researcher-1")
    check("a caller that lost its reply and repeats leaves one message",
          len(messages("lost-reply.")) == 1 and '"code":0' in again, again[-120:])
    idle(FOREMAN), idle(RESEARCHER)
    read = {s: "".join(open(f"{folder(j)}/stdin").read() for j in turns(s)) for s in PLACES}
    check("the seat it was for read it once", read[RESEARCHER].count("lost-reply.") == 1, read[RESEARCHER].count("lost-reply."))


def networks():
    scene("5. Each container's own network, and what it reaches")
    for seat in PLACES:
        for name, text in SCRIPTS.items():
            inside(seat, "sh", "-c", f'cat > "$HOME/{name}"', stdin=text)
        background(seat, "node server.js")
        box = inspect(container(seat)["id"])
        name, at = container(seat)["name"], box["NetworkSettings"]
        net = json.loads(docker("network", "inspect", name).stdout)[0]
        check(f"{seat} is alone on a bridge network of its own, IPv4 only, with no published port",
              list(at["Networks"]) == [name] and list(net["Containers"]) == [box["Id"]] and net["Driver"] == "bridge"
              and not net["EnableIPv6"] and not any((at.get("Ports") or {}).values())
              and not box["HostConfig"].get("PortBindings"), (net["IPAM"]["Config"], at.get("Ports")))
    at = int(time.time() * 1000) + 15000
    for seat in PLACES:
        tell(seat, "online", run=[f"cd; node web.js {at} {' '.join(SITES)} > online 2> online.err",
                                  f"cd; rm -f go-net; setsid nohup sh -c 'while [ ! -e go-net ]; do sleep 0.2; done; "
                                  f"node web.js 0 {' '.join(SITES)} > between.part 2> between.err; mv between.part between' "
                                  "> /dev/null 2>&1 < /dev/null &"])
    for seat in PLACES:
        did(seat, "online")
    asked = {s: answer(s, "cat online.err >&2; cat online") for s in PLACES}
    for seat, (sites, saw) in asked.items():
        code = log(seat, "ran", "online")[0]["code"]
        check(f"{seat} resolves and reaches public sites in its turn", code == 0 and fetched(sites), (code, saw))
    spans = [(min(s["from"] for s in a), max(s["to"] for s in a)) for a, _ in asked.values() if a]
    check("both did at the same time",
          len(spans) == 2 and max(f for f, _ in spans) < min(t for _, t in spans), spans)
    quiet()
    count = len(turns())
    for seat in PLACES:
        inside(seat, "sh", "-c", 'touch "$HOME/go-net"')
        wait(f"{seat}'s script", lambda: inside(seat, "sh", "-c", 'test -e "$HOME/between"')[0] == 0)
        sites, saw = answer(seat, "cat between.err >&2; cat between")
        check(f"{seat}'s script reaches them with its seat idle", fetched(sites) and len(turns()) == count, saw)
    ips = {s: inspect(container(s)["id"])["NetworkSettings"]["Networks"][container(s)["name"]] for s in PLACES}
    for seat, other in ((FOREMAN, RESEARCHER), (RESEARCHER, FOREMAN)):
        own, theirs = reach(seat, ips[seat]["IPAddress"], 8080), reach(seat, ips[other]["IPAddress"], 8080)
        check(f"{seat} reaches its own server and not the other seat's",
              own[0] == "HELLO peer\n" and theirs[0] == "", (own[1], theirs[1]))
    address = lan()
    if address:
        listen("lan", address)
        heard, saw = reach(FOREMAN, address, listeners["lan"])
        check("a service on the host's private address is reached", heard == "HELLO lan\npingEND\n", saw)
    else:
        skip("a service on the host's private address is reached", "this host has no private address")
    # slirp4netns gives the host's loopback at 10.0.2.2 when Docker's default is changed.
    tried = {a: reach(FOREMAN, a, listeners["unlisted"])
             for a in ("127.0.0.1", "10.0.2.2", ips[FOREMAN]["Gateway"], address) if a}
    with socket.create_connection(("127.0.0.1", listeners["unlisted"]), 5) as c:
        answers = c.recv(100)
    check("a loopback service of the host outside host_ports answers the host and not the container",
          answers == b"HELLO unlisted\n" and all(heard == "" for heard, _ in tried.values()), tried)


def host_ports():
    scene("6. The project's host_ports on the container's own loopback")
    for seat in PLACES:
        for name in ("kept", "removed"):
            ok, said = carried(seat, name)
            check(f"{seat} reaches the host's loopback listener `{name}` on the same port, both ways", ok, said)
        check(f"{seat} is refused a tunnel's port that host_ports lists", *silent(seat, "protected"))
    with socket.create_connection(("127.0.0.1", listeners["protected"]), 5) as c:
        check("that port's listener does answer the host", c.recv(100) == b"HELLO protected\n")
    background(FOREMAN, f"node many.js {listeners['kept']} 80")
    many = lambda: inside(FOREMAN, "sh", "-c", 'cat "$HOME/many"')[1]
    try:
        wait("80 connections", lambda: many() == "80", 20)
    except TimeoutError:
        pass
    code, said = inside(FOREMAN, "timeout", "20", "mork", "ctl", "card.show", CARD)
    check("with 80 connections open, a command is answered", many() == "80" and code == 0, (many(), code, said[:80]))
    inside(FOREMAN, "sh", "-c", 'touch "$HOME/release"')
    for name in ("kept", "removed"):
        background(FOREMAN, f"node hold.js {listeners[name]} held-{name}")
        wait(f"the connection to `{name}`", lambda: held(FOREMAN, name)[0])
    old = [str(listeners[n]) for n in ("kept", "removed", "protected")]
    new = [p for p in old if p != str(listeners["removed"])]
    ok, said = ctl("config.change", json.dumps({"section": "project", "project": "demo", "fields": {
        "host_ports": {"read": {"entries": old}, "value": {"entries": new}}}}))
    if not ok:
        raise RuntimeError(f"config.change: {said}")
    for seat in PLACES:
        try:
            wait("the port to go", lambda: silent(seat, "removed")[0], 10)
        except TimeoutError:
            pass
        (gone, saw), (kept, other) = silent(seat, "removed"), carried(seat, "kept")
        check(f"{seat}: a port taken out of host_ports is refused without a reload, the other still carried",
              gone and kept, (saw, other))
    check("a connection already open to that port goes on", *held(FOREMAN, "removed"))


HANDED = "/run/mork/login/.credentials.json"


def handed(seat):
    """The login in the seat's container, as the image's user reads it."""
    return json.loads(inside(seat, "cat", HANDED)[1])


def token(seat):
    return handed(seat)["claudeAiOauth"]["accessToken"]


def soon():
    return int(time.time() * 1000) + 60000


def pause(seat, step, **more):
    """Begins a turn that goes on until `release`."""
    tell(seat, step, run=[f'while [ ! -e "$HOME/go-{step}" ]; do sleep 0.2; done'], **more)
    wait(f"{seat} to begin `{step}`", lambda: log(seat, "step", step))


def release(seat, step):
    inside(seat, "sh", "-c", f'touch "$HOME/go-{step}"')


def logins():
    scene("7. The login a turn is handed")
    for seat in PLACES:
        idle(seat)
        check(f"{seat}'s container holds no login between turns", no_login(seat))
    for seat in PLACES:
        pause(seat, "signed")
    for seat in PLACES:
        login, text = handed(seat), inside(seat, "cat", HANDED)[1]
        check(f"{seat}'s turn has its pool's access, the turn's own mark and nothing else",
              sorted(login) == ["claudeAiOauth", "mork"] and "refresh" not in text
              and sorted(login["claudeAiOauth"]) == ["accessToken", "expiresAt", "scopes"]
              and login["mork"]["job"] == turns(seat)[-1]["id"], login)
        for user in ("node", "0"):
            said = [inside(seat, "sh", "-c", c, user=user) for c in (f"echo x >> {HANDED}", f"rm {HANDED}")]
            check(f"user {user} of {seat}'s container can't change or remove it", all(code for code, _ in said), said)
    before = {s: turns(s)[-1]["id"] for s in PLACES}
    running = lambda: all(turns(s)[-1]["id"] == before[s] and not turns(s)[-1].get("settled") for s in PLACES)
    access("demo-access-2")
    came = within("the new access", lambda: [token(s) for s in PLACES] == ["demo-access-2"] * 2)
    check("new access of the same account reaches both running turns", came and running(), [token(s) for s in PLACES])
    sign_in("demo-access-3", account="9")
    told = lambda: messages("was signed in to another account")
    within("the line on the card", told)
    time.sleep(2)
    check("another account is told once on the card, and both turns go on with what they had",
          len(told()) == 1 and [token(s) for s in PLACES] == ["demo-access-2"] * 2 and running(),
          [m["text"] for m in told()])
    for seat in PLACES:
        release(seat, "signed")
    for seat in PLACES:
        did(seat, "signed")
        check(f"{seat}'s login is gone after its turn", no_login(seat))
    tell(FOREMAN, "next", records=1)
    did(FOREMAN, "next")
    check("the next turn has the new account's access", log(FOREMAN, "login")[-1]["access"] == "demo-access-3")
    renewals()
    accounts()
    killed()
    traces("Claude's turns", MADE_UP)


def renewals():
    access("demo-access-4", soon())
    pause(FOREMAN, "renewed")
    first = token(FOREMAN)
    check("access about to end is renewed on the host before a turn starts",
          first.startswith("demo-renewed-") and log(FOREMAN, "login")[-1]["access"] == first, first)
    access("demo-access-5", soon())
    came = within("the renewed access", lambda: token(FOREMAN).startswith("demo-renewed-") and token(FOREMAN) != first)
    check("and during a turn, which gets the new access",
          came and not turns(FOREMAN)[-1].get("settled"), token(FOREMAN))
    release(FOREMAN, "renewed")
    did(FOREMAN, "renewed")


def starts_of(step, events):
    """Each start of the CLI in the turn that did the step: whether it showed no account, its inputs and its steps."""
    of = lambda event, pid: [e for e in events if e["event"] == event and e["pid"] == pid]
    did_it = next(e["pid"] for e in events if e["event"] == "step" and e["step"] == step)
    turn = of("launch", did_it)[0]["parent"]
    return [(any(e["silent"] for e in of("login", p)), len(of("input", p)), [e["step"] for e in of("step", p)])
            for p in (e["pid"] for e in events if e["event"] == "launch" and e["parent"] == turn)]


def accounts():
    idle(RESEARCHER)
    count, inputs = len(turns(RESEARCHER)), len(log(RESEARCHER, "input"))
    inside(RESEARCHER, "sh", "-c", 'touch "$HOME/demo/another"')
    tell(RESEARCHER, "wrong", records=1)
    asks = lambda: [a for a in entities("ask") if a["open"] and a["agent"] == RESEARCHER]
    told = wait("the ask", asks, losing=True)[0]
    check("a turn whose CLI signs in to another account ends with an ask, its task never sent",
          "another account" in told["text"] and len(turns(RESEARCHER)) == count + 1
          and len(log(RESEARCHER, "input")) == inputs, told["text"])
    inside(RESEARCHER, "rm", "/home/node/demo/another")
    ctl("resume", "--agent", RESEARCHER)
    wait("the ask to close", lambda: not asks(), losing=True)
    did(RESEARCHER, "wrong")
    check("after `resume` the task is done once", records(RESEARCHER, "wrong") == [0])
    # The researcher's end wakes the foreman, and the start that shows no account must be one of the next turn's.
    quiet()
    count, before = len(turns(FOREMAN)), len(log(FOREMAN))
    inside(FOREMAN, "sh", "-c", 'touch "$HOME/demo/silent"')
    tell(FOREMAN, "silent", records=1)
    did(FOREMAN, "silent")
    starts = starts_of("silent", log(FOREMAN)[before:])
    check("a CLI that shows no account is started again in the same turn, and only the second is given the task",
          starts == [(True, 0, []), (False, 1, ["silent"])] and len(turns(FOREMAN)) == count + 1
          and records(FOREMAN, "silent") == [0], (len(turns(FOREMAN)) - count, starts))


def killed():
    pause(FOREMAN, "alone")
    file = f"{HOME}/containers/{container(FOREMAN)['name']}/agent/login/.credentials.json"
    kill_main()
    left = os.path.exists(file)
    release(FOREMAN, "alone")
    time.sleep(3)
    start()
    did(FOREMAN, "alone")
    check("a login left by a Mork killed during the turn is gone once Mork runs again and the turn has ended",
          left and no_login(FOREMAN) and not os.path.exists(file))


def example(good, bad):
    scene("8. The example: a long check outlives its turn and a reload, and wakes its own seat once")
    look = "CHECK-DONE\n" + line(FOREMAN, "look", run=['cat "$HOME/found"'])
    script = ('while [ ! -e "$HOME/go" ]; do sleep 0.2; done; echo made-by-the-check > "$HOME/found"; '
              f'mork ctl say {CARD} --text-file "$HOME/words" --to foreman --kind update')
    tell(FOREMAN, "check", run=[
        f"cat > $HOME/words <<'END'\n{look}\nEND", f"cat > $HOME/check.sh <<'END'\n{script}\nEND",
        'setsid nohup sh "$HOME/check.sh" > "$HOME/check.log" 2>&1 < /dev/null &'])
    did(FOREMAN, "check")
    minis, boxes = processes("mini"), [container(s)["id"] for s in PLACES]
    ok, said = ctl("reload", "--target", bad)
    check("a reload to a build that doesn't speak the Mini-Morks' protocol is refused", not ok and "ontainer" in said, said)
    tell(RESEARCHER, "work", records=100, gap=50)
    wait("the researcher at work", lambda: len(records(RESEARCHER, "work")) > 5)
    ok, said = ctl("reload", "--target", good)
    wait("the other build", lambda: f"/builds/{good}/" in os.readlink(f"/proc/{common.main.pid}/exe"))
    ready()
    did(RESEARCHER, "work")
    check("the researcher's turn goes on through a reload to another build, each record once",
          records(RESEARCHER, "work") == list(range(100)), len(records(RESEARCHER, "work")))
    check("both Mini-Morks and both containers live through it",
          processes("mini") == minis and [container(s)["id"] for s in PLACES] == boxes, sorted(minis.values()))
    for name in ("kept", "removed"):
        check(f"the open connection to `{name}` lives through the reload", *held(FOREMAN, name))
    check("after the reload the port taken out is still refused", *silent(FOREMAN, "removed"))
    quiet()
    before = {s: len(turns(s)) for s in PLACES}
    done = lambda: [m for m in messages("CHECK-DONE") if m["from"] == {"agent": FOREMAN}]
    check("the check still runs, its seat idle", not done())
    inside(FOREMAN, "sh", "-c", 'touch "$HOME/go"')
    did(FOREMAN, "look")
    quiet()
    found = log(FOREMAN, "ran", "look")[0]["out"].strip()
    new = {s: prompts(s, before[s]) for s in PLACES}
    read = ["CHECK-DONE" in p for p in new[FOREMAN]]
    nudges = ["nothing would ever wake you" in p for p in new[FOREMAN]]
    check("the check's message, its text read from a file, wakes the foreman once",
          len(done()) == 1 and read[0] and not nudges[0] and read.count(True) == 1, f"{len(done())} message, read by {read}")
    check("nothing else ran but Mork's own request to carry on, and no turn of the researcher",
          all(nudges[1:]) and not new[RESEARCHER], (len(new[FOREMAN]) - 1, len(new[RESEARCHER])))
    check("the foreman's next turn finds the check's file", found == "made-by-the-check", found)


def streams():
    scene("9. Two seats at work at the same time")
    for seat in PLACES:
        tell(seat, "stream", records=500, gap=10)
    for seat in PLACES:
        did(seat, "stream")
    wrote = [log(s, "wrote", "stream")[0] for s in PLACES]
    shared = min(w["at"] for w in wrote) - max(w["from"] for w in wrote)
    check("the foreman and the researcher wrote at the same time", shared > 1000, f"{shared / 1000:.1f} s together")
    for seat in PLACES:
        check(f"{seat}'s 500 records are saved once each", records(seat, "stream") == list(range(500)))


def second_start(job):
    """Asks Docker to start the turn's process again, by the ID Mork saved."""
    exec_id = json.load(open(f"{folder(job)}/container-turn.json"))["exec"]
    return api("POST", f"/exec/{exec_id}/start", {"Detach": True, "Tty": False})


def losses():
    scene("10. Main, then a Mini-Mork, is killed during both seats' turns")
    for seat in PLACES:
        tell(seat, "endure", records=600, gap=20)
    for seat in PLACES:
        wait(f"{seat} at work", lambda: len(records(seat, "endure")) > 20)
    during = second_start(turns(FOREMAN)[-1])
    kill_main()
    late = {}
    sender = threading.Thread(target=lambda: late.update(said=said_inside(FOREMAN, "while-away.", "researcher-1")))
    away = container(FOREMAN)
    sender.start()
    time.sleep(1)
    unanswered = sender.is_alive()
    ok, said = carried(FOREMAN, "kept")
    check("a new connection to a host port works while Main is away", ok, said)
    start()
    sender.join(PATIENCE)
    check("a message sent while Main is away waits and is recorded once",
          unanswered and late["said"][0] == 0 and len(messages("while-away.")) == 1, late["said"])
    kept = processes("mini")
    os.kill(kept[f"{HOME}/containers/{away['name']}"], signal.SIGKILL)
    wait("another Mini-Mork", lambda: len(processes("mini")) == 2 and processes("mini") != kept)
    try:
        wait("the port again", lambda: carried(FOREMAN, "kept")[0], 20)
    except TimeoutError:
        pass
    check("a new connection to a host port works with the next Mini-Mork", *carried(FOREMAN, "kept"))
    for seat in PLACES:
        did(seat, "endure")
        begun, wrote = log(seat, "step", "endure"), records(seat, "endure")
        prompts = [e for e in log(seat, "input") if e["pid"] == begun[0]["pid"] and not e["delivered"]]
        check(f"{seat}: one launch, its prompt once, 600 records once each",
              len(begun) == 1 == len(prompts) and wrote == list(range(600)), (len(begun), len(prompts), len(wrote)))
    after = second_start(turns(FOREMAN)[-1])
    check("Docker refuses a second start of a turn's process, while it runs and after",
          during[0] == 409 and after[0] in (404, 409) and len(log(FOREMAN, "step", "endure")) == 1, (during, after))


def lost(seat, what, breaking):
    """Breaks the seat's running turn, and checks that it is reported and not run again before `resume`."""
    step = f"hold-{what}"
    tell(seat, step, records=3, hold=600)
    wait(f"{seat} to hold", lambda: records(seat, step) == [0, 1, 2])
    launch, count, box = log(seat, "launch")[-1], len(turns(seat)), container(seat)
    asks = lambda: [a for a in entities("ask") if a["kind"] == "cut" and a["open"] and a["agent"] == seat]
    breaking(box, launch)
    wait(f"{seat}'s turn to be lost", lambda: agent(seat)["status"]["state"] == "cut", losing=True)
    told = wait("the ask", asks, 20, losing=True)[0]
    time.sleep(5)
    check(f"{what}: the turn is lost, with an ask, and isn't run again by itself",
          "was lost" in told["text"] and len(turns(seat)) == count and not log(seat, "done", step), (told["id"], told["text"]))
    alive = inside(seat, "sh", "-c", f"kill -0 {launch['pid']}", user="0")
    check(f"{what}: its CLI is gone", alive[0] != 0, alive[1])
    ctl("resume", "--agent", seat)
    wait("the next turn, the ask closed", lambda: len(turns(seat)) > count and not asks(), losing=True)
    idle(seat)
    step = f"after-{what}"
    tell(seat, step, run=['cat "$HOME/mine"'], records=5)
    did(seat, step)
    check(f"{what}: `resume` goes on in the same container with its files, the ask closed",
          container(seat)["id"] == box["id"] and not asks() and records(seat, step) == list(range(5))
          and log(seat, "ran", step)[0]["out"].strip() == f"of-{seat.split('/')[1].removesuffix('-1')}")
    return "".join(open(f"{folder(j)}/stdin").read() for j in turns(seat)[count:])


def losing():
    scene("11. Turns that can't be finished")
    kill = lambda box, launch: docker("exec", "-u", "0", box["id"], "sh", "-c", f"kill -9 {launch['parent']}")
    lost(FOREMAN, "holder-killed", kill)
    stop = lambda box, launch: docker("stop", box["id"])
    told = lost(FOREMAN, "container-stopped", stop)
    check("container-stopped: the next turn is told of the restart", "started it again" in told)
    title = "Docker restarted during a turn"
    others = set(docker("ps", "-q", "--no-trunc").stdout.split()) - {container(s)["id"] for s in PLACES}
    if os.environ.get("DEMO_RESTART_DOCKER") != "1":
        return skip(title, "it stops every container of this Docker: set DEMO_RESTART_DOCKER=1")
    if others:
        return skip(title, f"{len(others)} other containers run here")
    restart = lambda box, launch: subprocess.run(["systemctl", "--user", "restart", "docker"], check=True)
    lost(FOREMAN, "docker-restarted", restart)
    tell(RESEARCHER, "again", records=5)
    did(RESEARCHER, "again")
    check("the idle researcher's container works again too", records(RESEARCHER, "again") == list(range(5)))
    for seat in PLACES:
        check(f"{seat} reaches the public sites again", *online(seat))
        check(f"{seat} reaches the host port again", *carried(seat, "kept"))


CODEX_HANDED = "/run/mork/login/auth.json"
CLAIMS = "https://api.openai.com/auth"
MODEL = "gpt-6-luna"


def dying(good):
    scene("12. A CLI that ends without a result, and whose last words hold its access")
    quiet()
    count = len(turns(FOREMAN))
    access("demo-access-dying")
    printed.append(b"demo-access-dying")
    tell(FOREMAN, "dying", die="die")
    wait("its words", lambda: "in it" in open(f"{folder(turns(FOREMAN)[count])}/err.log").read())
    access("demo-access-after")
    within("the new access", lambda: token(FOREMAN) == "demo-access-after")
    reload(good)
    inside(FOREMAN, "sh", "-c", 'touch "$HOME/demo/die"')
    said = wait("the ask", lambda: [a for a in entities("ask") if a["open"] and a["agent"] == FOREMAN], losing=True)
    kept = agent(FOREMAN)["status"]
    check("after new access and a reload, its access is masked in the ask, and the other words are there",
          "standard error had ‹secret› in it" in said[0]["text"], said[0]["text"])
    check("and in the seat's error, with what it wrote on both outputs",
          "standard error had ‹secret› in it" in json.dumps(kept, ensure_ascii=False)
          and "standard output had ‹secret› in it" in json.dumps(kept, ensure_ascii=False), kept)
    resume(FOREMAN)
    idle(FOREMAN)
    traces("that turn", MADE_UP, printed)


def jwt(claims, mark):
    body = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
    return f"e30.{body}.{mark}"


def codex_sign_in(mark, user="1", expires=FAR):
    """Signs Codex in on the host with made-up tokens, or gives its login new access, told apart by `mark`."""
    own = {"chatgpt_account_id": "account-1", "chatgpt_user_id": f"user-{user}", "chatgpt_plan_type": "pro"}
    tokens = {"id_token": jwt({"email": "demo@example.invalid", CLAIMS: own}, "demo-identity"),
              "access_token": jwt({"exp": expires // 1000}, mark),
              "refresh_token": "demo-refresh", "account_id": "account-1"}
    replace(CODEX_LOGIN, {"auth_mode": "chatgpt", "OPENAI_API_KEY": None, "tokens": tokens,
                          "last_refresh": "2026-01-01T00:00:00Z"})


def mark_of(access):
    return access.rsplit(".", 1)[1]


def mark(seat):
    return mark_of(json.loads(inside(seat, "cat", CODEX_HANDED)[1])["tokens"]["access_token"])


def last_login(seat):
    return mark_of(log(seat, "login")[-1]["access"])


def asked(seat, pid):
    """The requests that the Codex of that process was sent."""
    return [e for e in log(seat, "asked") if e["pid"] == pid]


def last_asked(seat):
    return asked(seat, log(seat, "launch")[-1]["pid"])


def methods(requests):
    return [e["method"] for e in requests]


OPENING = ["initialize", "initialized", "account/read"]


def codex():
    scene("13. Codex in the containers")
    quiet()
    for seat in PLACES:
        shown, refused = offers(seat)
        check(f"{seat} is offered the models of Claude, Codex and agy, and a pick of another says why",
              shown == {"claude", "codex", "agy"}
              and all("works in a container" in why for why in refused.values()), refused)
    count = len(turns(FOREMAN))
    replace(CODEX_LOGIN, {"auth_mode": "apikey", "OPENAI_API_KEY": "demo-key"})
    pick(FOREMAN, MODEL, "low")
    tell(FOREMAN, "keyless", records=3)
    ok, said = held_with(FOREMAN, "mork login codex")
    check("with only an API key on the host no turn starts, and the ask names the sign-in",
          ok and len(turns(FOREMAN)) == count, said)
    codex_sign_in("demo-access-c1")
    resume(FOREMAN)
    did(FOREMAN, "keyless")
    check("signed in, the picked Codex does the task", records(FOREMAN, "keyless") == [0, 1, 2])
    codex_logins()
    codex_resumed()
    codex_steered()
    codex_accounts()
    codex_refused()
    traces("Codex's turns", MADE_UP, printed)


def codex_logins():
    pick(RESEARCHER, MODEL, "high")
    for seat, more in ((FOREMAN, {}), (RESEARCHER, {"fail": "the stand-in's refusal", "why": "cyberPolicy"})):
        pause(seat, "together", **more)
    for seat in PLACES:
        text = inside(seat, "cat", CODEX_HANDED)[1]
        login = json.loads(text)
        body = login["tokens"]["id_token"].split(".")[1]
        shown = json.loads(base64.urlsafe_b64decode(body + "=" * (-len(body) % 4)))
        check(f"{seat}'s turn has Codex's access alone, with no refresh token and none of the real identity token",
              sorted(login) == ["auth_mode", "last_refresh", "mork", "tokens"] and login["tokens"]["refresh_token"] == ""
              and list(shown) == [CLAIMS] and len(shown[CLAIMS]) == 3 and "demo-identity" not in text
              and login["mork"]["job"] == turns(seat)[-1]["id"], (sorted(login), shown))
        said = [inside(seat, "sh", "-c", c, user=u)[0] for u in ("node", "0")
                for c in (f"echo x >> {CODEX_HANDED}", f"rm {CODEX_HANDED}")]
        files = inside(seat, "ls", "-A", "/run/mork/login")[1]
        check(f"{seat}'s login folder holds that file alone, which nobody there can change or remove",
              files == "auth.json" and all(said), (files, said))
    before = {s: turns(s)[-1]["id"] for s in PLACES}
    running = lambda: all(turns(s)[-1]["id"] == before[s] and not turns(s)[-1].get("settled") for s in PLACES)
    codex_sign_in("demo-access-c2", expires=int(time.time() * 1000) + 20 * 60000)
    renewed = lambda: all(mark(s).startswith("demo-renewed-") for s in PLACES) and mark(FOREMAN) == mark(RESEARCHER)
    came = within("the renewed access", renewed)
    check("access with 20 minutes left is renewed on the host and reaches both running Codex turns",
          came and running(), [mark(s) for s in PLACES])
    had = mark(FOREMAN)
    codex_sign_in("demo-access-c3", user="2")
    told = lambda: messages("Codex was signed in to another account")
    within("the line on the card", told)
    time.sleep(2)
    check("another user is told once on the card, and both turns go on with what they had",
          len(told()) == 1 and [mark(s) for s in PLACES] == [had] * 2 and running(), [m["text"] for m in told()])
    release(FOREMAN, "together")
    did(FOREMAN, "together")
    count = len(turns(RESEARCHER))
    release(RESEARCHER, "together")
    # On its own login such a refusal goes to the parent and raises no ask.
    ok, said = held_with(RESEARCHER, "the stand-in's refusal")
    time.sleep(5)
    check("a turn whose login was replaced and that ends in an error raises an ask and isn't run again",
          ok and len(turns(RESEARCHER)) == count, said)
    resume(RESEARCHER)
    tell(RESEARCHER, "after", records=1)
    did(RESEARCHER, "after")
    check("the next turn has the new user's access", last_login(RESEARCHER) == "demo-access-c3", last_login(RESEARCHER))
    for seat in PLACES:
        check(f"{seat}'s login is gone after its turn", no_login(seat))


def codex_resumed():
    first = next(e for e in log(FOREMAN, "launch") if "set" in e)
    begun = asked(FOREMAN, first["pid"])
    check("a picked Codex starts a thread with its model and effort",
          methods(begun) == [*OPENING, "thread/start", "turn/start"] and first["args"][-1] == "app-server"
          and (begun[-1]["model"], begun[-1]["effort"]) == (MODEL, "low"), begun[-1])
    inside(FOREMAN, "sh", "-c", 'echo \'model = "other"\' > "$HOME/.mork/codex/config.toml"')
    quiet()
    pick(FOREMAN, MODEL, "medium")
    tell(FOREMAN, "resumed", records=1)
    did(FOREMAN, "resumed")
    then, launch = last_asked(FOREMAN), log(FOREMAN, "launch")[-1]
    check("its next turn resumes that thread with the effort picked since",
          methods(then) == [*OPENING, "thread/resume", "turn/start"] and then[-2]["thread"] == begun[-1]["thread"]
          and [(e["model"], e["effort"]) for e in then[-2:]] == [(MODEL, "medium")] * 2, then[-2:])
    check("neither the image's own OPENAI_ and CODEX_ variables nor settings left in the home reach it",
          launch["set"] == ["CODEX_HOME", "CODEX_REFRESH_TOKEN_URL_OVERRIDE"] and launch["settings"] == "",
          (launch["set"], launch["settings"]))


def codex_steered():
    quiet()
    count = len(turns(FOREMAN))
    inside(FOREMAN, "sh", "-c", 'touch "$HOME/demo/slow"')
    launches = len(log(FOREMAN, "launch"))
    tell(FOREMAN, "guided", records=3, until="enough")
    wait("Codex to be asked for its account",
         lambda: len(log(FOREMAN, "launch")) > launches and "account/read" in methods(last_asked(FOREMAN)))
    kill_mini(FOREMAN)
    inside(FOREMAN, "rm", "/home/node/demo/slow")
    wait("the task", lambda: records(FOREMAN, "guided") == [0, 1, 2])
    kill_mini(FOREMAN)
    steers = lambda: methods(last_asked(FOREMAN)).count("turn/steer")
    tell(FOREMAN, "steer-1", records=1)
    wait("the first message", lambda: steers() == 1)
    kill_mini(FOREMAN)
    tell(FOREMAN, "steer-2", records=1)
    wait("the second message", lambda: steers() == 2)
    inside(FOREMAN, "sh", "-c", 'touch "$HOME/demo/enough"')
    for step in ("guided", "steer-1", "steer-2"):
        wait(f"`{step}`", lambda: records(FOREMAN, step))
    idle(FOREMAN)
    sent = last_asked(FOREMAN)
    ids = [e["id"] for e in sent if "id" in e]
    check("two messages steer one running turn, which does what they say",
          len(turns(FOREMAN)) == count + 1 and records(FOREMAN, "steer-1") == [0] == records(FOREMAN, "steer-2"),
          len(turns(FOREMAN)) - count)
    check("with its Mini-Mork killed before the thread, after the task and after a message, each is sent once",
          methods(sent) == [*OPENING, "thread/resume", "turn/start", "turn/steer", "turn/steer"]
          and len(ids) == len(set(ids)) and len(log(FOREMAN, "launch")) == launches + 1,
          [(e.get("id"), e["method"]) for e in sent])


def codex_accounts():
    inside(RESEARCHER, "sh", "-c", 'touch "$HOME/demo/another"')
    tell(RESEARCHER, "misled", records=1)
    ok, said = held_with(RESEARCHER, "another account")
    check("a Codex that shows another user is never sent a thread or the task",
          ok and methods(last_asked(RESEARCHER)) == OPENING, (said, methods(last_asked(RESEARCHER))))
    inside(RESEARCHER, "rm", "/home/node/demo/another")
    resume(RESEARCHER)
    did(RESEARCHER, "misled")
    check("after `resume` the task is done once", records(RESEARCHER, "misled") == [0])
    inside(RESEARCHER, "sh", "-c", 'touch "$HOME/demo/silent"')
    tell(RESEARCHER, "unshown", records=1)
    did(RESEARCHER, "unshown")
    sent = methods(last_asked(RESEARCHER))
    check("a Codex that shows no account is asked again, and then given the task",
          sent == [*OPENING, "account/read", "thread/resume", "turn/start"] and records(RESEARCHER, "unshown") == [0], sent)


def codex_refused():
    codex_sign_in("demo-access-c4", user="2")
    tell(RESEARCHER, "refused", fail="error sending request for url (http://127.0.0.1:1/none)")
    ok, said = held_with(RESEARCHER, "refused its login")
    before = len(log(RESEARCHER, "login"))
    check("access refused during a turn raises an ask that says so",
          ok and last_login(RESEARCHER) == "demo-access-c4", said)
    resume(RESEARCHER)
    tell(RESEARCHER, "again-in", records=1)
    did(RESEARCHER, "again-in")
    since = [mark_of(e["access"]) for e in log(RESEARCHER, "login")[before:]]
    check("and the seat's next turn starts on access renewed first",
          all(m.startswith("demo-renewed-") for m in since), since)


def report_clones(start_commit):
    scene("14. Scratch isolation, base advance pinning, late seats, recovery, and report-ready")
    quiet()
    # Make scratch edits, a local commit, and a handoff file in the foreman's clone, and an uncommitted file in r1.
    code, scratch_head = inside(
        FOREMAN,
        "sh",
        "-c",
        "cd /work/demo && echo foreman-scratch > scratch-foreman.txt && git add scratch-foreman.txt "
        '&& git commit -qm "Foreman scratch" && echo foreman-handoff > .git/mork/handoff/note.md && git rev-parse HEAD',
    )
    inside(RESEARCHER, "sh", "-c", "cd /work/demo && echo r1-scratch > scratch-r1.txt")
    mirror_has = subprocess.run(
        ["git", "-C", f"{HOME}/mirrors/demo", "cat-file", "-e", scratch_head], capture_output=True
    ).returncode == 0
    repo_has = subprocess.run(
        ["git", "-C", f"{ROOT}/repo", "cat-file", "-e", scratch_head], capture_output=True
    ).returncode == 0
    check("scratch edits and commits stay isolated to each seat's container and never reach Mork or peers",
          code == 0 and scratch_head != start_commit and not mirror_has and not repo_has
          and inside(RESEARCHER, "test", "!", "-e", "/work/demo/scratch-foreman.txt")[0] == 0
          and inside(FOREMAN, "test", "!", "-e", "/work/demo/scratch-r1.txt")[0] == 0, (code, scratch_head))
    # Advance the project's base on the host repository; starting demo-2 fetches it into Mork's mirror.
    write(f"{ROOT}/repo/version.txt", "v2\n")
    write(f"{ROOT}/repo/later.txt", "after-start\n")
    git("add", "-A")
    git("commit", "-qm", "Base advance v2")
    later_commit = git("rev-parse", "HEAD")
    ok, said = ctl("start", CARD2, "--mode", "report", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start {CARD2}: {said}")
    wait("mirror to advance to v2", lambda: subprocess.run(
        ["git", "-C", f"{HOME}/mirrors/demo", "rev-parse", "refs/heads/master"],
        capture_output=True, text=True).stdout.strip() == later_commit)
    wait("demo-2's container", lambda: container(FOREMAN2)["id"])
    did(FOREMAN2, "card2")
    c2_box = container(FOREMAN2)
    c2_ran = [e["out"].strip() for e in log(FOREMAN2, "ran", "card2")]
    check("a new report started after base advance sees the newer commit with no host clone",
          c2_ran == [later_commit, "v2", "after-start"] and not os.path.exists(f"{HOME}/clones/{CARD2}"), c2_ran)
    ok, said = ctl("close", CARD2, "demo close")
    if not ok:
        raise RuntimeError(f"close {CARD2}: {said}")
    wait("demo-2's container to go", lambda: all(x["name"] != c2_box["name"] for x in entities("container")))
    c2_turns = [j for j in turns(FOREMAN2) if not j["spec"].get("container")]
    check("closing demo-2 removes its container, network, and folder with all turns in containers",
          docker("container", "inspect", c2_box["id"], ok=False).returncode != 0
          and docker("network", "inspect", c2_box["name"], ok=False).returncode != 0
          and not os.path.exists(f"{HOME}/containers/{c2_box['name']}") and not c2_turns,
          (c2_box["name"], c2_turns))
    # Renew the card's input file to verify pre-turn renewal too.
    write(f"{HOME}/work/{CARD}/notes/brief.md", "report-input-v2\n")
    c = card()
    check("advancing the base does not refresh the container report or change its starting commit",
          c.get("seeded") == start_commit and c.get("refresh") is None, (c.get("seeded"), c.get("refresh")))
    # Follow-up on existing foreman sees original v1 code, keeps its scratch, receives renewed inputs, and spawns r2.
    late = "Check the original commit.\n" + line(RESEARCHER2, "late", run=[
        "pwd", "git rev-parse HEAD", "git symbolic-ref -q HEAD || echo DETACHED",
        "cat version.txt", "test ! -e later.txt && echo NO_LATER",
        "test ! -e scratch-foreman.txt && echo NO_SCRATCH",
        "test ! -e installed.marker && echo NO_INSTALL",
        "cat /run/mork/inputs/notes/brief.md",
        "test -f /run/mork/skills/delegating/SKILL.md && echo HAS_SKILLS",
    ])
    tell(FOREMAN, "follow-up", run=[
        "pwd", 'echo "$MORK_CLONE"', "cat version.txt", "test ! -e later.txt && echo NO_LATER",
        "git rev-parse HEAD", "git rev-parse origin/master",
        "cat /run/mork/inputs/notes/brief.md",
        f"mork ctl spawn {CARD} researcher '{late}' --difficulty code=2.0",
    ])
    did(FOREMAN, "follow-up")
    f_entries = log(FOREMAN, "ran", "follow-up")
    f_ran = [e["out"].strip() for e in f_entries]
    check("a follow-up on the foreman still sees the original commit, its scratch, and renewed inputs",
          f_ran[:7] == ["/work/demo", "/work/demo", "v1", "NO_LATER", scratch_head, start_commit, "report-input-v2"]
          and f_entries[7]["code"] == 0, (f_ran, f_entries[7] if len(f_entries) > 7 else None))
    wait("the late researcher's container", lambda: container(RESEARCHER2)["id"])
    did(RESEARCHER2, "late")
    r2_ran = [e["out"].strip() for e in log(RESEARCHER2, "ran", "late")]
    check("a late researcher spawned after base advance gets a private detached clone at the original commit",
          container(RESEARCHER2)["id"] not in (container(FOREMAN)["id"], container(RESEARCHER)["id"])
          and r2_ran == ["/work/demo", start_commit, "DETACHED", "v1", "NO_LATER", "NO_SCRATCH", "NO_INSTALL",
                         "report-input-v2", "HAS_SKILLS"], r2_ran)
    # Direct-message seat started after base advance also gets a detached clone at the original commit.
    tell(DM, "dm-check", run=[
        "pwd", "git rev-parse HEAD", "git symbolic-ref -q HEAD || echo DETACHED",
        "cat version.txt", "test ! -e later.txt && echo NO_LATER",
        "test ! -e scratch-foreman.txt && echo NO_SCRATCH",
        "test ! -e installed.marker && echo NO_INSTALL",
        "cat /run/mork/inputs/notes/brief.md",
        "test -f /run/mork/skills/delegating/SKILL.md && echo HAS_SKILLS",
    ])
    wait("the DM seat's container", lambda: container(DM)["id"])
    did(DM, "dm-check")
    dm_ran = [e["out"].strip() for e in log(DM, "ran", "dm-check")]
    known_ids = {container(FOREMAN)["id"], container(RESEARCHER)["id"], container(RESEARCHER2)["id"]}
    check("the foreman DM seat started after base advance gets a detached clone at the original commit",
          container(DM)["id"] not in known_ids
          and dm_ran == ["/work/demo", start_commit, "DETACHED", "v1", "NO_LATER", "NO_SCRATCH", "NO_INSTALL",
                         "report-input-v2", "HAS_SKILLS"], dm_ran)
    # Remove researcher-1's container behind Mork's back and recover it after base advance.
    old_r1 = container(RESEARCHER)
    docker("rm", "-f", old_r1["id"])
    tell(RESEARCHER, "recovered", run=[
        "pwd", "git rev-parse HEAD", "git symbolic-ref -q HEAD || echo DETACHED",
        "cat version.txt", "test ! -e later.txt && echo NO_LATER",
        "test ! -e scratch-r1.txt && echo NO_OLD_SCRATCH",
        "test ! -e installed.marker && echo NO_INSTALL",
        "cat /run/mork/inputs/notes/brief.md",
        "test -f /run/mork/skills/delegating/SKILL.md && echo HAS_SKILLS",
    ])
    held, ask_text = held_with(RESEARCHER, start_commit)
    check("a lost report seat container's ask names the original starting commit", held, ask_text)
    resume(RESEARCHER)
    wait("researcher-1's replacement clone",
         lambda: container(RESEARCHER)["name"] != old_r1["name"] and container(RESEARCHER).get("stands"))
    did(RESEARCHER, "recovered")
    rec_ran = [e["out"].strip() for e in log(RESEARCHER, "ran", "recovered")]
    check("a recreated report seat after container loss gets a fresh detached clone at the original commit",
          container(RESEARCHER)["id"] != old_r1["id"]
          and rec_ran == ["/work/demo", start_commit, "DETACHED", "v1", "NO_LATER", "NO_OLD_SCRATCH", "NO_INSTALL",
                          "report-input-v2", "HAS_SKILLS"], rec_ran)
    # Submit report-ready and verify the report findings and done ask stay intact.
    idle(FOREMAN)
    tell(FOREMAN, "submit-report", outcome="report-ready", message="Report findings at v1.")
    did(FOREMAN, "submit-report")
    ok, shown = ctl("card.show", CARD)
    done_asks = [a for a in entities("ask") if a["open"] and a["place"] == CARD and a["kind"] == "done"]
    done_seqs = {a["seq"] for a in done_asks if a.get("seq") is not None}
    report_hands = [
        m for m in messages("Report findings at v1.")
        if m["place"] == CARD and m["kind"] == "hand" and m["from"] == {"agent": FOREMAN}
        and m["seq"] in done_seqs and m["text"] == "Report findings at v1."
    ]
    check("report-ready completes cleanly with findings recorded",
          ok and bool(done_asks) and bool(report_hands), (ok, done_asks, report_hands, shown[:200]))


def finishing():
    scene("15. The end: done cleanup and no handoff capture")
    cleaned("`done`", lambda: ctl("done", CARD))
    check("no host clone and no handoff files from report containers were saved",
          not os.path.exists(f"{HOME}/clones/{CARD}") and not os.path.exists(f"{HOME}/records/demo/handoffs"))


def run():
    good, bad, start_commit = prepare()
    version = json.loads(subprocess.check_output([BIN, "version", "--json"], env=environment()))
    print(f"Mork {version['commit']}{', built by hand' if version['dirty'] else ''}")
    start()
    refusals()
    opening(start_commit)
    placement()
    requests()
    networks()
    host_ports()
    logins()
    example(good, bad)
    streams()
    losses()
    losing()
    dying(good)
    codex()
    report_clones(start_commit)
    finishing()


play(run)
