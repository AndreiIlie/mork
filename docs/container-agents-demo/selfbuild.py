"""The self-build scenario of docs/container-agents-demo.sh: Mork builds itself in a new container for each release.

usage: selfbuild.py <scratch folder> <image> <not used>, as common.py says, and DEMO_SOURCE, a checkout of Mork.

Mork's own project is first a small crate whose linker, selfbuild/cc.sh, puts out the real program under the commit
that is built: what is installed and pinned is a real Mork, made in seconds. The last scene builds the real source.
"""

import json
import os
import shutil
import signal
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import common
from common import (
    BIN, HOME, IMAGE, ROOT, SEATS, check, ctl, docker, entities, environment, folder, git, idle, inside, inspect,
    kill_main, lay_out, messages, play, processes, reload, rows, scene, sign_in, skip, start, tell, turns, wait, write,
)

SOURCE = os.path.realpath(os.environ["DEMO_SOURCE"])
HERE = os.path.dirname(os.path.realpath(__file__))
SECTION = f'[projects.demo.container]\nimage = "{IMAGE}"\n'
CONFIG = f"{ROOT}/mork.toml"
CLONE = "/work/demo"
HAND = {"changes": ["One file is added."], "code_shape": ["No module changes."]}
# Longer than Mork takes between two looks at the base.
LOOK = 25
# Under the most that a build may bring back.
BIG = 400 << 20
BEFORE = set()  # Another Mork's builds, which this run leaves alone.
WEB = {
    "web/package.json": json.dumps({"name": "demo", "version": "1.0.0", "scripts": {"build": "sh build.sh"}}),
    "web/package-lock.json": json.dumps({"name": "demo", "version": "1.0.0", "lockfileVersion": 3,
                                         "packages": {"": {"name": "demo", "version": "1.0.0"}}}),
    "web/build.sh": "mkdir -p dist/assets && echo page > dist/index.html && echo code > dist/assets/main.js\n",
}


# What Mork, Docker and the installed builds say of a build.


def builds(commit=None):
    """The build jobs in order, one that was refused included."""
    jobs = [json.loads(d) for (d,) in rows("select data from jobs order by rowid")]
    ours = [j for j in jobs if j["owner"] == "mork/build"]
    of = lambda j: (j.get("purpose") or {}).get("commit") or j["spec"]["env"].get("MORK_BUILD_COMMIT")
    return [j for j in ours if commit in (None, of(j))]


def job(name):
    return next(j for j in builds() if j["id"] == name)


def asked(commit):
    ok, said = ctl("build", commit)
    if not ok:
        raise RuntimeError(f"build: {said}")
    return json.loads(said)["build"]["job"]


def settled(name):
    """How the build ended, once it has: `applied`, or why not."""
    end = wait(f"{name} to settle", lambda: job(name).get("settled"))
    return end.get("words") or end["outcome"]


def own(name):
    """The folder of that build's own, and its order while it is there."""
    at = f"{HOME}/builds/src/{name}"
    return at, json.load(open(f"{at}/order.json"))


def running(name):
    """The name of the build's container, once its build is held."""
    box = own(name)[1]["container"]
    wait("the build to be held", lambda: docker("exec", box, "sh", "-c", "ls -d /tmp/tmp.*/target/release/deps/mork-*",
                                                ok=False).returncode == 0)
    return box


def ended(pid):
    try:
        return open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0] == "Z"
    except (FileNotFoundError, ProcessLookupError):
        return True


def go(box):
    docker("exec", box, "touch", "/tmp/go")


def left(kind):
    """Those of builds, but for the ones that were there before this run."""
    made = docker(kind, "ls", *(["-a"] if kind == "container" else []), "--filter", "label=mork.build", "--format",
                  "{{.Names}}" if kind == "container" else "{{.Name}}").stdout.split()
    return [name for name in made if name not in BEFORE]


def remains(home=HOME):
    """This run's containers and networks of builds, and that home's folders of them."""
    return left("container"), left("network"), os.listdir(f"{home}/builds/src")


def clean():
    """Waits until nothing of an ended build is left, and says what is."""
    try:
        wait("the clean-up", lambda: not any(remains()))
    except TimeoutError:
        pass
    return remains()


def pinned():
    """The pin, and where the shortcut leads."""
    return open(f"{HOME}/pin").read().strip(), os.readlink(f"{ROOT}/user/.local/bin/mork")


def is_pinned(commit):
    return pinned() == (commit, f"{HOME}/builds/{commit}/mork")


def installed(commit):
    at = f"{HOME}/builds/{commit}"
    return sorted(os.path.relpath(f"{d}/{n}", at) for d, _, names in os.walk(at) for n in names)


