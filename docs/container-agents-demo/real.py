"""The scenario of docs/container-agents-demo.sh with REAL_CLIS: the real Claude and Codex, in the containers and on the
host, with made-up accounts at a provider of this run's own.

usage: real.py <scratch folder> <image> <the other build's commit>, as common.py says, with REAL_CLIS naming the folder
of both CLIs, DEMO_PROVIDER_PORT the port that the image's proxy setting names, and <scratch folder>/provider made by
provider.py.
"""

import json
import os
import re
import signal
import subprocess
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import common
from common import (
    BIN, CARD, FOREMAN, IMAGE, LOGINS, PLACES, RESEARCHER, ROOT, SEATS, SOLO_PROJECT, agent, asks, check, container,
    ctl, docker, ending, entities, environment, folder, held_with, host_project, idle, inside, install, kill_mini, lay_out, line,
    messages, no_login, offers, pick, play, processes, quiet, ready, reload, replace, resume, rows, scene, start, tell,
    traces, turns, view, wait, within,
)
from provider import USED, Account, Provider, jwt, mark

MODEL = "gpt-6-luna"
TOKEN = "demo-(access|refresh|identity)"
MADE_UP = [b"demo-access-", b"demo-refresh-", b"demo-identity"]
provider = None
anna, beth = Account("claude", "anna", 0.05), Account("claude", "beth", 0.4)
carl, dora = Account("codex", "carl", 0.1), Account("codex", "dora", 0.3)
begun = []  # The steps that go on until they are let go.
again = set()  # The steps whose turn was refused: their message may be given again.
printed = []  # The access that a turn had its command print.
# The seats of another project's card, whose CLIs run on the host itself.
SOLO = "solo-1"
SOLO_FOREMAN, SOLO_RESEARCHER = f"{SOLO}/foreman", f"{SOLO}/researcher-1"
BUNDLE = "/etc/ssl/certs/ca-certificates.crt"
CODEX_LOGIN = f"{LOGINS}/codex/auth.json"


def short(seat):
    return seat.split("/")[-1]


# The logins on the host.


