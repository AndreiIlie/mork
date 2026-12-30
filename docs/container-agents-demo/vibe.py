"""The scenario of docs/container-agents-demo.sh with DEMO_VIBE=1: the real Vibe as the only CLI, in the containers and
on the host, with made-up accounts at a stand-in for Mistral.

usage: vibe.py <scratch folder> <image> "", as common.py says, with REAL_CLIS naming the folder of the host's
vibe-app-server, DEMO_PROVIDER_PORT the port that the image's proxy setting names, <scratch folder>/provider made by
mistral.py, and MORK_BIN a build that reads Vibe's billing at DEMO_MISTRAL_API.
"""

import json
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import common
from common import (
    BIN, CARD, FOREMAN, HOME, LOGINS, PLACES, RESEARCHER, ROOT, SEATS, agent, asks, check, cleaned, container, ctl,
    docker, entities, environment, folder, idle, inside, lay_out, line, no_login, offers, pick, play, replace, resume,
    rows, scene, skip, start, tell, traces, turns, wait, within,
)
from mistral import ENTRY, HEAD, USED, Mistral
from provider import Account, mark

OTHER_CARD = "demo-2"
LOGIN = f"{LOGINS}/vibe/oidc_tokens.json"
HANDED = "/run/mork/login/oidc_tokens.json"
STATE = "/home/node/.mork/vibe"
COPY, PART = f"{STATE}/oidc_tokens.json", f"{STATE}/.oidc_tokens.json.mork"
HOUR = 3600
UNSURE = "copy of Vibe's login may still be in it"
# What the container's own check says of a folder that another user has.
WHY = "Permission denied"
SECRETS = [b"demo-access-", b"demo-refresh-", HEAD.encode(), b"image-key"]
# The variables that the demo's image has on purpose, which Docker tells of each of its containers.
IMAGE_KEYS = [f"{name}_API_KEY=image-key" for name in ("OPENAI", "ANTHROPIC", "MISTRAL")]
mistral = None
anna, beth = Account("vibe", "anna", 0.05), Account("vibe", "beth", 0.05)
_base_environment = common.environment


def vibe_environment():
    env = {k: v for k, v in _base_environment().items() if not k.startswith(("VIBE_", "MISTRAL_"))}
    env.pop("HTTP_PROXY", None)
    env.pop("ALL_PROXY", None)
    env["NO_PROXY"] = "127.0.0.1,localhost"
    return env | ({"DEMO_MISTRAL_API": f"http://127.0.0.1:{mistral.billing}"} if mistral else {})


common.environment = environment = vibe_environment


def short(seat):
    return seat.split("/")[-1]


# The login on the host, and what a container has of it.


def sign_in(account, seconds=HOUR):
    """What `mork login vibe` leaves."""
    replace(LOGIN, mistral.sign_in(account, seconds))
    return on_host()


def entry(text):
    return json.loads(json.loads(text)["entries"][ENTRY])


def on_host():
    return mark(entry(open(LOGIN).read())["id_token"])


def refuse(access):
    """Mistral takes that access no longer."""
    mistral.refused.update(t for t in list(mistral.access) if mark(t) == access)


def holds(seat, at):
    """What marks the access in that file of the seat's container, or none."""
    code, text = inside(seat, "cat", at, user="0")
    return mark(entry(text)["id_token"]) if code == 0 else None


def note(seat):
    return os.path.exists(f"{HOME}/containers/{container(seat)['name']}/host/vibe-copy")


def bare(seat, what):
    """Checks that nothing of a login is left for the seat: neither what it was handed, nor the copy, nor a part."""
    left = lambda: [f for f in inside(seat, "ls", "-A", STATE, user="0")[1].split() if f"{STATE}/{f}" in (COPY, PART)]
    gone = no_login(seat) and within("the copy to go", lambda: not left() and not note(seat), losing=True)
    check(f"{what}: {seat}'s container has no handed login, no copy and no part of one", gone, (left(), note(seat)))


# The seats' turns.


def ran(step):
    return f'echo {step} >> "$HOME/ran"'


def times(seat, step):
    """How often the step's command ran."""
    return inside(seat, "sh", "-c", 'cat "$HOME/ran"')[1].split().count(step)


def calls(seat, since=0.0):
    return mistral.seen("model", since, seat=short(seat), side="inside")


