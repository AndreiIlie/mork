"""The preview's scenario of docs/container-agents-demo.sh: a full card's preview and demo in its builder's container, from
the card's start to its landing, beside another project whose `host_ports` come to list the preview's port.

usage: preview.py <scratch folder> <image> <the other build's commit>, as common.py says.
"""

import base64
import contextlib
import http.client
import json
import os
import socket
import subprocess
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import builder
import common
from builder import BUILDER, CLONE, FOREMAN, RESEARCHER, asked, begun, card, ends, in_clone, release, round_asked, there
from common import (
    BIN, CARD, HOME, IMAGE, ROOT, SEATS, SOLO_PROJECT, check, cleaned, container, ctl, did, docker, entities,
    environment, folder, git, held_with, host_project, idle, inside, install, kill_main, kill_mini, lay_out, log,
    messages, play, quiet, reload, resume, run_inside, scene, sign_in, start, tell, turns, wait, within, write,
)

LOG = f"{CLONE}/.git/mork-preview.log"
OTHER_SEAT = "solo-1/foreman"  # Of the project whose `host_ports` come to list the preview's port.
SAME_PROJECT = "demo-2/foreman"  # Of another card of the preview's own project.
LEFT, UNRELATED = "86401", "86402"  # What the `sleep` of the preview's own child, and of the seat's, waits for.
# The project's page. It listens on the container's loopback alone, reads its text once, and leaves a child in a session
# of its own. `/exit` has it end by itself.
PAGE = """
const { createHash } = require('crypto')
const { MORK_PORT: port, MORK_CARD: card, MORK_PROJECT: project } = process.env
const page = require('fs').readFileSync('page.txt', 'utf8').trim()
require('child_process').spawn('sleep', ['%(left)s'], { detached: true, stdio: 'ignore' }).unref()
require('fs').writeFileSync('served', page)
const server = require('http').createServer((asked, answer) => {
  if (asked.url === '/exit') setTimeout(() => process.exit(3), 200)
  answer.end(JSON.stringify({ page, pid: process.pid, port, card, project, cwd: process.cwd(), host: asked.headers.host }))
})
server.on('upgrade', (asked, stream) => {
  const accept = createHash('sha1').update(asked.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11')
  stream.on('error', () => {})
  stream.write('HTTP/1.1 101 Switching Protocols\\r\\nUpgrade: websocket\\r\\nConnection: Upgrade\\r\\n' +
    `Sec-WebSocket-Accept: ${accept.digest('base64')}\\r\\n\\r\\n`)
  // Short masked frames only: each comes back unmasked.
  stream.on('data', (d) => {
    const text = d.subarray(6, 6 + (d[1] & 127)).map((b, i) => b ^ d[2 + (i %% 4)])
    stream.write(Buffer.concat([Buffer.from([0x81, text.length]), text]))
  })
})
server.listen(port, '127.0.0.1')
""" % {"left": LEFT}
# What a seat asks of a port of its own loopback: the answer to one request, or how the try ended.
ASK = """
const asked = require('http').get({ host: '127.0.0.1', port: process.argv[1], timeout: 5000, agent: false }, (r) => {
  let all = ''
  r.on('data', (d) => { all += d }).on('end', () => console.log(all))
})
asked.on('error', (e) => console.log('nothing: ' + e.code)).on('timeout', () => asked.destroy(new Error('late')))
"""
first = 0  # The first port that Mork may give a card, which the other project lists with the next one.


def free_ports(many):
    """The first of that many ports in a row which are free on the host now."""
    for low in range(20000, 32000, many):
        with contextlib.ExitStack() as held:
            try:
                for port in range(low, low + many):
                    held.enter_context(socket.create_server(("127.0.0.1", port)))
            except OSError:
                continue
            return low
    raise RuntimeError("no free ports in a row")


@contextlib.contextmanager
def service(port, name):
    """A dummy web server of the host on that port, which answers each request with its name."""
    server, open_ones = socket.create_server(("127.0.0.1", port)), []

    def serve(c):
        with contextlib.suppress(OSError):
            while c.recv(4096):
                c.sendall(f"HTTP/1.1 200 OK\r\nContent-Length: {len(name)}\r\n\r\n{name}".encode())

    def accept():
        with contextlib.suppress(OSError):
            while True:
                open_ones.append(server.accept()[0])
                threading.Thread(target=serve, args=(open_ones[-1],), daemon=True).start()

    threading.Thread(target=accept, daemon=True).start()
    try:
        yield
    finally:
        # Closing alone doesn't end an accept that waits.
        server.shutdown(socket.SHUT_RDWR)
        server.close()
        for c in open_ones:
            c.close()