def commit(subject, files=(), gone=(), side=False):
    """Commits that to the checkout: on its base, or on a side branch, which leaves the base where it is."""
    if side:
        git("checkout", "-q", "-B", "side")
    for name, text in dict(files).items():
        os.makedirs(os.path.dirname(f"{ROOT}/repo/{name}"), exist_ok=True)
        write(f"{ROOT}/repo/{name}", text)
    for name in gone:
        git("rm", "-rq", name)
    git("add", "-A")
    git("commit", "-qm", subject)
    made = git("rev-parse", "HEAD")
    if side:
        git("checkout", "-q", "master")
    return made


def launched(home, after=0):
    """The `build` jobs recorded in `logs/processes.log` after byte offset `after`."""
    path = f"{home}/logs/processes.log"
    if not os.path.exists(path):
        return []
    with open(path) as f:
        f.seek(after)
        return [e for e in (json.loads(line) for line in f if line.strip()) if e.get("kind") == "build"]


def in_container(ran, home):
    if len(ran) != 1:
        return False
    argv = ran[0]["argv"]
    return (ran[0]["walled"] is False and len(argv) >= 3 and argv[-2] == "container-build"
            and argv[-1].startswith(f"{home}/builds/src/"))


def refused(what, name, commit, before, says=""):
    """Checks that a build failed with those words, installed nothing, moved no pin and left nothing."""
    words = settled(name)
    wrong = [n for n in os.listdir(f"{HOME}/builds") if n == commit or n.startswith(f".{commit}.tmp-")]
    after = clean()
    check(f"{what}: the build fails, installs nothing and leaves the pin, the shortcut and Docker as they were",
          words != "applied" and says in words and not wrong and pinned() == before and not any(after),
          (words, wrong, after))


# The scenes.


def prepare():
    BEFORE.update(left("container") + left("network"))
    seats = f'{SEATS}[seats.builder]\nwall = "none"\n[seats.review-foreman]\nwall = "none"\n'
    lay_out("", 'forge = { kind = "local" }', seats, ["A full card.", "Another full card."])
    sign_in("demo-access-1")
    real = json.loads(subprocess.check_output([BIN, "version", "--json"], env=environment()))["commit"]
    shutil.copy(BIN, f"{ROOT}/repo/mork.bin")
    shutil.copy(f"{HERE}/selfbuild/cc.sh", f"{ROOT}/repo/cc.sh")
    print(f"Mork {real}, {os.confstr('CS_GNU_LIBC_VERSION')}, {os.cpu_count()} processors")
    return commit("Add the crate", {
        "real": real,
        # The image brings some, as the builder's run needs.
        ".gitignore": "node_modules/\n",
        "Cargo.toml": '[package]\nname = "mork"\nversion = "0.1.0"\nedition = "2021"\n',
        "Cargo.lock": 'version = 4\n\n[[package]]\nname = "mork"\nversion = "0.1.0"\n',
        ".cargo/config.toml": '[target.x86_64-unknown-linux-gnu]\nlinker = "./cc.sh"\n',
        "src/main.rs": "fn main() {}\n",
        **WEB,
    })


def by_hand(first):
    scene("1. A build by hand, with web pages, runs in a container of its own")
    name = asked("master")
    end = settled(name)
    spec = job(name)["spec"]
    check("it is built, by a job that ran only Docker's client on the host",
          end == "applied" and spec["wall"] == "none" and spec["argv"][1] == "container-build", (end, spec["argv"][1:]))
    pages = ["manifest.json", "mork", "web/dist/assets/main.js", "web/dist/index.html"]
    check("the program, its manifest and its web pages are installed", installed(first) == pages, installed(first))
    after = clean()
    check("its container, network and folder are gone", not any(after), after)
    ok, said = ctl("pin", first)
    check("it can be pinned", ok and is_pinned(first), said)
    reload(first)
    check("and Mork reloads to it", ctl("status")[0] and os.readlink(f"/proc/{common.main.pid}/exe")
          == f"{HOME}/builds/{first}/mork", os.readlink(f"/proc/{common.main.pid}/exe"))


def by_itself():
    scene("2. A new commit on the base, without web pages, is found, built in a container and pinned")
    tip = commit("Remove the web pages", gone=["web"])
    wait("its build", lambda: builds(tip))
    end = settled(builds(tip)[0]["id"])
    wait("the pin", lambda: is_pinned(tip))
    made = builds(tip)
    spec = made[0]["spec"]
    check("it is built once, in a container, and pinned",
          end == "applied" and len(made) == 1 and spec["wall"] == "none" and spec["argv"][1:2] == ["container-build"],
          (end, len(made), spec["wall"], spec["argv"][1:]))
    check("no web pages are installed", installed(tip) == ["manifest.json", "mork"], installed(tip))
    check("nothing is left", not any(clean()))


