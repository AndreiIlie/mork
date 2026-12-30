"""The scenario of docs/container-agents-demo.sh with DEMO_AGY=1: the real agy as the only CLI, in the containers and on
the host, with made-up accounts at a stand-in for Google.

usage: agy.py <scratch folder> <image> "", as common.py says, with REAL_CLIS naming agy's folder, DEMO_PROVIDER_PORT the
port that the image's proxy setting names, and <scratch folder>/provider made by google.py.
"""

import hashlib
import json
import os
import subprocess
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import common
from common import (
    BIN, CARD, FOREMAN, LOGINS, PLACES, RESEARCHER, ROOT, SEATS, agent, asks, check, cleaned, container, ctl,
    entities, environment, folder, held_with, idle, inside, lay_out, line, no_login, offers, pick, play,
    replace, resume, rows, scene, start, tell, traces, turns, wait, within,
)
from google import USED, Google
from provider import Account, mark

SECOND = f"{CARD}/researcher-2"
PLACES[SECOND] = f"{SECOND}/dm"
OTHER_CARD = "demo-2"
LOGIN = f"{LOGINS}/agy/antigravity-oauth-token"
LINE = f"{LOGINS}/agy/line.json"
HANDED = "/run/mork/login/antigravity-oauth-token"
HOUR = 3600
# Mork starts a turn on 6 minutes and agy stops with 5 left, so a turn on this has about 80 seconds.
SHORT = 385
# A turn that goes on needs 10 minutes.
LONG = 660
CUT = 150
SECRETS = [b"demo-access-", b"demo-refresh-", b"demo-identity", b"image-key"]
# The variables that the demo's image has on purpose, which Docker tells of each of its containers.
IMAGE_KEYS = [f"{name}_API_KEY=image-key" for name in ("OPENAI", "ANTHROPIC", "GEMINI", "GOOGLE")]
google = None
anna, beth, carl, dora = (Account("agy", name, 0.25) for name in ("anna", "beth", "carl", "dora"))
# Google names no email for these two, so that Mork can only go by the line of their logins.
anna.email = beth.email = None


def short(seat):
    return seat.split("/")[-1]


def digest(text):
    return hashlib.sha256(text.encode()).hexdigest()


# The login on the host.


def sign_in(account, seconds):
    """What `mork login agy` leaves."""
    access, renewer, ends = google.sign_in(account, seconds)
    login = {"token": {"access_token": access, "refresh_token": renewer, "token_type": "Bearer",
                       "expiry": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(ends))}, "auth_method": "consumer"}
    replace(LOGIN, login | ({"id_token_email": account.email} if account.email else {}))
    return mark(access)


def login():
    return json.load(open(LOGIN))["token"]


def gives(outcome, seconds=HOUR):
    """What a renewal brings from now on."""
    google.gives = {"outcome": outcome, "seconds": seconds}


def short_login(account, outcome="keep"):
    """A login whose next renewal brings access for one short turn."""
    gives(outcome, SHORT)
    return sign_in(account, 60)


# The seats' turns.


def ran(step):
    return f'echo {step} >> "$HOME/ran"'


def times(seat, step):
    """How often the step's command ran."""
    return inside(seat, "sh", "-c", 'cat "$HOME/ran"')[1].split().count(step)


def calls(seat, since=0.0):
    return google.seen("model", since, seat=short(seat), side="inside")


def begin(step, *seats):
    """Begins a turn of each that does one thing and goes on until `go`. It returns how many turns each had."""
    for seat in seats:
        idle(seat)
    counts = {seat: len(turns(seat)) for seat in seats}
    for seat in seats:
        tell(seat, step, run=[ran(step)], until=True)
    for seat in seats:
        wait(f"{seat} to begin `{step}`", lambda: any(step in c["begun"] for c in calls(seat)))
    return counts


def go(seat, step):
    inside(seat, "sh", "-c", f'touch "$HOME/go-{step}"')


def did(seat, step):
    wait(f"{seat} to do `{step}`", lambda: any(step in c.get("done", ()) for c in calls(seat)))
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