def port():
    return card()["port"]


def get(path="/"):
    """What the preview says at its link, as a browser on the host asks it: none when it doesn't answer."""
    c = http.client.HTTPConnection("127.0.0.1", port(), timeout=10)
    try:
        c.request("GET", path, headers={"Host": f"{CARD}.localhost:{port()}"})
        return json.loads(c.getresponse().read())
    except (OSError, http.client.HTTPException, ValueError):
        return None
    finally:
        c.close()


def served(page, but=None):
    """Waits until the preview serves that text, from another process than `but`. Returns what it said, or none."""
    said = lambda: (now := get()) and now["page"] == page and now["pid"] != but and now
    return within(f"the preview to serve `{page}`", said, 60) and get()


def is_down(at=None):
    """Whether nothing listens on that port of the host, the preview's if none is given."""
    with socket.socket() as s:
        s.settimeout(5)
        return s.connect_ex(("127.0.0.1", at or port())) != 0


def from_seat(seat, at=None):
    """What the seat's container gets from that port of its own loopback, the preview's if none is given."""
    r = run_inside(seat, "node", "-e", ASK, str(at or port()))
    return r.stdout.strip() or f"exit {r.returncode}: {r.stderr.strip()}"


def gets_nothing(seat):
    said = from_seat(seat)
    return said.startswith("nothing: "), said


def websocket(words):
    """Opens a WebSocket at the link, sends the words in one frame and returns the ones that come back."""
    with socket.create_connection(("127.0.0.1", port()), 10) as s:
        key, mask, text = base64.b64encode(os.urandom(16)).decode(), os.urandom(4), words.encode()
        s.sendall(f"GET / HTTP/1.1\r\nHost: {CARD}.localhost:{port()}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n"
                  f"Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n".encode())
        with s.makefile("rb") as f:
            head = [f.readline()]
            while head[-1].strip():
                head.append(f.readline())
            s.sendall(bytes([0x81, 0x80 | len(text)]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(text)))
            begins = f.read(2)
            return head[0].split()[1] == b"101" and f.read(begins[1]).decode()


def sleeping(seconds):
    """How many processes of the builder's container sleep that long: one, unless something ended them or was doubled."""
    look = ("for p in /proc/[0-9]*; do test \"$(tr '\\0' ' ' < $p/cmdline 2>/dev/null)\" = 'sleep " + seconds
            + " ' && echo one; done; true")
    return len(inside(BUILDER, "sh", "-c", look)[1].splitlines())


def listeners():
    """The addresses on which this host listens on the preview's port, as the kernel writes them."""
    lines = [text.split() for f in ("tcp", "tcp6") for text in open(f"/proc/net/{f}").read().splitlines()[1:]]
    return [w[1].split(":")[0] for w in lines if w[3] == "0A" and int(w[1].split(":")[1], 16) == port()]


def preview(*words):
    ok, said = ctl("preview", CARD, *words)
    if not ok:
        raise RuntimeError(f"preview {' '.join(words)}: {said}")
    return json.loads(said)["preview"]


def lists(entries):
    """Has the other project's `host_ports` list these instead."""
    old = [str(p) for p in other_ports[-1]]
    ok, said = ctl("config.change", json.dumps({"section": "project", "project": "solo", "fields": {
        "host_ports": {"read": {"entries": old}, "value": {"entries": [str(p) for p in entries]}}}}))
    if not ok:
        raise RuntimeError(f"config.change: {said}")
    other_ports.append(entries)


def through_a_wall():
    """What the host's side of a wall's `host_ports` brings from the preview's port. This drives that program as a wall
    does, by a listener that it is handed: no seat of this run has a wall."""
    at = f"{HOME}/demo-wall/job"
    os.makedirs(at, exist_ok=True)
    spec = json.load(open(f"{folder(turns(BUILDER)[-1])}/job.json"))
    write(f"{at}/job.json", json.dumps(spec | {"net": {"domains": [], "host_ports": [port()]}}))
    near, far = socket.socketpair()
    with near, far, socket.create_server(("127.0.0.2", port())) as inner:
        proxy = subprocess.Popen([BIN, "wall-proxy", at], stdin=far, env=environment())
        try:
            socket.send_fds(near, [b"\x01"], [inner.fileno()])
            near.shutdown(socket.SHUT_WR)
            near.settimeout(20)
            if near.recv(1) != b"\x01":
                raise RuntimeError("the wall's proxy didn't begin")
            with socket.create_connection(("127.0.0.2", port()), 20) as c, contextlib.suppress(ConnectionResetError):
                c.sendall(b"GET / HTTP/1.0\r\n\r\n")
                return c.recv(4096).decode()
            return ""
        finally:
            proxy.kill()
            proxy.wait()