def begin(seat, step):
    """Begins a turn that does one thing and goes on until `go`. It returns how many turns the seat had. It begins on a
    quiet card, so that Mork's reminder of a card where nothing moves doesn't begin another turn after a foreman's."""
    common.quiet()
    count = len(turns(seat))
    tell(seat, step, run=[ran(step)], until=True)
    wait(f"{seat} to begin `{step}`", lambda: any(step in c["begun"] for c in calls(seat)))
    return count


def goes_on(seat, count):
    """Whether the turn that began after `count` others is still the seat's last, and runs."""
    return len(turns(seat)) == count + 1 and not turns(seat)[count].get("settled")


def ended_well(seat, count):
    return turns(seat)[count]["settled"]["outcome"] == "applied"


def go(seat, step):
    inside(seat, "sh", "-c", f'touch "$HOME/go-{step}"')


def did(seat, step, losing=False):
    wait(f"{seat} to do `{step}`", lambda: any(step in c.get("done", ()) for c in calls(seat)), losing=losing)
    idle(seat)


def does(seat, step):
    """One whole turn, and the access that its last call had."""
    tell(seat, step, run=[ran(step)])
    did(seat, step)
    return calls(seat)[-1]["token"]


def let_go_on(seat):
    """`resume` for a seat that doesn't reply at once: its ask stays open until it does, so nothing waits for that."""
    ok, said = ctl("resume", "--agent", seat)
    if not ok:
        raise RuntimeError(f"resume of {seat}: {said}")


def finishes(seat, step):
    """The seat does the step in the end, with a `resume` for each ask that holds it."""
    def through():
        if any(step in c.get("done", ()) for c in calls(seat)):
            return True
        if asks(seat) and agent(seat)["status"]["state"] != "working":
            ctl("resume", "--agent", seat)
            time.sleep(3)
        return False

    wait(f"{seat} to do `{step}`", through, 150, losing=True)
    idle(seat)


def still(seat, seconds=8):
    """Whether no turn of the seat starts for so long."""
    count = len(turns(seat))
    time.sleep(seconds)
    return len(turns(seat)) == count


CHOSEN = ("mistral-5-0-flash", "max")


def models_named(job):
    """The models and efforts that the turn's Vibe answered `runtime/read` with, in order."""
    out = f"{folder(job)}/out.jsonl"
    lines = [json.loads(l) for l in open(out) if '"sessionLog"' in l] if os.path.exists(out) else []
    read = [l["result"] for l in lines if {"runtime", "sessionLog", "ready"} <= set(l.get("result") or ())]
    active = [r["runtime"]["config"]["activeModel"] for r in read]
    return [(a["name"], a["thinking"]) for a in active]


def opened(job):
    """The session that the turn's Vibe opened."""
    lines = [json.loads(l) for l in open(f"{folder(job)}/out.jsonl")]
    return next(l["result"]["state"]["session"]["id"] for l in lines if l.get("id") == 2 and l.get("result"))


def as_recorded(seat, since, what, account=anna):
    """Whether the seat's calls had the model and effort of its choice, and its records the usage of those calls."""
    had, chosen = calls(seat, since), agent(seat)["choice"]
    pairs = {(c["model"], c["effort"]) for c in had}
    check(f"{what}: Mistral is asked for Mistral 5 Flash at max, as Mork recorded", pairs == {CHOSEN}
          and (chosen["cli"], chosen["model"], chosen["effort"]) == ("vibe", "mistral-5-flash", "max"), (pairs, chosen))
    check(f"{what}: each request names the account's organization and workspace",
          {tuple(c["tenant"]) for c in had} == {(account.org, "ws-1")}, {tuple(c["tenant"]) for c in had})
    costs = [c for (d,) in rows("select data from events where kind = 'cost' order by rowid")
             if (c := json.loads(d))["agent"] == seat and c["at"] >= since * 1000]
    read = {k: sum(c.get("tokens", {}).get(k, 0) for c in costs) for k in ("input", "output")}
    came, went = USED
    check(f"{what}: Mork records its usage under that model", {(c["cli"], c["model"], c["effort"]) for c in costs}
          == {("vibe", "mistral-5-flash", "max")}
          and read == {"input": came * len(had), "output": went * len(had)}, (read, len(had), len(costs)))