def sign_in(account, minutes=480):
    """Signs a pool in with new made-up access, as its CLI writes the files, and returns that access."""
    access, renewer, ends = provider.issue(account, minutes)
    if account.cli == "claude":
        at = f"{LOGINS}/claude/main"
        # In the order `claude auth login` writes them.
        replace(f"{at}/.claude.json", {})
        replace(f"{at}/.credentials.json", {"claudeAiOauth": {
            "accessToken": access, "refreshToken": renewer, "expiresAt": ends,
            "scopes": ["user:inference", "user:profile", "user:sessions:claude_code"], "subscriptionType": "max",
            "rateLimitTier": "default_claude_max_20x"}})
        replace(f"{at}/.claude.json", {"oauthAccount": {
            "accountUuid": account.user, "emailAddress": account.email, "organizationUuid": account.org}})
    else:
        now = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        identity = jwt({"email": account.email, "exp": ends // 1000, **account.claims()}, "demo-identity")
        replace(CODEX_LOGIN, {"auth_mode": "chatgpt", "OPENAI_API_KEY": None, "tokens": {
            "id_token": identity, "access_token": access, "refresh_token": renewer, "account_id": account.org},
            "last_refresh": now})
    return access


def access_on_host(cli):
    """The access that the pool's login file holds."""
    if cli == "claude":
        return json.load(open(f"{LOGINS}/claude/main/.credentials.json"))["claudeAiOauth"]["accessToken"]
    return json.load(open(CODEX_LOGIN))["tokens"]["access_token"]


def on_host(cli):
    return mark(access_on_host(cli))


def handed(seat):
    """What marks the access that the seat's turn has now, or none."""
    where = "/run/mork/login/.credentials.json", "/run/mork/login/auth.json"
    code, text = next((read for at in where if not (read := inside(seat, "cat", at))[0]), (1, ""))
    if code:
        return None
    login = json.loads(text)
    return mark(login["claudeAiOauth"]["accessToken"] if "claudeAiOauth" in login else login["tokens"]["access_token"])


def refuse(cli):
    provider.refused.add(access_on_host(cli))


def renewed(cli, since):
    """The renewals of that CLI that gave new access since then."""
    return [r for r in provider.seen("renewal", since, cli=cli) if r.get("gave")]


# The seats' turns.


def begin(seat, step, **more):
    """Begins a turn that goes on until `go`."""
    begun.append((seat, step))
    tell(seat, step, until=True, **more)
    wait(f"{seat} to begin `{step}`", lambda: provider.brain.results.get((short(seat), step)))


def go(seat, step):
    if seat in PLACES:
        inside(seat, "sh", "-c", f'touch "$HOME/go-{step}"')
    else:
        common.write(f"{turns(seat)[-1]['spec']['env']['HOME']}/go-{step}", "")


def did(seat, step):
    wait(f"{seat} to do `{step}`", lambda: (short(seat), step) in provider.brain.done)
    idle(seat)


def calm():
    """The card is quiet, and no turn that was still on its way came after all."""
    count = -1
    while count != len(turns()):
        quiet()
        count = len(turns())
        time.sleep(1.5)
        quiet()


def ran(step):
    return f'echo {step} >> "$HOME/ran"'


def commands(seat):
    """The steps whose command ran in the seat's container, each as often as it ran."""
    return inside(seat, "sh", "-c", 'cat "$HOME/ran"')[1].split()


def settled(seat):
    return bool(turns(seat)[-1].get("settled"))


def calls(seat, since):
    """The seat's model calls since then that were answered."""
    side = "inside" if seat in PLACES else "outside"
    return [r for r in provider.seen("model", since, seat=short(seat), side=side) if r["ok"]]


def as_recorded(seat, since, cli, what):
    """Whether the seat's calls had the model and effort of its choice, and its records the usage of those calls."""
    had, chosen = calls(seat, since), agent(seat)["choice"]
    pairs = sorted({(r["model"], r["effort"]) for r in had})
    check(f"{what}: {cli} is asked for the model and effort that Mork recorded",
          chosen["cli"] == cli and pairs == [(chosen["model"], chosen["effort"])], (pairs, chosen))
    costs = [c for (d,) in rows("select data from events where kind = 'cost' order by rowid")
             if (c := json.loads(d))["agent"] == seat and c["at"] >= since * 1000]
    read = {k: sum(c.get("tokens", {}).get(k, 0) for c in costs) for k in ("input", "output")}
    came, went = USED[cli]
    check(f"{what}: Mork records its usage for the seat", {c["cli"] for c in costs} == {cli}
          and read == {"input": came * len(had), "output": went * len(had)}, (read, len(had), len(costs)))


def percents(cli):
    return {e["window"]: e["percent"] for e in entities("limit") if e["cli"] == cli}


# The scenes.


def prepare():
    global provider
    provider = Provider(f"{ROOT}/provider", int(os.environ["DEMO_PROVIDER_PORT"]))
    clis, trust = os.path.realpath(os.environ["REAL_CLIS"]), f"{ROOT}/provider/trust"
    proxy = f"http://127.0.0.1:{provider.ports['outside']}"
    look = "Look around.\n" + line(RESEARCHER, "arrive", run=[ran("arrive")])
    spawn = f"mork ctl spawn {CARD} researcher '{look}' --difficulty code=2.0"
    look = "Look around.\n" + line(SOLO_RESEARCHER, "solo-arrive", run=[ran("solo-arrive")])
    alone = f"mork ctl spawn {SOLO} researcher '{look}' --difficulty code=2.0"
    lay_out(f"""ports = [443, 80, 53, {provider.ports["outside"]}]
env = {{ HTTPS_PROXY = "{proxy}", NODE_EXTRA_CA_CERTS = "{trust}/ca.pem", SSL_CERT_FILE = "{trust}/ca.pem" }}
toolchains = [{{ path = "{clis}", bin = "." }}, {{ path = "{trust}" }}]""",
            f"host_ports = [{provider.ports['inside']}]", f"[pools.codex]\nmonthly = 200\n{SEATS}{SOLO_PROJECT}",
            [line(FOREMAN, "open", run=[spawn, ran("open")])])
    host_project([line(SOLO_FOREMAN, "solo-open", run=[alone, ran("solo-open")])])
    sign_in(anna)
    return install("The other build")


def opening():
    scene("1. The real Claude in the containers of two seats")
    since = time.time()
    ok, said = ctl("start", CARD, "--mode", "report", "--difficulty", "2.0")
    if not ok:
        raise RuntimeError(f"start: {said}")
    wait("the foreman's container", lambda: container(FOREMAN)["id"])
    did(FOREMAN, "open")
    wait("the researcher's container", lambda: container(RESEARCHER)["id"])
    did(RESEARCHER, "arrive")
    calm()
    for seat in PLACES:
        as_recorded(seat, since, "claude", seat)
        check(f"{seat}'s container holds no login between turns", no_login(seat))
    check("the engine chose both pairs", all(agent(s)["choice"]["by"] == "engine" for s in PLACES))
    check("Mork read the pool's usage from the turns", percents("claude") == {"five_hour": 5, "seven_day": 5},
          percents("claude"))


def messaged(seat, cli):
    """A message during a turn, and a turn that goes on where the last one ended."""
    calm()
    since, count, name = time.time(), len(turns(seat)), f"{cli}-long"
    begin(seat, name, run=[ran(name)])
    first = calls(seat, since)[0]
    check(f"{cli}'s next turn goes on with its session", len(first["steps"]) > 1 and first["steps"][-1] == name,
          first["steps"])
    words = "cat /proc/[0-9]*/cmdline | tr '\\0' ' '"
    args = inside(seat, "sh", "-c", words, user="0")[1]
    check("no token is in the arguments of the container's processes", cli in args and not re.search(TOKEN, args))
    tell(seat, f"{cli}-said", run=[ran(f"{cli}-said")])
    wait("the message in the turn", lambda: (short(seat), f"{cli}-said") in provider.brain.given)
    check(f"a message reaches {cli} during its turn", not settled(seat) and len(turns(seat)) == count + 1)
    go(seat, name)
    did(seat, f"{cli}-said")
    check("and is handled in that same turn", len(turns(seat)) == count + 1, len(turns(seat)) - count)
    as_recorded(seat, since, cli, f"{seat}'s next turn")
    at_home(seat)


def at_home(seat):
    gone = no_login(seat)
    # The CLIs' home is that of the image's user, whom root's own `$HOME` doesn't name.
    home = inside(seat, "sh", "-c", 'echo "$HOME"')[1]
    having = lambda what: inside(seat, "grep", "-rslE", what, home, "/tmp", "/run/mork", user="0")[1].splitlines()
    left = having(TOKEN)
    check(f"no token is left in {seat}'s container after a turn, where its sessions are",
          gone and not left and any(f.startswith(f"{home}/.") for f in having("@demo")), (gone, left))


def trusting():
    scene("2. The image's system certificates")
    there = lambda *before: docker("run", "--rm", "--network", "none", "--user", "0", IMAGE, "sh", "-c",
                                   " && ".join((*before, f"test -s {BUNDLE}")), ok=False).returncode
    codes = there(), there(f"rm {BUNDLE}")
    check("the check of the bundle's file passes with it and fails without it", codes == (0, 1), codes)
    doctor = lambda: inside(RESEARCHER, "env", "-u", "OPENAI_API_KEY", "-u", "CODEX_HOME", "codex", "doctor",
                            "--network-only", "--no-color", "--ascii")
    whole = doctor()
    inside(RESEARCHER, "mv", BUNDLE, f"{BUNDLE}.away", user="0")
    bare = doctor()
    inside(RESEARCHER, "mv", f"{BUNDLE}.away", BUNDLE, user="0")
    words = "TLS handshake or certificate validation failed"
    check("`codex doctor --network-only` passes with it, and without it names the certificates",
          whole[0] == 0 and words not in whole[1] and bare[0] == 1 and words in bare[1],
          (whole[0], bare[0], [x.strip() for x in bare[1].splitlines() if "failed" in x][:1]))


def talking():
    scene("3. A message during Claude's turn")
    messaged(FOREMAN, "claude")


def renewals(cli, account, minutes):
    """Both seats' turns run on one account while the real CLI renews its login on the host."""
    seats = [(s, f"{cli}-renewed-{short(s)}") for s in PLACES]
    calm()
    for seat, step in seats:
        begin(seat, step, run=[ran(step)])
    since = time.time()
    first = mark(sign_in(account, minutes))
    came = within("the renewed access", lambda: renewed(cli, since)
                  and [handed(s) for s in PLACES] == [renewed(cli, since)[0]["gave"]] * 2, 60)
    check(f"the real {cli} renews its login on the host, and both running turns get the same new access",
          came and on_host(cli) == handed(FOREMAN) != first, [handed(s) for s in PLACES])
    given = renewed(cli, since)[0]["gave"]
    used = within("both to use it", lambda: all(any(r["token"] == given for r in calls(s, since)) for s in PLACES), 60)
    check("both go on with it, their earlier access refused", used)
    if cli == "codex":
        masked()
    for seat, step in seats:
        go(seat, step)
    for seat, step in seats:
        did(seat, step)
        again.add((short(seat), step))
    check("one renewal, by the host, did for both", len(provider.seen("renewal", since)) == 1,
          [r["side"] for r in provider.seen("renewal", since)])


def commands_in(value):
    """The commands anywhere in a view: those of the latest turn, and of the turns before it."""
    if isinstance(value, dict):
        own = value.get("command")
        # A button has a command too, one of Mork's own without a text.
        yield from [own["text"]] if isinstance(own, dict) and "text" in own else ()
        value = list(value.values())
    for more in value if isinstance(value, list) else ():
        yield from commands_in(more)


def shown(seat, step, what):
    """Checks that the seat's view has the command that names its access and `step`, with that access masked."""
    texts = []

    def there():
        texts[:] = [t for t in commands_in(view(seat)[0]) if re.search(r"(^|['\"]): \S", t) and step in t]
        return texts

    within("the command", there)
    check(what, texts and all("‹secret›" in t and "demo-access-" not in t for t in texts), texts[:1])


def masked():
    """The view of a running turn whose command holds the access it had before its present one."""
    output = f"{folder(turns(RESEARCHER)[-1])}/out.jsonl"
    tell(RESEARCHER, "codex-printed", show=True, until=True)
    begun.append((RESEARCHER, "codex-printed"))
    go(RESEARCHER, "codex-renewed-researcher-1")
    wait("the command", lambda: provider.brain.results.get((short(RESEARCHER), "codex-printed")))
    there = wait("the output", lambda: re.search(rb"demo-access-\d+", open(output, "rb").read()))
    printed.append(there[0])
    shown(RESEARCHER, "", "replaced access that a running turn prints is masked in what Mork shows")
    go(RESEARCHER, "codex-printed")


def claude_logins():
    scene("4. Claude's login: renewed on the host, and refused during a turn")
    calm()
    since = time.time()
    sign_in(anna, 3)
    tell(FOREMAN, "claude-fresh", run=[ran("claude-fresh")])
    did(FOREMAN, "claude-fresh")
    given = [r["gave"] for r in renewed("claude", since)]
    check("access about to end is renewed by the real claude before a turn starts",
          len(given) == 1 and {r["token"] for r in calls(FOREMAN, since)} == set(given), given)
    renewals("claude", anna, 3)
    calm()
    count = len(turns(FOREMAN))
    provider.held["claude"].clear()
    since = time.time()
    # Not due when the turn starts, and due while it runs.
    sign_in(anna, 5.4)
    # A login that changed since the turn's start wouldn't be waited for: Mork must have seen this one before.
    time.sleep(3)
    begin(FOREMAN, "claude-due", run=[ran("claude-due")])
    again.add((short(FOREMAN), "claude-due"))
    wait("the renewal to be asked for", lambda: provider.seen("renewal", since))
    refuse("claude")
    refused = lambda: [r for r in provider.seen("model", since) if not r["ok"]]
    wait("a refusal", refused)
    time.sleep(8)
    waits = not settled(FOREMAN) and len(turns(FOREMAN)) == count + 1
    provider.held["claude"].set()
    wait("the next turn", lambda: len(turns(FOREMAN)) == count + 2)
    go(FOREMAN, "claude-due")
    did(FOREMAN, "claude-due")
    check("refused while its renewal is due, the turn waits for that and runs again on the new access, with no ask",
          waits and calls(FOREMAN, since)[-1]["token"] == renewed("claude", since)[0]["gave"] and not asks(FOREMAN),
          (waits, len(refused()), len(turns(FOREMAN)) - count, asks(FOREMAN)))
    traces("Claude's turns", MADE_UP)


def claude_accounts():
    scene("5. Another Claude account during a turn, and the wrong one in a container")
    calm()
    told = lambda: len(messages("was signed in to another account"))
    begin(FOREMAN, "claude-kept", run=[ran("claude-kept")])
    had, before = handed(FOREMAN), told()
    # What the first account says of its usage from here on must not count for the second.
    anna.used = 0.77
    since = time.time()
    sign_in(beth)
    wait("the line on the card", lambda: told() == before + 1)
    wait("more calls", lambda: len(calls(FOREMAN, since)) > 3)
    kept = handed(FOREMAN) == had and {r["account"] for r in calls(FOREMAN, since)} == {"anna"}
    go(FOREMAN, "claude-kept")
    did(FOREMAN, "claude-kept")
    read = "0.77" in open(f"{folder(turns(FOREMAN)[-1])}/out.jsonl").read()
    check("a running turn finishes on the account it began on, told once", kept and told() == before + 1,
          told() - before)
    check("and its later readings are left out", read and 77 not in percents("claude").values(),
          (read, percents("claude")))
    since = time.time()
    begin(FOREMAN, "claude-cut", run=[ran("claude-cut")])
    again.add((short(FOREMAN), "claude-cut"))
    check("the next turn has the new account's access", {r["account"] for r in calls(FOREMAN, since)} == {"beth"})
    count, theirs = len(turns(FOREMAN)), access_on_host("claude")
    anna.used = 0.05
    sign_in(anna)
    wait("the line on the card", lambda: told() == before + 2)
    provider.refused.add(theirs)
    ok, said = held_with(FOREMAN, "is in error")
    time.sleep(5)
    check("refused after its account was replaced, a turn ends in an ask and isn't run again",
          ok and len(turns(FOREMAN)) == count, said)
    # The ask closes when the turn has ended.
    go(FOREMAN, "claude-cut")
    resume(FOREMAN)
    did(FOREMAN, "claude-cut")
    check("`resume` goes on under the new account", calls(FOREMAN, since)[-1]["account"] == "anna")
    misled("claude", anna, beth, "another account")


def misled(cli, account, other, words):
    """The provider says that the access is another account's: the CLI is never given the task."""
    # The foreman may be on the same login, and the researcher's last answer wakes it.
    calm()
    since, access = time.time(), sign_in(account)
    provider.shown[access] = other
    step = f"{cli}-misled"
    tell(RESEARCHER, step, run=[ran(step)])
    ok, said = held_with(RESEARCHER, words)
    asked = provider.seen("model", since, token=mark(access))
    check(f"a real {cli} whose access is another account's ends in an ask, its task never sent", ok and not asked, said)
    provider.shown.clear()
    resume(RESEARCHER)
    did(RESEARCHER, step)
    check("after `resume` the task is done once", commands(RESEARCHER).count(step) == 1)


def failing():
    scene("6. A renewal that fails, and one that Mork's stop waits for")
    calm()
    count, since = len(turns(RESEARCHER)), time.time()
    provider.renewals["claude"] = "fail"
    # Just below the limit, so that the access lasts through all the tries.
    sign_in(anna, 4.9)
    tell(RESEARCHER, "claude-stubborn", run=[ran("claude-stubborn")])
    text = wait("the ask", lambda: asks(RESEARCHER), 280, losing=True)[0]
    tries = len(provider.seen("renewal", since))
    check("four failed renewals end in an ask, and no turn starts",
          "couldn't be renewed" in text and len(turns(RESEARCHER)) == count and tries >= 4,
          (tries, f"{time.time() - since:.0f} s", text))
    provider.renewals["claude"] = "ok"
    resume(RESEARCHER)
    did(RESEARCHER, "claude-stubborn")
    check("`resume` tries again, and the turn runs on renewed access",
          calls(RESEARCHER, since)[-1]["token"] == renewed("claude", since)[0]["gave"])
    calm()
    provider.held["claude"].clear()
    since = time.time()
    sign_in(anna, 3)
    tell(RESEARCHER, "claude-late", run=[ran("claude-late")])
    wait("the renewal to be asked for", lambda: provider.seen("renewal", since))
    common.main.terminate()
    time.sleep(5)
    waits = common.main.poll() is None
    provider.held["claude"].set()
    common.main.wait(40)
    check("Mork's stop waits for a renewal under way, whose access is kept",
          waits and on_host("claude") == renewed("claude", since)[0]["gave"], waits)
    start()
    did(RESEARCHER, "claude-late")
    check("started again, Mork gives the waiting turn that access",
          {r["token"] for r in calls(RESEARCHER, since)} == {on_host("claude")}
          and len(provider.seen("renewal", since)) == 1)


def codex():
    scene("7. The real Codex in the researcher's container")
    calm()
    since = time.time()
    sign_in(carl)
    wait("Codex's usage", lambda: percents("codex").get("week") is not None)
    check("Mork reads the usage through the real codex on the host", percents("codex") == {"5h": 10, "week": 10}
          and {r["side"] for r in provider.seen("usage", since)} == {"outside"}, percents("codex"))
    pick(RESEARCHER, MODEL, "low")
    since = time.time()
    tell(RESEARCHER, "codex-first", run=[ran("codex-first")])
    did(RESEARCHER, "codex-first")
    as_recorded(RESEARCHER, since, "codex", "a picked Codex")
    calm()
    pick(RESEARCHER, MODEL, "medium")
    messaged(RESEARCHER, "codex")
    check("the resumed thread has the effort picked since",
          agent(RESEARCHER)["choice"]["effort"] == "medium", agent(RESEARCHER)["choice"])
    count = len(turns(RESEARCHER))
    begin(RESEARCHER, "codex-orphan", run=[ran("codex-orphan")])
    kill_mini(RESEARCHER)
    more = len(provider.brain.results[(short(RESEARCHER), "codex-orphan")])
    wait("more of the turn", lambda: len(provider.brain.results[(short(RESEARCHER), "codex-orphan")]) > more + 2)
    go(RESEARCHER, "codex-orphan")
    did(RESEARCHER, "codex-orphan")
    check("a Codex turn is picked up after its Mini-Mork was killed", len(turns(RESEARCHER)) == count + 1,
          len(turns(RESEARCHER)) - count)


def reloaded(good):
    scene("8. A reload to another build with both CLIs at work, during a renewal")
    calm()
    look = "CHECK-DONE\n" + line(FOREMAN, "look", run=['cat "$HOME/found"', ran("look")])
    script = ('while [ ! -e "$HOME/go" ]; do sleep 0.2; done; echo made-by-the-check > "$HOME/found"; '
              f'mork ctl say {CARD} --text-file "$HOME/words" --to foreman --kind update')
    leave = [f"cat > $HOME/words <<'END'\n{look}\nEND", f"cat > $HOME/check.sh <<'END'\n{script}\nEND",
             'setsid nohup sh "$HOME/check.sh" > "$HOME/check.log" 2>&1 < /dev/null &']
    count = {s: len(turns(s)) for s in PLACES}
    steps = {FOREMAN: "reload-claude", RESEARCHER: "reload-codex"}
    begin(FOREMAN, steps[FOREMAN], run=[ran(steps[FOREMAN]), *leave])
    begin(RESEARCHER, steps[RESEARCHER], run=[ran(steps[RESEARCHER])])
    minis = processes("mini")
    provider.ends_old = False
    provider.held["claude"].clear()
    since = time.time()
    sign_in(anna, 3)
    wait("the renewal to be asked for", lambda: provider.seen("renewal", since))
    done = {}
    asked = threading.Thread(target=lambda: done.update(reload=ctl("reload", "--target", good)))
    asked.start()
    time.sleep(8)
    build = lambda: f"/builds/{good}/" in os.readlink(f"/proc/{common.main.pid}/exe")
    waits = not build()
    provider.held["claude"].set()
    wait("the other build", build)
    ready()
    asked.join(20)
    check("a reload waits for a renewal under way", waits and on_host("claude") == renewed("claude", since)[0]["gave"],
          (waits, done))
    came = within("the renewed access", lambda: handed(FOREMAN) == on_host("claude"))
    check("the other build hands the running turn the renewed access", came)
    provider.ends_old = True
    for seat, step in steps.items():
        go(seat, step)
        did(seat, step)
        more = len(turns(seat)) - count[seat]
        check(f"{seat}'s turn went on through the reload", more == 1, more)
    check("with the same Mini-Morks", processes("mini") == minis)
    calm()
    told = lambda: [m for m in messages("CHECK-DONE") if m["from"] == {"agent": FOREMAN}]
    before, count = len(told()), len(turns(FOREMAN))
    inside(FOREMAN, "sh", "-c", 'touch "$HOME/go"')
    did(FOREMAN, "look")
    calm()
    prompts = [open(f"{folder(j)}/stdin").read() for j in turns(FOREMAN)[count:]]
    found = provider.brain.results[(short(FOREMAN), "look")][0]
    check("a script that Claude's turn left goes on after it, and wakes its seat once",
          before == 0 and len(told()) == 1 and sum("CHECK-DONE" in p for p in prompts) == 1
          and "made-by-the-check" in found, (before, len(told()), len(prompts), found))


def chosen():
    scene("9. The engine chooses Codex by itself")
    calm()
    begin(FOREMAN, "chosen", run=[])
    again.add((short(FOREMAN), "chosen"))
    since = time.time()
    refuse("claude")
    wait("Codex at work on it", lambda: any(r["model"].startswith("gpt") for r in calls(FOREMAN, since)))
    go(FOREMAN, "chosen")
    did(FOREMAN, "chosen")
    choice = [c for (d,) in rows("select data from events where kind = 'seat.choice' order by rowid")
              if (c := json.loads(d))["agent"] == FOREMAN][-1]
    check("Claude refused with none due closes its pool, and the engine gives the seat Codex",
          choice["chosen"]["cli"] == "codex" and agent(FOREMAN)["choice"]["by"] == "engine" and not asks(FOREMAN)
          and messages("needs re-authentication"), choice["chosen"])
    calm()
    since = time.time()
    tell(FOREMAN, "chosen-next", run=[ran("chosen-next")])
    did(FOREMAN, "chosen-next")
    as_recorded(FOREMAN, since, "codex", "the chosen Codex")


def codex_logins():
    scene("10. Codex's login: renewed on the host, refused, and its account")
    for seat in PLACES:
        idle(seat)
        at_home(seat)
    renewals("codex", carl, 20)
    codex_failing()
    codex_refused()
    codex_accounts()


def codex_failing():
    calm()
    count, provider.renewals["codex"] = len(turns(RESEARCHER)), "fail"
    since = time.time()
    sign_in(carl, 4.5)
    before = open(CODEX_LOGIN, "rb").read()
    tell(RESEARCHER, "codex-unlucky", run=[ran("codex-unlucky")])
    wait("a renewal that fails", lambda: [r for r in provider.seen("renewal", since) if "until" in r])
    time.sleep(3)
    kept = open(CODEX_LOGIN, "rb").read() == before and len(turns(RESEARCHER)) == count
    provider.renewals["codex"] = "ok"
    did(RESEARCHER, "codex-unlucky")
    given = [r["gave"] for r in renewed("codex", since)]
    check("a failed renewal of Codex's login leaves its file as it was, and the next try has the waiting turn start",
          kept and given == [on_host("codex")] == [calls(RESEARCHER, since)[-1]["token"]]
          and not any(r["spent"] for r in provider.seen("renewal", since)), (kept, given))


def codex_refused():
    calm()
    count = len(turns(RESEARCHER))
    begin(RESEARCHER, "codex-refused", run=[ran("codex-refused")])
    again.add((short(RESEARCHER), "codex-refused"))
    since = time.time()
    refuse("codex")
    ok, said = held_with(RESEARCHER, "refused its login")
    check("Codex refused during a turn ends in an ask that says so, and isn't run again",
          ok and len(turns(RESEARCHER)) == count + 1 and not provider.seen("renewal", since, side="inside"), said)
    go(RESEARCHER, "codex-refused")
    resume(RESEARCHER)
    did(RESEARCHER, "codex-refused")
    given = [r["gave"] for r in renewed("codex", since)]
    used = calls(RESEARCHER, since)[-1]["token"]
    check("and its next turn starts on the new access, once the real codex has renewed it, a single time",
          given == [used] and used == on_host("codex"), (given, used))


def codex_accounts():
    calm()
    told = lambda: len(messages("Codex was signed in to another account"))
    begin(RESEARCHER, "codex-kept", run=[ran("codex-kept")])
    had, since = handed(RESEARCHER), time.time()
    sign_in(dora)
    wait("the line on the card", told)
    wait("more calls", lambda: len(calls(RESEARCHER, since)) > 3)
    kept = handed(RESEARCHER) == had and {r["account"] for r in calls(RESEARCHER, since)} == {"carl"}
    go(RESEARCHER, "codex-kept")
    did(RESEARCHER, "codex-kept")
    check("a running Codex turn finishes on the account it began on, told once", kept and told() == 1, told())
    since = time.time()
    tell(RESEARCHER, "codex-moved", run=[ran("codex-moved")])
    did(RESEARCHER, "codex-moved")
    check("the next turn has the new account's access", {r["account"] for r in calls(RESEARCHER, since)} == {"dora"})
    misled("codex", dora, carl, "didn't show the account")


def apart():
    scene("11. Mork's read of Codex's usage and a renewal of its login, one at a time")
    idle(RESEARCHER)
    since = time.time()
    read = wait("a usage read", lambda: provider.seen("usage", since), 80)[0]
    # The next one comes a minute later, and the real codex waits 20 s for a renewal before it asks again.
    time.sleep(max(0, read["at"] + 52 - time.time()))
    provider.held["codex"].clear()
    sign_in(dora, 3)
    tell(RESEARCHER, "codex-apart", run=[ran("codex-apart")])
    asked = wait("the renewal to be asked for", lambda: provider.seen("renewal", read["at"]))[0]
    time.sleep(max(0, asked["at"] + 16 - time.time()))
    during, past = provider.seen("usage", asked["at"]), time.time() - read["at"]
    provider.held["codex"].set()
    later = within("the read", lambda: provider.seen("usage", asked["at"]), 70)
    did(RESEARCHER, "codex-apart")
    check("a due usage read waits while a renewal is under way", not during and later and past > 62,
          f"{past:.0f} s after the last")
    provider.held["usage"].clear()
    since = time.time()
    wait("a usage read", lambda: provider.seen("usage", since), 80)
    sign_in(dora, 3)
    tell(RESEARCHER, "codex-behind", run=[ran("codex-behind")])
    time.sleep(8)
    early = provider.seen("renewal", since)
    provider.held["usage"].set()
    did(RESEARCHER, "codex-behind")
    check("a due renewal waits while a usage read is under way", not early and renewed("codex", since), early)


def whole():
    scene("12. What the card's turns left")
    for seat in PLACES:
        idle(seat)
        lines = commands(seat)
        twice = {x: lines.count(x) for x in lines if lines.count(x) != 1}
        check(f"each of {seat}'s {len(lines)} commands ran once", lines and not twice, twice)
    given = {k: n for k, n in provider.brain.given.items() if n != 1 and k not in again}
    check(f"each of {len(provider.brain.given)} messages was given once, but for turns that were refused",
          not given, given)
    renewals = provider.seen("renewal")
    check(f"all {len(renewals)} renewals were asked for by the host, and none spent a token twice",
          all(r["side"] == "outside" and not r["spent"] for r in renewals),
          [r for r in renewals if r["side"] != "outside" or r["spent"]])
    keys = {(r["side"], r["host"], r["path"], r["how"]) for r in provider.seen("key")}
    check("no request came with an API key, or with any access that wasn't handed out", not keys, sorted(keys))
    beyond = sorted({(r["side"], r["host"]) for r in provider.seen("elsewhere")}
                    | {(r["side"], f"{r['host']}{r['path']}") for r in provider.seen("other")})
    print(f"Also asked for, and not answered: {beyond}")
    traces("the whole run", MADE_UP, printed)


def alone():
    scene("13. Two seats on the host, and the models that the picker offers")
    calm()
    sign_in(anna)
    sign_in(carl)
    pick(FOREMAN, CLAUDE, "low")
    said = []

    def started():
        said[:] = ctl("start", SOLO, "--mode", "report", "--difficulty", "2.0")
        return said[0]

    # Refused until Mork has seen the new sign-in: Claude's pool closed when its access was refused.
    if not within("the start", started):
        raise RuntimeError(f"start: {said[1]}")
    wait("the foreman on the host", lambda: turns(SOLO_FOREMAN))
    did(SOLO_FOREMAN, "solo-open")
    did(SOLO_RESEARCHER, "solo-arrive")
    pick(SOLO_RESEARCHER, MODEL, "low")
    mine = [j for s in (SOLO_FOREMAN, SOLO_RESEARCHER) for j in turns(s)]
    check("the seats of a project without containers run on the host", mine
          and not any(j["spec"].get("container") for j in mine) and not any(
              c["agent"].startswith(f"{SOLO}/") for c in entities("container")), len(mine))
    for seat in PLACES:
        some, refused = offers(seat)
        check(f"{seat} is offered the models of Claude, Codex and agy, its wall on the host being `none`, and a pick of "
              "another says why", some == {"claude", "codex", "agy"}
              and all("works in a container" in why for why in refused.values()), refused)
    for seat in (SOLO_FOREMAN, SOLO_RESEARCHER):
        offers(seat)


def prints(seat, step):
    """Begins a Claude turn whose one command holds the turn's access and goes on until `go`."""
    idle(seat)
    count = len(turns(seat))
    begun.append((seat, step))
    printed.append(access_on_host("claude").encode())
    tell(seat, step, show="now", then=f'; while [ ! -e "$HOME/go-{step}" ]; do sleep 0.2; done')
    wait("the command", lambda: printed[-1] in open(f"{folder(turns(seat)[count])}/out.jsonl", "rb").read())
    time.sleep(1)


def silent(step):
    """Begins a Codex turn on the host that waits for its model, and has its access refused meanwhile."""
    sign_in(carl)
    since = time.time()
    begin(SOLO_RESEARCHER, step, run=[ran(step)])
    provider.hushed[step] = threading.Event()
    wait("the silence", lambda: provider.seen("hushed", since, step=step))
    refuse("codex")
    wait("a usage read to be refused", lambda: read_since(since), 80)
    time.sleep(1)
    return since


def read_since(at):
    """The usage reads since then that were answered with a refusal."""
    return [r for r in provider.seen("usage", at) if not r["ok"] and "until" in r]


def goes_on(step):
    provider.hushed[step].set()
    go(SOLO_RESEARCHER, step)


def waits_for(step):
    """Gives the container's seat a task, and says how many turns it had."""
    count = len(turns(RESEARCHER))
    tell(RESEARCHER, step, run=[ran(step)])
    time.sleep(5)
    return count


def cut_read(how, what, since, count):
    """Ends Mork by `how` while it reads the usage, and checks what is left when it runs again."""
    before, at = open(CODEX_LOGIN, "rb").read(), time.time()
    provider.held["usage"].clear()
    read = wait("a usage read", lambda: provider.seen("usage", at), 80)[0]
    how()
    took, cut = time.time() - read["at"], "until" not in read
    provider.held["usage"].set()
    wait("the next usage read", lambda: [r for r in read_since(at) if r is not read], 80)
    time.sleep(5)
    check(f"{what} cuts a usage read on refused access: the login is as it was, and nothing was renewed",
          cut and took < 19 and open(CODEX_LOGIN, "rb").read() == before and not provider.seen("renewal", since),
          f"{took:.0f} s after the read began")
    check("and the container's seat still waits behind the turn on the host",
          len(turns(RESEARCHER)) == count and not settled(SOLO_RESEARCHER), len(turns(RESEARCHER)) - count)


def once(since, seat, what):
    """Whether one renewal did for everyone."""
    asked, given = provider.seen("renewal", since), [r["gave"] for r in renewed("codex", since)]
    used = calls(seat, since)[-1]["token"]
    check(what, len(asked) == 1 and not asked[0]["spent"] and given == [used] == [on_host("codex")],
          (len(asked), given, used))


def stopped():
    common.main.terminate()
    common.main.wait(15)
    start()


def overlapping(good):
    scene("14. A silent turn of Codex on the host, a container that waits, and usage reads cut short")
    prints(FOREMAN, "shown")
    prints(SOLO_FOREMAN, "solo-shown")
    where = {FOREMAN: ("shown", "a container"), SOLO_FOREMAN: ("solo-shown", "the host")}
    for seat, (step, at) in where.items():
        shown(seat, step, f"a command with its access is masked while it runs in {at}")

    since = silent("solo-next")
    count = waits_for("behind-next")
    # Neither turn's own command is read again before Mork is.
    sign_in(anna)
    time.sleep(2)
    sign_in(beth)
    time.sleep(2)
    cut_read(lambda: reload(good), "a reload", since, count)
    for seat, (step, at) in where.items():
        shown(seat, step, f"in {at} it is masked after new access, another account and a reload")
    goes_on("solo-next")
    did(SOLO_RESEARCHER, "solo-next")
    did(RESEARCHER, "behind-next")
    once(since, RESEARCHER, "the host's turn renews at its next request, a single time, and the container goes on")
    for seat, (step, _) in where.items():
        go(seat, step)
        did(seat, step)

    since = silent("solo-end")
    count = waits_for("behind-end")
    cut_read(stopped, "a stop", since, count)
    go(SOLO_RESEARCHER, "solo-end")
    ok, said = ctl("stop", "--agent", SOLO_RESEARCHER)
    if not ok:
        raise RuntimeError(f"stop: {said}")
    did(RESEARCHER, "behind-end")
    provider.hushed["solo-end"].set()
    once(since, RESEARCHER, "once the host's turn has ended, Mork renews a single time, and the container goes on")
    resume(SOLO_RESEARCHER)
    tell(SOLO_RESEARCHER, "solo-after", run=[ran("solo-after")])
    did(SOLO_RESEARCHER, "solo-after")


def ended():
    scene("15. The commands of turns that ended")
    for seat, step in ((FOREMAN, "kept"), (SOLO_FOREMAN, "solo-kept")):
        prints(seat, step)
        go(seat, step)
        did(seat, step)
    sign_in(anna)
    stopped()
    for seat, step, at in ((FOREMAN, "kept", "a container"), (SOLO_FOREMAN, "solo-kept", "the host")):
        shown(seat, step, f"in {at} an ended turn's command is masked after another account and a new start of Mork")


def holding(good):
    scene("16. A wait of 10 minutes behind a silent turn, begun again by a reload, and Claudes killed meanwhile")
    since = silent("solo-hold")
    count = waits_for("behind-hold")
    began = []

    def again():
        began.append(time.time())
        reload(good)

    cut_read(again, "a reload", since, count)
    for seat, step in ((FOREMAN, "killed"), (SOLO_FOREMAN, "solo-killed")):
        dies(seat, step)
    text = wait("the ask", lambda: asks(RESEARCHER), 660, losing=True)[0]
    took = time.time() - began[0]
    check("the container's seat is held no sooner than 10 minutes after the reload, its ask names the seat on the "
          "host, and nothing was renewed", took >= 600 and SOLO_RESEARCHER in text and "10 minutes" in text
          and len(turns(RESEARCHER)) == count and not provider.seen("renewal", since), (f"{took:.0f} s", text))
    goes_on("solo-hold")
    wait("the host's turn", lambda: (short(SOLO_RESEARCHER), "solo-hold") in provider.brain.done, losing=True)
    resume(RESEARCHER)
    did(RESEARCHER, "behind-hold")
    once(since, RESEARCHER, "the host's turn then renews, a single time, and `resume` has the container go on")


def dies(seat, step):
    """Kills the real Claude while its last words hold the access that it had before a renewal."""
    prints(seat, step)
    sign_in(anna)
    time.sleep(2)
    if seat in PLACES:
        inside(seat, "sh", "-c", "for p in /proc/[0-9]*; do tr '\\0' ' ' < $p/cmdline | grep -q '^claude ' "
               "&& kill -9 ${p#/proc/}; done", user="0")
    else:
        os.kill(json.load(open(f"{folder(turns(seat)[-1])}/run.json"))["init_pid"], signal.SIGKILL)
    wait("the ask", lambda: asks(seat), losing=True)
    said = json.dumps([agent(seat)["status"], asks(seat)], ensure_ascii=False)
    last = open(f"{folder(turns(seat)[-1])}/out.jsonl", "rb").read().splitlines()[-3:]
    check(f"{seat}'s Claude is killed: what it said last is in the seat's error, its access masked",
          any(printed[-1] in x for x in last) and "‹secret›" in said and f"go-{step}" in said
          and "demo-access-" not in said, len(said))
    go(seat, step)
    resume(seat)
    did(seat, step)


def left():
    scene("17. What the seats on the host left")
    # Their own homes hold their sessions, with what the commands were.
    traces("the seats on the host", MADE_UP, printed, ("homes",))
    renewals = provider.seen("renewal")
    check(f"none of all {len(renewals)} renewals spent a token twice", not any(r["spent"] for r in renewals))
    ok, said = ctl("done", SOLO)
    check("their card is done", ok, said if not ok else "")


def recover():
    """Gives the next scene a sound start after one that broke off."""
    for event in (*provider.held.values(), *provider.hushed.values()):
        event.set()
    provider.renewals.update(claude="ok", codex="ok")
    provider.shown.clear()
    provider.ends_old = True
    sign_in(anna)
    if os.path.exists(CODEX_LOGIN):
        sign_in(carl)
    for seat, step in begun:
        if turns(seat):
            go(seat, step)
    if common.main.poll() is not None:
        start()
    for seat in (*PLACES, *(s for s in (SOLO_FOREMAN, SOLO_RESEARCHER) if turns(s))):
        if asks(seat):
            resume(seat)
        idle(seat)


def run():
    good = prepare()
    version = json.loads(subprocess.check_output([BIN, "version", "--json"], env=environment()))
    print(f"Mork {version['commit']}{', built by hand' if version['dirty'] else ''}")
    start()
    opening()
    global CLAUDE
    CLAUDE = agent(FOREMAN)["choice"]["model"]
    for act in (trusting, talking, claude_logins, claude_accounts, failing, codex, lambda: reloaded(good), chosen,
                codex_logins, apart, whole, alone, lambda: overlapping(good), ended, lambda: holding(good), left):
        try:
            act()
        except Exception as e:
            check("the scene goes to its end", False, f"{type(e).__name__}: {e}")
            recover()
    ending(18, "done", CARD)


def noted():
    """The run, with what the provider was asked kept beside Mork's own records: they stay when a check fails."""
    try:
        run()
    finally:
        if provider:
            told = {"log": provider.log, "results": {str(k): v for k, v in provider.brain.results.items()}}
            common.write(f"{ROOT}/provider.json", json.dumps(told, indent=1))


play(noted)