def answered(seat):
    """Checks that the reply of the turn that went on closed the ask that held it."""
    check(f"{seat}'s reply closes its ask", within("the ask to close", lambda: not asks(seat), losing=True), asks(seat))


def settled(seat, count):
    """The seat's turn after its first `count`, once it has ended."""
    return next(iter(j for j in turns(seat)[count:count + 1] if j.get("settled")), None)


def cut(seat, count):
    """Waits until that turn's access has ended it."""
    return wait(f"{seat}'s access to end", lambda: settled(seat, count), CUT, losing=True)


def expiries(seat):
    return [e for (d,) in rows("select data from events where kind = 'turn.expired' order by rowid")
            if (e := json.loads(d))["agent"] == seat]


def as_recorded(seat, since, what):
    """Whether the seat's calls had the model and effort of its choice, and its records the usage of those calls."""
    had, chosen = calls(seat, since), agent(seat)["choice"]
    pairs = sorted({(c["model"], c["effort"]) for c in had})
    check(f"{what}: agy is asked for the model and effort that Mork recorded",
          chosen["cli"] == "agy" and pairs == [(chosen["model"], chosen["effort"])], (pairs, chosen))
    costs = [c for (d,) in rows("select data from events where kind = 'cost' order by rowid")
             if (c := json.loads(d))["agent"] == seat and c["at"] >= since * 1000]
    read = {k: sum(c.get("tokens", {}).get(k, 0) for c in costs) for k in ("input", "output")}
    came, went = USED
    check(f"{what}: Mork records its usage under that model", {(c["cli"], c["model"], c["effort"]) for c in costs}
          == {("agy", chosen["model"], chosen["effort"])}
          and read == {"input": came * len(had), "output": went * len(had)}, (read, len(had), len(costs)))


def went_on(seat, step, count, how):
    """Checks the turn that went on with one whose access had ended."""
    wait(f"{seat} to go on", lambda: len(turns(seat)) > count + 1, losing=True)
    go(seat, step)
    did(seat, step)
    first, second = turns(seat)[count:count + 2]
    asked = open(f"{folder(second)}/stdin").read()
    check(f"{how}: {seat} goes on by one new turn, which isn't sent the request again",
          len(turns(seat)) == count + 2 and second.get("after_expiry") and second["retry_of"] == first["id"]
          and "access your turn ran on ended" in asked and "@demo" not in asked, (len(turns(seat)) - count, asked[:80]))
    made = {c["conversation"] for c in calls(seat) if step in c["steps"]}
    tokens = {c["token"] for c in calls(seat) if step in c["steps"]}
    check("in the same conversation, on new access, and what was done isn't done again",
          len(made) == 1 and len(tokens) == 2 and times(seat, step) == 1, (len(made), len(tokens), times(seat, step)))


def in_container(seat, what):
    """The files of the seat's container that hold it, in its home, its clone and what Mork hands it."""
    home = inside(seat, "sh", "-c", 'echo "$HOME"')[1]
    return inside(seat, "grep", "-rslE", what, home, "/tmp", "/run/mork", "/work", user="0")[1].splitlines()


# The scenes.


def prepare():
    global google
    google = Google(f"{ROOT}/provider", int(os.environ["DEMO_PROVIDER_PORT"]))
    clis, trust = os.path.realpath(os.environ["REAL_CLIS"]), f"{ROOT}/provider/trust"
    proxy = f"http://127.0.0.1:{google.ports['outside']}"
    spawn = [f"mork ctl spawn {CARD} researcher 'Look around.\n{line(s, 'arrive', run=[ran('arrive')])}' "
             "--difficulty code=2.0" for s in (RESEARCHER, SECOND)]
    lay_out(f"""ports = [443, 80, 53, {google.ports["outside"]}]
env = {{ HTTPS_PROXY = "{proxy}", SSL_CERT_FILE = "{trust}/ca.pem" }}
toolchains = [{{ path = "{clis}", bin = "." }}, {{ path = "{trust}" }}]""",
            f"host_ports = [{google.ports['inside']}]", SEATS,
            [line(FOREMAN, "open", run=[*spawn, ran("open")]), line(f"{OTHER_CARD}/foreman", "last", run=[ran("last")],
                                                                    until=True)],
            pools='[pools."agy gemini"]\nmonthly = 20\n')
    os.makedirs(f"{LOGINS}/agy", mode=0o700)
    os.makedirs(f"{ROOT}/user/.claude/output-styles")
    common.write(f"{ROOT}/user/.claude/output-styles/operator.md", "Write as DEMO-STYLE asks.\n")
    sign_in(anna, HOUR)