def prepare():
    global first
    first = free_ports(8)
    other_ports.append([first, first + 1])
    alone = f'{SEATS}[seats.builder]\nwall = "none"\n[seats.review-foreman]\nwall = "none"\n'
    solo = f'{SOLO_PROJECT}host_ports = {other_ports[-1]}\n[projects.solo.container]\nimage = "{IMAGE}"\n'
    lay_out(f'port_range = "{first}-{first + 7}"', 'preview = "exec node tools/page.js"\nhost_ports = []', alone + solo,
            ["A full card with a page.", "Another card."])
    host_project(["A card of another project."])
    good = install("The other build")
    # Added after `install(...)`, so that OTHER_COMMIT stays fixed.
    os.makedirs(f"{ROOT}/repo/tools")
    write(f"{ROOT}/repo/tools/page.js", PAGE)
    write(f"{ROOT}/repo/page.txt", "first\n")
    write(f"{ROOT}/repo/.gitignore", "node_modules/\nserved\n")
    git("add", "-A")
    git("commit", "-qm", "Add a page")
    sign_in("demo-access-1")
    return good


other_ports = []


def beginning():
    scene("1. The card's port is one that no project lists, and nothing is served before the operator asks")
    ok, said = ctl("start", CARD, "--mode", "full", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    ok, said = ctl("preview", CARD)
    check("a preview asked for before the builder's clone is ready is refused, and stays off",
          not ok and not card().get("preview"), said)
    begun(BUILDER)
    check("the card passes over the two ports that the other project lists", port() == first + 2, port())
    ok, said = ctl("demo", CARD)
    check("a demo at the brief is refused: nothing is built", not ok and "brief" in said, said)
    code, said = inside(BUILDER, "mork", "ctl", "preview", CARD, "restart")
    check("its builder can't turn it on", code != 0 and "is off" in said, said)
    # What a seat leaves running, which no start or stop of the preview may end.
    common.background(BUILDER, f"sleep {UNRELATED}")
    check("nothing listens on its port on the host", is_down())


def serving():
    scene("2. The operator's preview runs in the builder's container, and is at the link on the host's loopback")
    said = preview("start")
    check("the answer comes once it runs, with the link",
          said["running"] and said["url"] == f"http://{CARD}.localhost:{port()}/", said)
    now = served("first")
    check("the page is served by a server that listens on its container's loopback alone",
          now and now["host"] == f"{CARD}.localhost:{port()}", now)
    check("it runs in the clone, with its card, its project and its port",
          now and (now["cwd"], now["card"], now["project"], now["port"]) == (CLONE, CARD, "demo", str(port())), now)
    check("a WebSocket goes through both ways", websocket("over and back") == "over and back")
    check("on the host its port listens on 127.0.0.1 alone", listeners() == ["0100007F"], listeners())
    check("its output is in the clone, where Git doesn't see it", "preview started at" in inside(BUILDER, "cat", LOG)[1]
          and there("status", "--porcelain") == "", there("status", "--porcelain"))
    ran = [j["id"] for _, j in builder.work() if "page.js" in json.dumps(j["spec"])]
    check("no job of Mork's runs it, and the host has no clone of the card",
          not ran and not os.path.exists(f"{HOME}/clones/{CARD}"))


def beside():
    scene("3. Work goes on beside it, and a restart from inside serves what isn't committed yet")
    before = get()
    tell(BUILDER, "beside", run=in_clone(["echo second > page.txt"]), until="go", outcome="working")
    wait("the builder's turn to be under way", lambda: log(BUILDER, "ran", "beside"))
    now = get()
    check("while the builder's turn runs, the page is still served by the same process",
          common.agent(BUILDER)["status"]["state"] == "working" and now == before, now)
    code, said = inside(BUILDER, "mork", "ctl", "preview", CARD, "restart")
    now = served("second", before["pid"])
    check("its builder restarts it from its container during that turn, and the uncommitted text is served",
          code == 0 and now and there("status", "--porcelain") == "M page.txt", said)
    check("the restart ended all that the preview had left running, once, and nothing else of the seat's",
          (sleeping(LEFT), sleeping(UNRELATED)) == (1, 1), (sleeping(LEFT), sleeping(UNRELATED)))
    inside(BUILDER, "sh", "-c", 'touch "$HOME/demo/go"')
    did(BUILDER, "beside")
    for word in ("start", "stop"):
        code, said = inside(BUILDER, "mork", "ctl", "preview", CARD, word)
        check(f"its `{word}` is refused: that is the operator's", code != 0 and get() == now, said)


def seats():
    scene("4. The card's researcher reaches the preview at the same number, and can't command it")
    ends("ask", "working", [f"mork ctl spawn {CARD} researcher 'Look around.' --difficulty code=2.0"])
    begun(RESEARCHER)
    now = get()
    said = from_seat(RESEARCHER)
    check("it gets the page on its own loopback", now and f'"pid":{now["pid"]}' in said, said)
    code, said = inside(RESEARCHER, "mork", "ctl", "preview", CARD, "restart")
    check("its restart is refused", code != 0 and get() == now, said)


def overlapping():
    scene("5. Another project comes to list the preview's port, and no container or wall reaches it there")
    lists([first, first + 1, port()])
    ok, said = ctl("start", "solo-1", "--mode", "report", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    wait("the other project's seat", lambda: turns(OTHER_SEAT))
    idle(OTHER_SEAT)
    with service(first, "a listed service"):
        said = from_seat(OTHER_SEAT, first)
        check("the other project's container reaches a service of the host that its project lists",
              said == "a listed service", said)
    check("on the preview's port, which it lists too, it gets nothing", *gets_nothing(OTHER_SEAT))
    code, said = inside(OTHER_SEAT, "mork", "ctl", "preview", CARD, "restart")
    check("nor can it command the preview", code != 0, said)
    # The file itself, edited with Mork away: now the preview's own project lists the port as well.
    before, at = get(), port()
    kill_main()
    end = time.monotonic() + 20
    while not (closed := is_down(at)) and time.monotonic() < end:
        time.sleep(0.1)
    check("with Mork away the preview ends", closed)
    text = open(f"{ROOT}/mork.toml").read()
    if text.count("host_ports = []") != 1:
        raise RuntimeError("the preview's project has no empty `host_ports` in mork.toml")
    write(f"{ROOT}/mork.toml", text.replace("host_ports = []", f"host_ports = [{port()}]"))
    start()
    now = served("second", before["pid"])
    check("and runs again by itself once Mork is back", now)
    ok, said = ctl("start", "demo-2", "--mode", "report", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    wait("the other card's seat", lambda: turns(SAME_PROJECT))
    idle(SAME_PROJECT)
    check("another card of the project gets nothing on that port", *gets_nothing(SAME_PROJECT))
    check("neither does the other project, still", *gets_nothing(OTHER_SEAT))
    said = through_a_wall()
    check("nor what a wall whose project lists it is brought from the host", said == "", said)
    said = from_seat(RESEARCHER)
    check("the card's own researcher does", now and f'"pid":{now["pid"]}' in said, said)
    ok, said = ctl("close", "demo-2", "only its container was wanted")
    if not ok:
        raise RuntimeError(f"close: {said}")


def stopping():
    scene("6. A stop ends the preview alone, and its port is then one like any other")
    said = preview("stop")
    check("nothing listens on it any more", not said["on"] and not said["running"] and is_down(), said)
    check("what the preview had started is gone, and what the seat had started goes on",
          (sleeping(LEFT), sleeping(UNRELATED)) == (0, 1), (sleeping(LEFT), sleeping(UNRELATED)))
    check("the card's researcher gets nothing there either", *gets_nothing(RESEARCHER))
    with service(port(), "the host's own"):
        said = from_seat(OTHER_SEAT), through_a_wall()
        check("a service of the host's own on that port is reached by the project that lists it, and by a wall",
              said[0] == "the host's own" and said[1].endswith("the host's own"), said)
        with socket.create_connection(("127.0.0.1", port()), 10) as c:
            c.sendall(b"GET / HTTP/1.1\r\n\r\n")
            heard = c.recv(4096)
            ok, said = ctl("preview", CARD, "start")
            c.sendall(b"GET / HTTP/1.1\r\n\r\n")
            check("while that service has the port, a start is refused and the service's connection goes on",
                  not ok and str(port()) in said and c.recv(4096) == heard and not card().get("preview"), said)
        said = from_seat(RESEARCHER)
        check("the card's researcher isn't led to that service", said.startswith("nothing: "), said)
    said = preview()
    check("once the port is free the preview starts there again", said["running"] and served("second"), said)


def lasting(good):
    scene("7. It comes back by itself after a reload or the loss of a Mini-Mork, but not when it ends by itself")
    before = get()
    reload(good)
    check("after a reload to the other build it is served again", served("second", before["pid"]))
    check("once: the one before it is gone", sleeping(LEFT) == 1, sleeping(LEFT))
    before = get()
    kill_mini(BUILDER)
    check("after its Mini-Mork was killed it is served again", served("second", before["pid"]))
    check("once, too, and what the seat started goes on", (sleeping(LEFT), sleeping(UNRELATED)) == (1, 1),
          (sleeping(LEFT), sleeping(UNRELATED)))
    get("/exit")
    down = within("the port to close", is_down)
    time.sleep(5)
    check("one that ends by itself stays down, though the card still has it on",
          down and is_down() and card()["preview"] and sleeping(LEFT) == 0, sleeping(LEFT))
    logged = "".join(open(f"{at}/{n}", errors="replace").read() for at, _, names in os.walk(f"{HOME}/logs") for n in names)
    check("Mork's log says so", f"{CARD}'s preview ended (" in logged)
    code, said = inside(BUILDER, "mork", "ctl", "preview", CARD)
    check("its builder starts it again, as it is still on", code == 0 and served("second"), said)


def losing():
    scene("8. A container that Docker lost takes the preview with it, and the next one gets it again")
    quiet()
    old, before = container(BUILDER), get()
    docker("rm", "-f", old["id"])
    check("nothing listens on the port once it is gone", within("the port to close", is_down))
    tell(BUILDER, "after", outcome="working")
    held_with(BUILDER, old["stands"])
    resume(BUILDER)
    wait("a new clone", lambda: container(BUILDER)["name"] != old["name"] and container(BUILDER).get("stands"))
    did(BUILDER, "after")
    now = served("first", before["pid"])
    check("the new container serves the commit that its clone was made at", now)
    said = from_seat(RESEARCHER)
    check("and the card's researcher, whose own container stayed, reaches it there",
          now and f'"pid":{now["pid"]}' in said, said)


def building():
    scene("9. The work is built with the preview on, and a demo is asked of the builder")
    outline = "'The page | Change its text | backend=2.0'"
    ends("outline", "brief-ready", [f"mork ctl deliverables {CARD} {outline}"], handoff="Change page.txt.")
    wait("the outline's approval to be asked",
         lambda: any(a["open"] and a["kind"] == "approve-brief" for a in entities("ask")))
    ok, said = ctl("approve", CARD)
    if not ok:
        raise RuntimeError(f"approve: {said}")
    wait("the planning turn", lambda: asked("Plan the next deliverable"))
    ends("plan", "brief-ready")
    wait("the request to build", lambda: asked("Build it"))
    idle(BUILDER)
    before = get()
    ok, said = ctl("demo", CARD)
    told = within("the builder to be asked", lambda: asked("Prepare a demo"))
    check("`demo` restarts it and asks the builder for the link and a reminder of the change",
          ok and told and before and served("first", before["pid"])
          and f"http://{CARD}.localhost:{port()}/" in asked("Prepare a demo")[0]["text"], said)
    idle(BUILDER)
    ends("built", "built", ["echo third > page.txt", "git commit -qam 'Change the text'", f"mork ctl preview {CARD} restart"],
         review=2.0)
    round_asked(1)
    head = there("rev-parse", "HEAD")
    check("the commit is taken and its suite counts with the preview on, whose own files Git doesn't see",
          card()["head"] == head and served("third"), there("status", "--porcelain"))
    return head


def reviewed():
    scene("10. The linked review's seat gets nothing of the preview")
    common.PLACES[FOREMAN] = builder.REVIEW
    check("the port leads nowhere in its container, though the project lists it", *gets_nothing(FOREMAN))
    code, said = inside(FOREMAN, "mork", "ctl", "preview", CARD, "restart")
    check("and its restart is refused", code != 0 and get(), said)


def landing(head):
    scene("11. The card lands, and nothing of its preview is left")
    at = port()

    def passes():
        tell(FOREMAN, "pass", outcome="review-pass")
        wait("the landing", lambda: card()["stage"] == "done")
        ok, said = ctl("done", "solo-1")
        return ok and git("rev-parse", "master") == head, said

    cleaned("the landing", passes)
    check("its port is closed", is_down(at))
    hosts = "".join(open(f"/proc/{p}/cmdline", errors="replace").read() for p in filter(str.isdigit, os.listdir("/proc"))
                    if os.path.exists(f"/proc/{p}/cmdline"))
    check("no process of the preview is left", f"sleep\0{LEFT}\0" not in hosts and "tools/page.js" not in hosts)


def run():
    good = prepare()
    start()
    common.PLACES.clear()
    common.PLACES[BUILDER] = CARD
    beginning()
    serving()
    beside()
    seats()
    overlapping()
    stopping()
    lasting(good)
    losing()
    head = building()
    reviewed()
    landing(head)


if __name__ == "__main__":
    play(run)