def isolated():
    scene("3. What a build's container is given")
    held = commit("Hold the build", {"held": "", **WEB}, side=True)
    first, second = asked(held), asked(held)
    boxes = [running(first), running(second)]
    seen = inspect(boxes[0])
    host, config = seen["HostConfig"], seen["Config"]
    check("no mount, no published port, a network of its own and the shared limit",
          not seen["Mounts"] and not host["PortBindings"] and host["NetworkMode"] == boxes[0]
          and host["CgroupParent"] == common.SLICE and not host["Privileged"], host["CgroupParent"])
    of_image = json.loads(docker("image", "inspect", IMAGE).stdout)[0]["Config"]["Env"]
    given = sorted(set(config["Env"]) - set(of_image))
    check("no variable but the commit's and the web pages'",
          given == [f"MORK_BUILD_COMMIT={held}", "MORK_BUILD_WEB=1"], given)
    never = f"/run/mork /var/run/docker.sock /run/docker.sock {ROOT} $HOME/.claude $HOME/.codex /tmp/tmp.*/src/.git"
    looked = docker("exec", boxes[0], "sh", "-c", f"ls -d {never} 2>/dev/null", ok=False).stdout.split()
    check("no socket, folder of the host, login or Git repository inside", not looked, looked)
    archives = [f"{own(n)[0]}/source.tar" for n in (first, second)]
    check("two builds of one commit have a container and an archive each",
          boxes[0] != boxes[1] and archives[0] != archives[1] and all(map(os.path.exists, archives)))
    go(boxes[0])
    one = settled(first)
    made = os.stat(f"{HOME}/builds/{held}/mork").st_ino
    go(boxes[1])
    two = settled(second)
    check("both end well, and what the first installed stays", one == two == "applied"
          and os.stat(f"{HOME}/builds/{held}/mork").st_ino == made, (one, two))
    check("a commit that isn't on the base isn't pinned", pinned()[0] != held)
    check("nothing is left", not any(clean()))


def failures():
    scene("4. A build that fails changes nothing")
    before = pinned()
    page = WEB["web/build.sh"]
    tries = {
        "a compile error": ({"src/main.rs": "fn main() { nothing }\n"}, "could not compile"),
        "a link among the web pages": ({**WEB, "web/build.sh": page + "ln -s /etc/passwd dist/link\n"}, "neither"),
        "a glibc that is too new": ({"newer": ""}, "GLIBC_2.99 of libm.so.6"),
    }
    for what, (files, says) in tries.items():
        made = commit(what, files, side=True)
        refused(what, asked(made), made, before, says)
    big = commit("big", {**WEB, "web/build.sh": page + f"truncate -s {BIG} dist/big\n"}, side=True)
    name = asked(big)
    box = own(name)[1]["container"]
    part, client = f"{folder({'id': name})}/io/web-dist/big", lambda: processes("container-build")[own(name)[0]]
    wait("its results to begin", lambda: os.path.exists(part))
    # A client that doesn't read holds the container where it is, and `docker kill` too, until Docker has sent the rest.
    reader, init = client(), inspect(box)["State"]["Pid"]
    os.kill(reader, signal.SIGSTOP)
    try:
        whole = os.path.getsize(part) == BIG
        kill = subprocess.Popen(["docker", "kill", box], stdout=subprocess.DEVNULL)
        wait("the container's end", lambda: ended(init), 30)
    finally:
        os.kill(reader, signal.SIGCONT)
    if kill.wait(30):
        raise RuntimeError(f"docker kill: {kill.returncode}")
    check("a large file was on its way out", not whole)
    refused("a container that is killed while its results come out", name, big, before, "was killed")
    config = open(CONFIG).read()
    write(CONFIG, config.replace(IMAGE, "mork-demo-none:1"))
    reload(before[0])
    refused("an image that isn't there", asked(big), big, before, "Mork never pulls")
    write(CONFIG, config)
    reload(before[0])