def opening():
    scene("1. The real agy, alone, in the containers of three seats")
    read = lambda: {(e["bucket"], e["window"], e["percent"]) for e in entities("limit") if e["cli"] == "agy"}
    whole = {(b, w, 25) for b in ("account", "3p") for w in ("5h", "week")}
    # The engine gives no seat to a pool whose week it hasn't read.
    check("Mork reads the usage of both of agy's pools", within("the reading", lambda: read() == whole, 80), read())
    since = time.time()
    ok, said = ctl("start", CARD, "--mode", "report", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    wait("the foreman's container", lambda: container(FOREMAN)["id"])
    did(FOREMAN, "open")
    for seat in (RESEARCHER, SECOND):
        wait(f"{seat}'s container", lambda: container(seat)["id"])
        did(seat, "arrive")
    common.quiet()
    for seat in PLACES:
        chosen = agent(seat)["choice"]
        check(f"the engine chose Gemini for {seat}", chosen["by"] == "engine" and chosen["cli"] == "agy"
              and chosen["model"].startswith("gemini-"), chosen)
        as_recorded(seat, since, seat)
        check(f"{seat}'s container holds no login between turns", no_login(seat))
    told = {seat: json.dumps([[c["system"], c["texts"]] for c in calls(seat)]) for seat in PLACES}
    check("the operator's output style reaches the foreman alone",
          [s for s in PLACES if "DEMO-STYLE" in told[s]] == [FOREMAN], [s for s in PLACES if "DEMO-STYLE" in told[s]])
    names = inside(FOREMAN, "ls", "/run/mork/skills")[1].split()
    check("agy knows the skills that Mork hands it", names and all(n in told[FOREMAN] for n in names), names)


def choosing():
    scene("2. A resumed conversation, other models, and a message during a turn")
    before = calls(FOREMAN)[-1]["conversation"]
    for model, effort in (("gemini-4-carbon", "low"), ("claude-opus-5-5", "high"), ("gemini-4-neon", "high")):
        pick(FOREMAN, model, effort, "--cli", "agy")
        since = time.time()
        does(FOREMAN, f"on-{model}")
        as_recorded(FOREMAN, since, f"a turn on {model}")
    last = calls(FOREMAN)[-1]
    check("all of them went on in the first conversation", last["conversation"] == before and "open" in last["steps"],
          last["steps"])
    some, refused = offers(RESEARCHER)
    check("a container's seat is offered agy's models, and a pick of Vibe's says why not",
          "agy" in some and "works in a container" in refused.get("vibe", ""), (sorted(some), refused.get("vibe")))

    count = begin("busy", FOREMAN)[FOREMAN]
    held = json.loads(inside(FOREMAN, "cat", HANDED)[1])
    check("the login handed to a turn has access and when it ends, and nothing to renew it with",
          sorted(held) == ["auth_method", "mork", "token"]
          and sorted(held["token"]) == ["access_token", "expiry", "token_type"]
          and "refresh" not in json.dumps(held) and "@" not in json.dumps(held),
          (sorted(held), sorted(held["token"]), sorted(held["mork"])))
    wrote = inside(FOREMAN, "sh", "-c", f'echo x > {HANDED}; echo x > /run/mork/login/other; ls /run/mork/login')[1]
    check("and the container can't change it", json.loads(inside(FOREMAN, "cat", HANDED)[1]) == held
          and "other" not in wrote.split(), wrote)
    check("no refresh token is in its container during the turn", not in_container(FOREMAN, "demo-refresh"))
    tell(FOREMAN, "said", run=[ran("said")])
    time.sleep(6)
    check("a message during a turn waits", len(turns(FOREMAN)) == count + 1
          and not any("said" in c["steps"] for c in calls(FOREMAN)))
    go(FOREMAN, "busy")
    did(FOREMAN, "said")
    check("and is the next turn's", len(turns(FOREMAN)) == count + 2, len(turns(FOREMAN)) - count)


def renewing():
    scene("3. Renewals on the host: the refresh token kept, replaced and refused")
    gives("keep")
    sign_in(anna, 1200)
    old = login()
    used = does(FOREMAN, "kept")
    new = login()
    check("access with 20 minutes left is renewed before a turn, which runs on the new one",
          used == mark(new["access_token"]) != mark(old["access_token"])
          and new["refresh_token"] == old["refresh_token"] and not os.path.exists(LINE), used)

    gives("replace")
    sign_in(anna, 1200)
    old = login()
    used = does(FOREMAN, "replaced")
    new = login()
    line_ = json.load(open(LINE))
    check("a refresh token that a renewal replaced is kept, and its line noted in digests",
          used == mark(new["access_token"]) and new["refresh_token"] != old["refresh_token"]
          and line_ == {"token": digest(new["refresh_token"]), "line": digest(old["refresh_token"])}, sorted(line_))

    gives("fail")
    first = sign_in(anna, 1200)
    since = time.time()
    used = does(FOREMAN, "refused")
    check("when the renewal is refused, a turn starts on the 20 minutes that are left",
          used == first and google.seen("renewal", since, how="fail"), used)

    sign_in(anna, 200)
    since, count = time.time(), len(turns(FOREMAN))
    tell(FOREMAN, "ended", run=[ran("ended")])
    text = wait("the ask", lambda: asks(FOREMAN), 180, losing=True)[0]
    tries = len(google.seen("renewal", since, side="outside"))
    check("with 3 minutes left it doesn't, and after 4 refused renewals the seat is held", "couldn't be renewed" in text
          and "mork login agy" in text and len(turns(FOREMAN)) == count and tries >= 4,
          (tries, text))
    gives("keep")
    resume(FOREMAN)
    did(FOREMAN, "ended")
    check("once one succeeds, `resume` starts the turn", len(turns(FOREMAN)) == count + 1)


def ending_access():
    scene("4. Access that ends during a turn: kept refresh token, and a reply that a late command follows")
    first = short_login(anna)
    late = len(turns(RESEARCHER))
    tell(RESEARCHER, "late", run=[{"aside": f"sleep 100; {ran('late')}"}])
    counts = begin("cut", FOREMAN, SECOND)
    wait("the reply before the late command", lambda: any("late" in c.get("done", ()) for c in calls(RESEARCHER)))
    check("all three run on the access of one renewal", first not in {calls(s)[-1]["token"] for s in PLACES}
          and len({calls(s)[-1]["token"] for s in PLACES}) == 1)
    gives("keep", LONG)
    stall = threading.Event()
    google.stalls[short(SECOND)] = calls(SECOND)[-1]["token"], stall
    cut(FOREMAN, counts[FOREMAN])
    went_on(FOREMAN, "cut", counts[FOREMAN], "with the refresh token kept")
    ended = wait("the late command's turn", lambda: settled(RESEARCHER, late), CUT)
    idle(RESEARCHER)
    check("a turn whose reply was there before its access ended is done, and nothing goes on with it",
          len(turns(RESEARCHER)) == late + 1 and not expiries(RESEARCHER) and times(RESEARCHER, "late") == 1
          and not asks(RESEARCHER), ended["settled"])
    # Its first model call on the new access gets no answer until that ends too.
    call = wait("the second turn's first call", lambda: [c for c in calls(SECOND) if c["does"] == "stall"], losing=True)
    ends = next(at for token, at in google.ends.items() if mark(token) == call[0]["token"])
    timer = threading.Timer(max(0, ends - 297 - time.time()), stall.set)
    timer.daemon = True
    timer.start()
    common.held_on_purpose.add(SECOND)
    return counts[SECOND]


def replaced_line():
    scene("5. Access that ends after a renewal replaced the refresh token")
    short_login(anna, "replace")
    count = begin("moved", FOREMAN)[FOREMAN]
    before = login()["refresh_token"]
    gives("replace")
    cut(FOREMAN, count)
    went_on(FOREMAN, "moved", count, "with the refresh token replaced twice")
    check("by the line of refresh tokens alone, without an email", login()["refresh_token"] != before
          and json.load(open(LINE))["token"] == digest(login()["refresh_token"]))


def holds(seat, count, words, what):
    """Checks that the seat is held with the turn that goes on still owed."""
    text = wait(f"an ask of {seat}", lambda: asks(seat), losing=True)[0]
    check(what, words in text and "mork login agy" in text and len(turns(seat)) == count + 1
          and "continue" in json.dumps(agent(seat)["owed"]).lower() and no_login(seat), text)


def unconfirmed():
    scene("6. A login that Mork can't tell from another account's")
    both = (FOREMAN, RESEARCHER)
    common.held_on_purpose.update(both)
    short_login(anna, "replace")
    counts = begin("lost", *both)
    gives("replace")
    os.remove(LINE)
    for seat in both:
        cut(seat, counts[seat])
    holds(FOREMAN, counts[FOREMAN], "can't tell", "without the record of the line the seat is held")
    holds(RESEARCHER, counts[RESEARCHER], "can't tell", "and so is the other seat")
    let_go_on(FOREMAN)
    went_on(FOREMAN, "lost", counts[FOREMAN], "after `resume`")
    answered(FOREMAN)

    sign_in(beth, HOUR)
    tell(RESEARCHER, "more", run=[ran("more")])
    time.sleep(6)
    check("a message alone doesn't have a seat go on under another login",
          len(turns(RESEARCHER)) == counts[RESEARCHER] + 1 and asks(RESEARCHER), asks(RESEARCHER))
    let_go_on(RESEARCHER)
    wait("the seat to go on", lambda: len(turns(RESEARCHER)) > counts[RESEARCHER] + 1, losing=True)
    go(RESEARCHER, "lost")
    did(RESEARCHER, "more")
    check("`resume` does, once, and the message follows", times(RESEARCHER, "lost") == times(RESEARCHER, "more") == 1)
    answered(RESEARCHER)


def emails():
    scene("7. Another account's email, and the first one's again")
    both = (FOREMAN, RESEARCHER)
    short_login(carl)
    counts = begin("mail", *both)
    held = json.loads(inside(FOREMAN, "cat", HANDED)[1])["mork"]
    check("the handed login names the email by its digest alone", held.get("email") == digest(carl.email), sorted(held))
    gives("keep")
    sign_in(dora, HOUR)
    for seat in both:
        cut(seat, counts[seat])
        holds(seat, counts[seat], "another account", f"{seat} isn't gone on with under another account")
    check("and never got its access", not any(c["account"] == "dora" for s in both for c in calls(s)))
    sign_in(carl, HOUR)
    tell(FOREMAN, "again", run=[ran("again")])
    wait("the foreman to go on", lambda: len(turns(FOREMAN)) > counts[FOREMAN] + 1, losing=True)
    go(FOREMAN, "mail")
    did(FOREMAN, "again")
    check("signed in to the first account again, a message has it go on, by the email", times(FOREMAN, "mail") == 1
          and times(FOREMAN, "again") == 1 and turns(FOREMAN)[counts[FOREMAN] + 1].get("after_expiry"))
    let_go_on(RESEARCHER)
    went_on(RESEARCHER, "mail", counts[RESEARCHER], "after the first account's sign-in")
    answered(RESEARCHER)
    common.held_on_purpose.difference_update(both)


def unusable():
    scene("8. A login that no container can have, and a container without agy")
    common.held_on_purpose.add(RESEARCHER)
    count, good = len(turns(RESEARCHER)), json.load(open(LOGIN))
    os.remove(LOGIN)
    tell(RESEARCHER, "without", run=[ran("without")])
    ok, said = held_with(RESEARCHER, "mork login agy")
    check("without a login no turn starts, and the ask names the sign-in", ok and "isn't signed in" in said
          and len(turns(RESEARCHER)) == count, said)
    replace(LOGIN, good["token"])
    let_go_on(RESEARCHER)
    # The first ask is open until the seat replies.
    said = wait("the other ask", lambda: next(t for t in asks(RESEARCHER) if "no longer reads" in t), losing=True)
    check("nor with one in the form that agy no longer reads", "mork login agy" in said
          and len(turns(RESEARCHER)) == count, said)
    replace(LOGIN, good)
    resume(RESEARCHER)
    did(RESEARCHER, "without")

    count = len(turns(RESEARCHER))
    inside(RESEARCHER, "mv", "/usr/local/bin/agy", "/usr/local/bin/agy.away", user="0")
    tell(RESEARCHER, "bare", run=[ran("bare")])
    ok, said = held_with(RESEARCHER, "`agy` can't run in the container")
    check("a container without agy says so, and holds no login afterwards", ok and no_login(RESEARCHER), said)
    inside(RESEARCHER, "mv", "/usr/local/bin/agy.away", "/usr/local/bin/agy", user="0")
    resume(RESEARCHER)
    did(RESEARCHER, "bare")
    check("and does its task once agy is there", times(RESEARCHER, "bare") == 1, len(turns(RESEARCHER)) - count)
    common.held_on_purpose.discard(RESEARCHER)


def stalled(count):
    scene("9. Access that ends a second time, with nothing done in between")
    text = wait("the ask", lambda: asks(SECOND), 400, losing=True)[0]
    made = len(turns(SECOND))
    time.sleep(8)
    check("the seat is held after one turn that went on, and no other follows", "ended again" in text
          and made == len(turns(SECOND)) == count + 2 and [e["held"] for e in expiries(SECOND)] == [False, True],
          (made - count, text))
    let_go_on(SECOND)
    wait("the seat to go on", lambda: len(turns(SECOND)) > count + 2, losing=True)
    go(SECOND, "cut")
    did(SECOND, "cut")
    check("`resume` has it finish, what was done still done once", times(SECOND, "cut") == 1,
          len(turns(SECOND)) - count)
    answered(SECOND)
    common.held_on_purpose.discard(SECOND)


def left():
    scene("10. What the containers and Mork's home hold, and what Google was asked")
    # A researcher's report may have woken the foreman.
    for seat in PLACES:
        idle(seat)
    for seat in PLACES:
        gone, found = no_login(seat), in_container(seat, "demo-(access|refresh|identity)")
        check(f"{seat}'s container has no login and no token, where its conversations are",
              gone and not found and in_container(seat, "@demo"), found)
        settings = 'cat "$HOME/.gemini/antigravity-cli/settings.json"'
        env = inside(seat, "sh", "-c", f'echo "$GEMINI_API_KEY$GOOGLE_API_KEY"; {settings}')
        check("its image has an API key, and Mork emptied the settings that chose one's provider",
              env[1].split() == ["image-key" * 2, "{}"], env[1])
    traces("every turn", SECRETS, own=IMAGE_KEYS)
    check("no request had an API key", not google.seen("key", how="x-goog-api-key"))
    renewals = google.seen("renewal")
    check(f"all {len(renewals)} renewals came from the host", {r["side"] for r in renewals} == {"outside"})
    check("no model was asked from the host", not google.seen("model", side="outside"))


def closing():
    scene("11. The end, of a finished card and of one closed during a turn")
    cleaned("`done`", lambda: ctl("done", CARD))
    ok, said = ctl("start", OTHER_CARD, "--mode", "report", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    seat = f"{OTHER_CARD}/foreman"
    wait("the other card's turn", lambda: any("last" in c["begun"] for c in calls(seat)))
    cleaned("`close` during a turn", lambda: ctl("close", OTHER_CARD, "the run is over"))
    check("the host is still signed in", "refresh_token" in login())


def run():
    prepare()
    version = json.loads(subprocess.check_output([BIN, "version", "--json"], env=environment()))
    print(f"Mork {version['commit']}{', built by hand' if version['dirty'] else ''}")
    start()
    opening()
    choosing()
    renewing()
    count = ending_access()
    replaced_line()
    unconfirmed()
    emails()
    unusable()
    stalled(count)
    left()
    closing()


def noted():
    """The run, with what Google was asked kept beside Mork's own records: they stay when a check fails."""
    try:
        run()
    finally:
        if google:
            common.write(f"{ROOT}/provider.json", json.dumps(google.log, indent=1))


play(noted)