def pool():
    ok, said = ctl("usage")
    return next(p for p in json.loads(said)["usage"]["pools"] if p["id"] == "vibe") if ok else {}


def read_again(auth):
    """Mork started anew, which reads the billing at once, until it says so of the pool."""
    common.main.terminate()
    common.main.wait(60)
    start(losing=True)
    wait(f"the pool to be {auth}", lambda: pool().get("vibe_auth") == auth, losing=True)


# The scenes.


def prepare():
    global mistral
    mistral = Mistral(f"{ROOT}/provider", int(os.environ["DEMO_PROVIDER_PORT"]))
    clis, trust = os.path.realpath(os.environ["REAL_CLIS"]), f"{ROOT}/provider/trust"
    proxy = f"http://127.0.0.1:{mistral.ports['outside']}"
    look = line(RESEARCHER, "arrive", run=[ran("arrive")])
    spawn = f"mork ctl spawn {CARD} researcher 'Look around.\n{look}' --difficulty code=2.0"
    # Claude has no price, so that the engine never chooses it: one pick shows a turn of another CLI.
    lay_out(f"""env = {{ HTTPS_PROXY = "{proxy}", SSL_CERT_FILE = "{trust}/ca.pem" }}
toolchains = [{{ path = "{clis}", bin = "." }}, {{ path = "{trust}" }}]""",
            f"host_ports = [{mistral.ports['inside']}]", SEATS,
            [line(FOREMAN, "open", run=[spawn, ran("open")]), line(f"{OTHER_CARD}/foreman", "last", run=[ran("last")],
                                                                   until=True)],
            pools='[pools.vibe]\nmonthly = 15\n[pools.main]\ncli = "claude"\n')
    os.makedirs(f"{LOGINS}/vibe", mode=0o700)
    os.makedirs(f"{ROOT}/user/.claude/output-styles")
    common.write(f"{ROOT}/user/.claude/output-styles/operator.md", "Write as DEMO-STYLE asks.\n")
    common.sign_in("demo-access-claude")
    sign_in(anna)