def interruptions():
    scene("5. A build that is cut, and one that outlives Mork")
    before = pinned()
    client = lambda name: processes("container-build")[own(name)[0]]
    supervisor = lambda name: json.load(open(f"{folder({'id': name})}/claim.json"))["pid"]
    ways = {"its client is killed": (client, signal.SIGKILL), "it is stopped": (supervisor, signal.SIGTERM)}
    for what, (whose, how) in ways.items():
        made = commit(what, {"held": what}, side=True)
        name = asked(made)
        running(name)
        os.kill(whose(name), how)
        refused(what, name, made, before)
    made = commit("Mork is killed during it", {"held": "during"}, side=True)
    name = asked(made)
    box = running(name)
    kill_main()
    start()
    still = left("container") == [box]
    go(box)
    end = settled(name)
    check("Mork is killed and started again during a build: the same container goes on, and it is installed once",
          still and end == "applied" and len(builds(made)) == 1 and bool(installed(made)) and not any(clean()), end)
    made = commit("It ends without Mork", {"held": "without"}, side=True)
    name = asked(made)
    box = running(name)
    kill_main()
    go(box)
    limit = time.monotonic() + common.PATIENCE
    while not os.path.exists(f"{folder({'id': name})}/exit.json") and time.monotonic() < limit:
        time.sleep(0.1)
    absent = not os.path.exists(f"{HOME}/builds/{made}")
    start()
    check("a build that ends while Mork is away is installed at its start", absent and settled(name) == "applied"
          and bool(installed(made)) and not any(clean()))
    docker_away(before)


def docker_away(before):
    title = "Docker is away when a build ends"
    if os.environ.get("DEMO_RESTART_DOCKER") != "1":
        return skip(title, "it stops every container of this Docker: set DEMO_RESTART_DOCKER=1")
    if others := docker("ps", "-q").stdout.split():
        return skip(title, f"{len(others)} other containers run here")
    made = commit(title, {"held": "away"}, side=True)
    name = asked(made)
    running(name)
    service = lambda does: subprocess.run(["systemctl", "--user", does, "docker"], check=True)
    service("stop")
    try:
        end = settled(name)
        kept = os.path.exists(own(name)[0])
        kill_main()
    finally:
        service("start")
    wait_docker = time.monotonic() + common.PATIENCE
    while docker("info", ok=False).returncode and time.monotonic() < wait_docker:
        time.sleep(0.5)
    there = left("container")
    start()
    after = clean()
    check(f"{title}: it fails, its folder stays, and Mork's next start removes what is left",
          end != "applied" and kept and bool(there) and not any(after) and pinned() == before,
          (end, kept, there, after))


def lands(card, before_pass=lambda: None):
    """Takes a full card from its start to its landing, and returns the commit that landed."""
    builder, foreman = f"{card}/builder", f"branch-demo-{card}/foreman"
    of = lambda name: next(c for c in entities("card") if c["id"] == name)
    told = lambda headline: [m for m in messages("") if m["headline"] == headline and m["place"] == card]

    def takes(seat, step, outcome, run=(), **reply):
        wait(f"{seat}'s turn", lambda: turns(seat))
        idle(seat)
        tell(seat, step, run=[f"cd {CLONE} && {c}" for c in run], outcome=outcome, hand=HAND, reply=reply)

    ok, said = ctl("start", card, "--mode", "full", "--difficulty", "2.0")
    check("a full card of Mork's own project starts", ok, said)
    if not ok:
        raise RuntimeError(said)
    outline = f"mork ctl deliverables {card} 'One file | Add it | backend=2.0'"
    takes(builder, "outline", "brief-ready", [outline], handoff="Begin.")
    wait("the outline's approval to be asked", lambda: any(
        a["open"] and a["kind"] == "approve-brief" and a["place"] == card for a in entities("ask")))
    ok, said = ctl("approve", card)
    if not ok:
        raise RuntimeError(f"approve: {said}")
    wait("the planning turn", lambda: told("Plan the next deliverable"))
    takes(builder, "plan", "brief-ready")
    wait("the request to build", lambda: told("Build it"))
    idle(builder)
    tried = [inside(builder, "mork", "ctl", *words) for words in (["build", "master"], ["pin", "master"], ["reload"])]
    check("its seat is refused `build`, `pin` and `reload`", all(code for code, _ in tried), tried)
    work = [f"echo {card} > {card}.txt", f"git add {card}.txt", "git commit -qm One"]
    takes(builder, "one", "built", work, review=2.0)
    wait("its review's round", lambda: of(f"branch-demo-{card}")["review"]["rounds"][-1].get("asked"))
    before_pass()
    takes(foreman, "pass", "review-pass")
    wait("the landing", lambda: of(card)["stage"] == "done")
    return git("rev-parse", "master")