def opening():
    scene("1. The real Vibe, alone, in the containers of two seats")
    check("Mork reads the account, its plan and its month on the host",
          within("the reading", lambda: pool().get("vibe_auth") == "ready", 80), pool().get("vibe_auth"))
    since = time.time()
    ok, said = ctl("start", CARD, "--mode", "report", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    wait("the foreman's container", lambda: container(FOREMAN)["id"])
    did(FOREMAN, "open")
    wait("the researcher's container", lambda: container(RESEARCHER)["id"])
    did(RESEARCHER, "arrive")
    common.quiet()
    for seat in PLACES:
        chosen = agent(seat)["choice"]
        check(f"the engine chose Vibe for {seat}", chosen["by"] == "engine" and chosen["cli"] == "vibe", chosen)
        as_recorded(seat, since, seat)
        bare(seat, "between turns")
    told = {seat: json.dumps([[c["told"], c["texts"]] for c in calls(seat)]) for seat in PLACES}
    check("the operator's output style reaches the foreman alone",
          [s for s in PLACES if "DEMO-STYLE" in told[s]] == [FOREMAN], [s for s in PLACES if "DEMO-STYLE" in told[s]])
    names = inside(FOREMAN, "ls", "/run/mork/skills")[1].split()
    check("Vibe knows the skills that Mork hands it", names and all(n in told[FOREMAN] for n in names), names)


def choosing():
    scene("2. A pick, a resumed conversation, and a message during a turn")
    some, _ = offers(RESEARCHER)
    check("a container's seat is offered Vibe's model", "vibe" in some, sorted(some))
    pick(FOREMAN, "mistral-5-flash", "max", "--cli", "vibe")
    since = time.time()
    does(FOREMAN, "picked")
    as_recorded(FOREMAN, since, "a picked turn")
    check("it went on in the first conversation", "open" in calls(FOREMAN)[-1]["steps"] and times(FOREMAN, "open") == 1,
          calls(FOREMAN)[-1]["steps"])

    count = begin(FOREMAN, "busy")
    held = inside(FOREMAN, "cat", HANDED)[1]
    inner, copied = entry(held), json.loads(inside(FOREMAN, "cat", COPY)[1])
    check("the login handed to a turn has the identity token, and neither the access token nor the refresh token",
          mark(inner["id_token"]) == on_host() and inner["refresh_token"] is None
          and "demo-refresh" not in held and "demo-access" not in held, sorted(k for k, v in inner.items() if v))
    check("the copy that Vibe reads is its user's alone, and has nothing of Mork's own words",
          inside(FOREMAN, "stat", "-c", "%a %U", COPY)[1] == "600 node" and sorted(copied) == ["entries", "version"]
          and note(FOREMAN), sorted(copied))
    wrote = inside(FOREMAN, "sh", "-c", f"echo x > {HANDED}; echo x > /run/mork/login/other; ls /run/mork/login")[1]
    check("and the container can't change what it was handed", inside(FOREMAN, "cat", HANDED)[1] == held
          and "other" not in wrote.split(), wrote)
    tell(FOREMAN, "said", run=[ran("said")])
    wait("the message to reach the running turn", lambda: "said" in calls(FOREMAN)[-1]["steps"])
    same = goes_on(FOREMAN, count)
    go(FOREMAN, "busy")
    did(FOREMAN, "said")
    check("a message during a turn is that turn's own", same and ended_well(FOREMAN, count)
          and times(FOREMAN, "said") == times(FOREMAN, "busy") == 1, turns(FOREMAN)[count]["settled"])
    bare(FOREMAN, "after it")

    common.quiet()
    check("the seat's Vibe has a cached model list",
          inside(FOREMAN, "test", "-s", f"{STATE}/model_catalog_cache.json")[0] == 0)
    count, before = len(turns(FOREMAN)), opened(turns(FOREMAN)[-1])
    ok, said = ctl("fresh", FOREMAN)
    if not ok:
        raise RuntimeError(f"fresh of {FOREMAN}: {said}")
    since = time.time()
    does(FOREMAN, "anew")
    first = turns(FOREMAN)[count]
    check("a new session that finds it answers with its model and effort, and does its task once",
          opened(first) != before and models_named(first)[-1:] == [CHOSEN] and ended_well(FOREMAN, count)
          and times(FOREMAN, "anew") == 1, (before, opened(first), models_named(first)))
    as_recorded(FOREMAN, since, "a new session on a cached model list")


def renewing():
    scene("3. Renewals on the host, before a turn and during one")
    since, old = time.time(), sign_in(anna, 200)
    used = does(FOREMAN, "renewed")
    check("a login with 3 minutes left is renewed before a turn, which runs on the new one", used == on_host() != old
          and [r["side"] for r in mistral.seen("renewal", since)] == ["outside"], mistral.seen("renewal", since))

    since, old = time.time(), sign_in(anna, 345)
    count = begin(FOREMAN, "long")
    first = calls(FOREMAN)[-1]["token"]
    check("the running turn's copy follows a renewal", within("the new copy", lambda: holds(FOREMAN, COPY) not in
          (None, old) and holds(FOREMAN, COPY) == holds(FOREMAN, HANDED) == on_host(), 90), first == old)
    # Vibe goes on with the login that it has read until 30 seconds before that ends.
    wait("a request on the new login", lambda: calls(FOREMAN)[-1]["token"] == on_host(), 330)
    same = goes_on(FOREMAN, count)
    go(FOREMAN, "long")
    did(FOREMAN, "long")
    check("and the same turn goes on with it", same and ended_well(FOREMAN, count) and times(FOREMAN, "long") == 1
          and {c["token"] for c in calls(FOREMAN, since)} == {old, on_host()}, turns(FOREMAN)[count]["settled"])
    bare(FOREMAN, "after a renewal during the turn")

    common.held_on_purpose.add(FOREMAN)
    mistral.gives["outcome"] = "fail"
    sign_in(anna, 290)
    since, count = time.time(), len(turns(FOREMAN))
    tell(FOREMAN, "ended", run=[ran("ended")])
    text = wait("the ask", lambda: asks(FOREMAN), 200, losing=True)[0]
    check("after 4 refused renewals no turn starts on less than 5 minutes, and the seat is held",
          "couldn't be renewed" in text and "mork login vibe" in text and len(turns(FOREMAN)) == count
          and len(mistral.seen("renewal", since, side="outside")) >= 4, text)
    mistral.gives["outcome"] = "keep"
    sign_in(anna)
    finishes(FOREMAN, "ended")
    check("signed in again, `resume` starts the turn", times(FOREMAN, "ended") == 1)
    common.held_on_purpose.discard(FOREMAN)


def gates():
    scene("4. The gates of the subscription")
    common.held_on_purpose.update(PLACES)
    def subscription(**more):
        mistral.subscription = {"plan_name": "INDIVIDUAL", "vibe_payg_enabled": False, **more}

    shut = [
        ("another workspace than the sign-in's", "identity-changed", lambda on: setattr(mistral, "workspace",
                                                                                        "ws-2" if on else "ws-1")),
        ("a plan that isn't Pro", "not-pro", lambda on: subscription(**({"plan_name": "FREE"} if on else {}))),
        ("PAYG turned on", "payg-blocked", lambda on: subscription(vibe_payg_enabled=on)),
        ("billing that can't be read", "unavailable", lambda on: setattr(mistral, "readable", not on)),
        ("a spent month", "ready", lambda on: setattr(mistral, "used", 100 if on else 5)),
    ]
    for n, (what, auth, turned) in enumerate(shut):
        common.quiet()
        turned(True)
        read_again(auth)
        if auth == "ready":
            wait("the month to be read as spent", lambda: any(e["cli"] == "vibe" and e.get("percent") == 100
                                                              for e in entities("limit")), losing=True)
        since = time.time()
        tell(FOREMAN, f"gate-{n}", run=[ran(f"gate-{n}")])
        check(f"with {what} no turn starts", still(FOREMAN) and not calls(FOREMAN, since)
              and not mistral.seen("spent", since), auth)
        turned(False)
        read_again("ready")
        finishes(FOREMAN, f"gate-{n}")
        check("and it does once that is undone", times(FOREMAN, f"gate-{n}") == 1)


def refusals():
    scene("5. Quota and access refused during a turn, and other accounts")
    count = begin(FOREMAN, "quota")
    mistral.spent = True
    wait("the turn to end", lambda: turns(FOREMAN)[count].get("settled"), losing=True)
    since = time.time()
    check("a turn that Mistral refuses for its quota ends, and nothing else is asked instead", still(FOREMAN)
          and not mistral.seen("spent", since) and not mistral.seen("key"), turns(FOREMAN)[count]["settled"])
    bare(FOREMAN, "after a refused quota")
    mistral.spent = False
    read_again("ready")
    go(FOREMAN, "quota")
    finishes(FOREMAN, "quota")
    check("once the month has room the seat goes on, what was done still done once", times(FOREMAN, "quota") == 1)

    count, old = begin(FOREMAN, "access"), on_host()
    new = sign_in(anna)
    wait("the newer login in the container", lambda: holds(FOREMAN, COPY) == new)
    refuse(old)
    wait("a request on the newer login", lambda: calls(FOREMAN)[-1]["token"] == new)
    same = goes_on(FOREMAN, count)
    go(FOREMAN, "access")
    did(FOREMAN, "access")
    check("access refused during a turn is no matter once the host has handed a newer login",
          same and ended_well(FOREMAN, count) and times(FOREMAN, "access") == 1, turns(FOREMAN)[count]["settled"])

    # A renewal that Mistral refuses too, so that nothing newer comes in time.
    count, old = begin(FOREMAN, "refused"), on_host()
    mistral.gives["outcome"] = "fail"
    refuse(old)
    wait("the turn to end", lambda: turns(FOREMAN)[count].get("settled"), losing=True)
    check("without one the turn ends, and no other starts on the refused access",
          holds(FOREMAN, COPY) is None and still(FOREMAN) and on_host() == old, len(turns(FOREMAN)) - count)
    mistral.gives["outcome"] = "keep"
    read_again("ready")
    go(FOREMAN, "refused")
    finishes(FOREMAN, "refused")
    check("the next turn runs on what the host renewed", len(turns(FOREMAN)) > count + 1
          and calls(FOREMAN)[-1]["token"] == on_host() != old and times(FOREMAN, "refused") == 1,
          len(turns(FOREMAN)) - count)

    read_again("ready")
    count, old = begin(FOREMAN, "moved"), on_host()
    since = time.time()
    new = sign_in(beth)
    time.sleep(6)
    check("another account's sign-in during a turn never reaches it",
          holds(FOREMAN, HANDED) == holds(FOREMAN, COPY) == old != new)
    # Mork checked anna's subscription, and hasn't seen beth's yet.
    seen = len(turns(RESEARCHER))
    tell(RESEARCHER, "unchecked", run=[ran("unchecked")])
    began = wait("the other seat's turn to end or run", lambda: (turns(RESEARCHER)[seen:] or [{}])[0].get("settled")
                 or calls(RESEARCHER, since), losing=True)
    billed = mistral.seen("other", since, side="billing", account="beth")
    check("no turn begins on an account whose subscription wasn't checked first",
          not calls(RESEARCHER, since) or billed and billed[0]["at"] < calls(RESEARCHER, since)[0]["at"], began)
    same = goes_on(FOREMAN, count)
    go(FOREMAN, "moved")
    did(FOREMAN, "moved", losing=True)
    # The other seat's report can bring the foreman another turn, which is on the new account.
    ended = turns(FOREMAN)[count]["settled_ms"] / 1000
    mine = [c["account"] for c in calls(FOREMAN, since) if c["at"] <= ended]
    check("and the turn ends on the first account", same and ended_well(FOREMAN, count) and set(mine) == {"anna"}, mine)
    read_again("ready")
    finishes(RESEARCHER, "unchecked")
    common.quiet()
    since = time.time()
    does(FOREMAN, "on-beth")
    as_recorded(FOREMAN, since, "after a change of account", beth)
    named = [o for o in map(models_named, turns(FOREMAN) + turns(RESEARCHER)) if o]
    check("every session that was asked for its model and effort had the chosen ones before its task", named
          and all(o[-1] == CHOSEN for o in named), named)
    check("the next turns run on the new one", calls(FOREMAN)[-1]["account"] == calls(RESEARCHER)[-1]["account"] == "beth"
          and times(RESEARCHER, "unchecked") == 1)
    sign_in(anna)
    read_again("ready")


HOLDER = """for p in /proc/[0-9]*; do tr '\\0' ' ' < $p/cmdline 2> /dev/null | grep -q '^/usr/local/bin/mork container-hold' \
&& kill -9 ${p#/proc/}; done; true"""


def lost(seat, step, how, what):
    """A turn that ends that way leaves no copy, before anything else runs there."""
    begin(seat, step)
    check(f"{what}: the copy is there during the turn", holds(seat, COPY) == on_host() and note(seat))
    count = len(turns(seat))
    how()
    text = wait("the ask", lambda: asks(seat), losing=True)[0]
    bare(seat, f"{what}, with no other turn since")
    check(f"{what}: the turn is lost, with an ask, and none follows by itself", "was lost" in text
          and UNSURE not in text and still(seat, 5) and len(turns(seat)) == count, text)
    alive = inside(seat, "sh", "-c", "cat /proc/[0-9]*/cmdline | tr '\\0' ' ' | grep -c '[v]ibe-app-server'", user="0")
    check(f"{what}: its Vibe is gone", alive[1] == "0", alive[1])
    go(seat, step)
    let_go_on(seat)
    after = f"after-{step}"
    tell(seat, after, run=[ran(after)])
    finishes(seat, after)
    check(f"{what}: `resume` goes on in the same conversation", times(seat, step) == times(seat, after) == 1)


def losing():
    scene("6. Turns whose holder can't remove the copy")
    lost(FOREMAN, "killed", lambda: inside(FOREMAN, "sh", "-c", HOLDER, user="0"), "a killed holder")
    lost(FOREMAN, "stopped", lambda: docker("kill", container(FOREMAN)["id"]), "a container killed by Docker")
    title = "Docker restarted during a turn"
    others = set(docker("ps", "-q", "--no-trunc").stdout.split()) - {container(s)["id"] for s in PLACES}
    if os.environ.get("DEMO_RESTART_DOCKER") != "1":
        return skip(title, "it stops every container of this Docker: set DEMO_RESTART_DOCKER=1")
    if others:
        return skip(title, f"{len(others)} other containers run here")
    lost(FOREMAN, "restarted", lambda: subprocess.run(["systemctl", "--user", "restart", "docker"], check=True), title)


def stuck_copy(seat, step):
    """A turn whose copy can't be removed: root takes the folder during it. The next turn's ask is returned."""
    begin(seat, step)
    inside(seat, "sh", "-c", f"chown root {STATE} && chmod 755 {STATE}", user="0")
    go(seat, step)
    did(seat, step, losing=True)
    check(f"the turn's reply counts, and Mork notes that {seat}'s copy may be left", note(seat)
          and holds(seat, COPY) and no_login(seat))
    since, count = time.time(), len(turns(seat))
    tell(seat, f"after-{step}", run=[ran(f"after-{step}")])
    text = wait("the ask", lambda: asks(seat), losing=True)[0]
    check("no turn starts there, and the ask names the container and what to do", UNSURE in text and WHY in text
          and f"docker rm -f {container(seat)['name']}" in text and f"resume --agent {seat}" in text
          and not calls(seat, since) and len(turns(seat)) == count, text)
    return since


def unconfirmed():
    scene("7. A copy that can't be removed")
    since = stuck_copy(FOREMAN, "owned")
    pick(FOREMAN, "claude-opus-5-5", "high", "--cli", "claude")
    count = len(turns(FOREMAN))
    let_go_on(FOREMAN)
    time.sleep(8)
    text = (asks(FOREMAN) or [""])[-1]
    check("nor does one of another CLI", UNSURE in text and WHY in text and len(turns(FOREMAN)) == count and note(FOREMAN), text)
    pick(FOREMAN, "mistral-5-flash", "max", "--cli", "vibe")
    inside(FOREMAN, "chown", "node", STATE, user="0")
    box = container(FOREMAN)["id"]
    finishes(FOREMAN, "after-owned")
    check("once the folder is right, `resume` removes the copy and goes on in the same container",
          container(FOREMAN)["id"] == box and times(FOREMAN, "after-owned") == 1 and calls(FOREMAN, since))
    bare(FOREMAN, "after that")

    stuck_copy(RESEARCHER, "taken")
    old = container(RESEARCHER)
    docker("rm", "-f", old["id"])
    finishes(RESEARCHER, "after-taken")
    check("with the container removed, `resume` goes on in a new one", container(RESEARCHER)["id"] != old["id"]
          and times(RESEARCHER, "after-taken") == 1 and not os.path.exists(f"{HOME}/containers/{old['name']}"))
    bare(RESEARCHER, "in the new container")


def in_container(seat, what):
    """The files of the seat's container that hold it, in its home, its clone and what Mork hands it."""
    return inside(seat, "grep", "-rslE", what, "/home/node", "/tmp", "/run/mork", "/work", user="0")[1].splitlines()


def left():
    scene("8. What the containers and Mork's home hold, and what Mistral was asked")
    common.quiet()
    for seat in PLACES:
        bare(seat, "at the end")
        found = in_container(seat, f"demo-(access|refresh)-|{HEAD}")
        check(f"{seat}'s container has no token, where its conversations are", not found
              and in_container(seat, "@demo"), found)
    traces("every turn", SECRETS, own=IMAGE_KEYS)
    check("no request had an API key", not mistral.seen("key"), mistral.seen("key")[:3])
    renewals = mistral.seen("renewal")
    check(f"all {len(renewals)} renewals came from the host", {r["side"] for r in renewals} == {"outside"})
    check("no model was asked from the host", not mistral.seen("model", side="outside")
          and not mistral.seen("aside", side="outside"))


def closing():
    scene("9. The end, of a finished card and of one closed during a turn")
    cleaned("`done`", lambda: ctl("done", CARD))
    ok, said = ctl("start", OTHER_CARD, "--mode", "report", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    seat = f"{OTHER_CARD}/foreman"
    wait("the other card's turn", lambda: any("last" in c["begun"] for c in calls(seat)))
    cleaned("`close` during a turn", lambda: ctl("close", OTHER_CARD, "the run is over"))
    check("the host is still signed in", entry(open(LOGIN).read())["refresh_token"])


def run():
    prepare()
    version = json.loads(subprocess.check_output([BIN, "version", "--json"], env=environment()))
    print(f"Mork {version['commit']}{', built by hand' if version['dirty'] else ''}")
    start()
    for part in (opening, choosing, renewing, gates, refusals, losing, unconfirmed, left, closing):
        part()


def noted():
    """The run, with what Mistral was asked kept beside Mork's own records: they stay when a check fails."""
    try:
        run()
    finally:
        if mistral:
            common.write(f"{ROOT}/provider.json", json.dumps(mistral.log, indent=1))


play(noted)