def landing():
    scene("6. A full card of Mork's own project lands, and its landing owes a build in a container")
    tip = lands("demo-1")
    wait("its build", lambda: builds(tip))
    end = settled(builds(tip)[0]["id"])
    wait("the pin", lambda: is_pinned(tip))
    made = builds(tip)
    owed = made[0]["purpose"]
    check("it is built once, in a container, and pinned", end == "applied" and len(made) == 1
          and owed.get("contained") is True and made[0]["spec"]["argv"][1] == "container-build", owed)
    kept = "demo-1.txt" in git("ls-tree", "--name-only", tip)
    check("the build is of the card's commit", kept and not any(clean()))


def without_section():
    scene("7. The section goes before a container card lands: its build is refused, and never made on the host")
    before, config = pinned(), open(CONFIG).read()

    def drop():
        write(CONFIG, config.replace(SECTION, ""))
        reload(before[0])

    tip = lands("demo-2", drop)
    wait("its build", lambda: builds(tip))
    end = settled(builds(tip)[0]["id"])
    said = wait("the word in main", lambda: messages("Put that section back"))
    check("the commit has landed, its build is refused, and main says what to do",
          end != "applied" and len(said) == 1 and tip[:7] in said[0]["text"], said[0]["text"])
    time.sleep(LOOK)
    kill_main()
    start()
    time.sleep(LOOK)
    check("Mork's looks at the base, before and after a restart, start no build, and the pin and the shortcut stay",
          len(builds(tip)) == 1 and pinned() == before and not os.path.exists(f"{HOME}/builds/{tip}")
          and not os.listdir(f"{HOME}/builds/src"), len(builds(tip)))
    write(CONFIG, config)
    reload(before[0])
    name = asked(tip)
    check("with the section back, a retry builds in a container and is pinned", settled(name) == "applied"
          and job(name)["spec"]["argv"][1] == "container-build" and is_pinned(tip) and not any(clean()))


def without_mork():
    scene("8. `mork build` with no engine running")
    made = commit("Build without an engine", {"alone.txt": ""}, side=True)
    kill_main()
    log_path = f"{HOME}/logs/processes.log"
    before = os.path.getsize(log_path) if os.path.exists(log_path) else 0
    r = subprocess.run([BIN, "build", made], env=environment(), capture_output=True, text=True)
    ran = launched(HOME, before)
    after = remains()
    check("it builds in a container and leaves nothing",
          r.returncode == 0 and bool(installed(made)) and in_container(ran, HOME) and not any(after),
          (r.stderr.strip(), ran, after))


def real_source():
    scene("9. The real source, cold, and the program that comes of it")
    home, commit, config = f"{ROOT}/real", subprocess.check_output(
        ["git", "-C", SOURCE, "rev-parse", "HEAD"], text=True).strip(), f"{ROOT}/real.toml"
    os.makedirs(home, mode=0o700)
    settings = open(CONFIG).read()
    write(config, settings.replace(f'repo = "{ROOT}/repo"', f'repo = "{SOURCE}"'))
    env = environment() | {"MORK_HOME": home, "MORK_CONFIG": config}
    began = time.monotonic()
    r = subprocess.run([BIN, "build", commit], env=env, capture_output=True, text=True)
    took, at, ran = time.monotonic() - began, f"{home}/builds/{commit}", launched(home)
    pages = os.path.exists(f"{at}/web/dist/index.html")
    check(f"{commit} is built in a container with its web pages in {took:.0f} s",
          r.returncode == 0 and pages and in_container(ran, home), (r.stderr.strip()[-600:], ran))
    after = remains(home)
    check("nothing is left", not any(after), after)
    said = json.loads(subprocess.check_output([f"{at}/mork", "version", "--json"], env=env))
    check("the installed program runs on this host and names its commit",
          said["commit"] == commit and not said["dirty"], said)
    # With no project of its own it starts no build.
    write(config, settings.replace('project = "demo"\n', "", 1))
    log = open(f"{ROOT}/real.log", "w")
    engine = subprocess.Popen([f"{at}/mork", "--no-browser"], env=env, cwd=ROOT, stdout=log, stderr=log)
    status = lambda: subprocess.run([f"{at}/mork", "ctl", "status"], env=env, capture_output=True).returncode == 0
    limit, up = time.monotonic() + common.PATIENCE, False
    while engine.poll() is None and time.monotonic() < limit and not (up := status()):
        time.sleep(0.2)
    check("and starts as a Mork that answers", up, open(f"{ROOT}/real.log").read()[-600:])
    engine.terminate()
    engine.wait(20)


def run():
    first = prepare()
    start()
    common.PLACES.clear()
    by_hand(first)
    by_itself()
    isolated()
    failures()
    interruptions()
    landing()
    without_section()
    without_mork()
    real_source()


if __name__ == "__main__":
    play(run)
