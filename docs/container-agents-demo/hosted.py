"""The hosted full cards' scenario of docs/container-agents-demo.sh: full cards from their start to a merged PR, on
the host and in containers, against a simulated Bitbucket and a simulated GitHub, with failures, recovery and clean-up.

usage: hosted.py <scratch folder> <image> <the other build's commit>, as common.py says; the last is unused.
"""

import os
import shutil
import sys

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import common
import forges
from builder import CHECKS, FOUND, HAND, MARK, PLANTED, SCRIPT, finding, ours, results, work
from common import (
    BIN, HOME, IMAGE, ROOT, SEATS, TOOLS, board, check, container, ctl, did, docker, entities, git, held_with, idle,
    inside, kill_main, line, log, messages, play, processes, resume, rows, run_inside, scene, sign_in, start, stuck,
    tell, turns, wait, within, write,
)
from forges import APPROVER, BITBUCKET_TOKEN, BOT, MERGE_TOKEN, OWNER, RECEIVED, TOKEN, FakeBitbucket, FakeGitHub
from review import candidate, gone, let, under_way

CONFIG = f"{ROOT}/mork.toml"
SUITE = "sh tools/test.sh"
SECTION = f'container = {{ image = "{IMAGE}" }}\n'
OUTLINE = "'Only | Add a file | backend=2.0'"
# Each notes the commit it runs on. The checks and the suite wait for the scenario in a container that no seat has: a
# seat's stand-in leaves a folder in its home.
COMMAND = """set -e
%(planted)s
echo "%(name)s $(git rev-parse HEAD)" >> "$HOME/runs"
%(waits)s
%(does)s
"""
WAITS = 'test -e "$HOME/demo" || until test -e "$HOME/go-%s"; do sleep 0.1; done'
WHY = "the suite found what it refuses"
COMMANDS = {
    "install": "mkdir -p node_modules && echo installed > node_modules/installed",
    "checks": 'test "$#" -eq 0',
    # An outside push can bring needs.txt, which the suite fails on until a card's own gives.txt is beside it.
    "test": "test -e node_modules/installed && ! test -e fail-suite.txt"
            " && { ! test -e needs.txt || test -e gives.txt; } && echo passed > report.txt"
            f" || {{ echo '{WHY}'; exit 1; }}",
}
# What the cards of the projects with containers, and their reviews, begin with.
CONTAINED = ("demo-", "hub-", "pr-demo-", "pr-hub-", "branch-demo-", "branch-hub-")
bitbucket = github = None
theirs = set()  # The commits that the scenario pushed itself.
_environment = common.environment


def hosted_environment():
    env = _environment()
    for name in ("HTTP_PROXY", "ALL_PROXY"):
        env.pop(name, None)
    env["NO_PROXY"] = "127.0.0.1,localhost"
    if github is not None:
        env |= {"DEMO_GITHUB_API": github.api_url, "DEMO_GITHUB_GIT_DIR": github.git_root,
                "DEMO_BITBUCKET_API": bitbucket.api_url, "DEMO_BITBUCKET_GIT_DIR": bitbucket.git_root}
    return env


common.environment = hosted_environment


class Forge:
    """One project's repository on its simulated forge, asked the same way on both."""

    def __init__(self, server, project, at):
        self.server, self.project, self.at = server, project, at
        self.repo = f"{project}-repo"
        self.bare = forges.bare(server.git_root, self.repo)
        self.on_github = isinstance(server, FakeGitHub)

    def prs(self):
        if self.on_github:
            with self.server.lock:
                return [self.server._pr_json(self.repo, p) for p in self.server.repos[self.repo]["prs"].values()]
        return self.server.prs(self.repo)

    def head(self, n):
        p = self.prs()[n - 1]
        return p["head"]["sha"] if self.on_github else p["head"]

    def approve(self, n):
        if self.on_github:
            self.server.approve(self.repo, n, self.head(n))
        else:
            self.server.approve(self.repo, n)

    def count(self, method, path):
        with self.server.lock:
            return sum(1 for m, p in self.server.requests if m == method and p.endswith(f"{self.repo}/{path}"))

    def opened(self):
        return self.count("POST", self.pulls)

    @property
    def pulls(self):
        return "pulls" if self.on_github else "pullrequests"

    def merges(self, n):
        return self.count("PUT" if self.on_github else "POST", f"{self.pulls}/{n}/merge")

    def looks(self, n=3):
        """Waits until Mork has read the open PRs so many times more."""
        before = self.count("GET", self.pulls)
        wait(f"Mork's next looks at {self.repo}", lambda: self.count("GET", self.pulls) >= before + n)

    def pushed(self, branch):
        """The commits that Mork pushed to the branch, in order: each update the forge took but the scenario's own."""
        path = f"{self.bare}/received"
        lines = [l.split() for l in open(path).read().splitlines()] if os.path.exists(path) else []
        return [commit for commit, ref in lines if ref == branch and commit not in theirs]

    def branches(self):
        return git("for-each-ref", "--format=%(refname:short)", at=os.path.relpath(self.bare, ROOT)).split()

    def tip(self, branch):
        return forges.branch_head(self.server.git_root, self.repo, branch)

    def outside(self, branch, base, message, **files):
        """Somebody else pushes a commit made on `base` to the branch, by force."""
        git("fetch", "-q", "origin", at=self.at)
        git("checkout", "-q", "--detach", base, at=self.at)
        for name, text in files.items():
            write(f"{ROOT}/{self.at}/{name.replace('_', '.')}", text)
        git("add", "-A", at=self.at)
        git("commit", "-qm", message, at=self.at)
        commit = git("rev-parse", "HEAD", at=self.at)
        theirs.add(commit)
        git("push", "-q", "-f", "origin", f"HEAD:refs/heads/{branch}", at=self.at)
        git("checkout", "-q", "master", at=self.at)
        return commit


class Full:
    """A full card, in containers or on the host, with its builder's clone and the review of its branch."""

    def __init__(self, cid, forge, contained=True, visual=False):
        self.id, self.forge, self.contained, self.visual = cid, forge, contained, visual
        self.builder, self.verify = f"{cid}/builder", f"{cid}/verify"
        self.clone = f"/work/{forge.project}" if contained else f"{HOME}/clones/{cid}"
        self.mork = "mork" if contained else BIN

    def card(self):
        return next(c for c in entities("card") if c["id"] == self.id)

    @property
    def head(self):
        return self.card()["head"]

    @property
    def branch(self):
        return self.card()["branch"]

    def asked(self, headline):
        return [m for m in self.told("") if m["headline"] == headline]

    def told(self, text):
        """Mork's own words to the builder that have this text."""
        return [m for m in messages(text) if (m["place"], m["to"], m["from"]) == (self.id, "builder", "engine")]

    def log_named(self):
        """The path of the failed suite's whole log, as the builder was last told it from its clone's root."""
        path = self.told("The full log: ")[-1]["text"].split("The full log: ", 1)[1].splitlines()[0]
        return path.removesuffix(" in your clone")

    def asks(self, kind):
        return [a for a in entities("ask") if a["open"] and a["place"] == self.id and a["kind"] == kind]

    def there(self, *words, seat=None):
        """What Git says in the clone of the builder, or of another seat's container."""
        if not self.contained:
            return git(*words, at=os.path.relpath(self.clone, ROOT))
        r = run_inside(seat or self.builder, "git", "-C", self.clone, *words)
        return r.stdout.strip() if r.returncode == 0 else f"exit {r.returncode}: {r.stderr.strip()}"

    def seat_takes(self, seat, step, outcome, run=(), **reply):
        """Has a seat take one step and end its turn with that outcome."""
        idle(seat)
        tell(seat, step, run=[f"cd {self.clone} && {c}" for c in run], outcome=outcome, hand=HAND, reply=reply)
        if not self.contained:
            return idle(seat)
        did(seat, step)
        wrong = [r for r in log(seat, "ran", step) if r["code"] != 0]
        if wrong:
            raise RuntimeError(f"{seat}'s step {step}: {wrong}")

    def builds(self, step, *run):
        """The builder hands on a commit, and Mork takes it."""
        before = self.head
        self.seat_takes(self.builder, step, "built", run, review=2.0)
        return wait(f"{self.id}'s commit of {step} to be taken", lambda: self.head != before and self.head)

    def quiet(self):
        """Mork has asked the builder, once, to carry on a card where nothing moves, and that turn is over."""
        wait(f"{self.id} to be quiet", lambda: self.card().get("stalled"))
        idle(self.builder)

    def replaced(self, step):
        """Docker loses the builder's container, and `resume` makes another, where it takes that step."""
        idle(self.builder)
        writer = [j["id"] for j in turns(self.builder) if j.get("checkout_writer")][-1]
        wait(f"{self.id}'s capture of {writer}", lambda: any(
            what == "bundle" and j["purpose"].get("writer") == writer
            and (j.get("settled") or {}).get("outcome") == "applied"
            for what, j in work()))
        old = container(self.builder)
        docker("rm", "-f", old["id"])
        tell(self.builder, step, outcome="working")
        held_with(self.builder, self.head)
        resume(self.builder)
        wait("a new clone", lambda: container(self.builder)["name"] != old["name"]
             and container(self.builder).get("stands"))
        did(self.builder, step)

    def starts(self):
        """From its start to the request to build."""
        flags = ["--visual"] if self.visual else []
        ok, said = ctl("start", self.id, "--mode", "full", *flags, "--difficulty", "2.0")
        if not ok:
            raise RuntimeError(f"start {self.id}: {said}")
        if self.visual:
            check(f"{self.id} starts in visual mode", self.card()["visual"] is True)
        wait(f"{self.builder}'s first turn", lambda: turns(self.builder))
        self.seat_takes(self.builder, "outline", "brief-ready",
                        [f"{self.mork} ctl deliverables {self.id} {OUTLINE}"], handoff="Begin.")
        asks = wait("the outline's approval to be asked", lambda: self.asks("approve-brief"))
        if self.visual:
            check(f"{self.id}: outline approval stays with the operator", not asks[0].get("given"), asks[0])
            ok, said = ctl("--as", f"orchestrator:{self.forge.project}", "approve", self.id)
            check(f"{self.id}: orchestrator cannot approve the visual outline", not ok, said)
        ok, said = ctl("approve", self.id)
        if not ok:
            raise RuntimeError(f"approve {self.id}: {said}")
        wait("the planning turn", lambda: self.asked("Plan the next deliverable"))
        self.seat_takes(self.builder, "plan", "brief-ready")
        if self.visual:
            asks = wait("the plan's approval to be asked", lambda: self.asks("approve-brief"))
            check(f"{self.id}: plan approval stays with the operator",
                  not asks[0].get("given") and self.card()["stage"] == "brief" and not self.asked("Build it"),
                  asks[0])
            ok, said = ctl("--as", f"orchestrator:{self.forge.project}", "approve", self.id)
            check(f"{self.id}: orchestrator cannot approve the visual plan", not ok, said)
            ok, said = ctl("approve", self.id)
            if not ok:
                raise RuntimeError(f"approve plan {self.id}: {said}")
        wait("the request to build", lambda: self.asked("Build it"))
        idle(self.builder)

    def gate(self):
        """The live review card of this one."""
        return next(c for c in entities("card") if c["mode"] == "review" and c["review"].get("of") == self.id
                    and c["stage"] not in ("done", "closed"))

    def round_on(self, commit):
        """Waits until the review's foreman was asked for a round on that commit, and returns the foreman."""
        last = lambda: self.gate()["review"]["rounds"][-1]
        wait(f"{self.id}'s review round on {commit[:7]}",
             lambda: last()["commit"] == commit and last().get("asked") and not last().get("verdict"))
        foreman = f"{self.gate()['id']}/foreman"
        idle(foreman)
        return foreman

    def passes(self, commit):
        """The review's round on that commit passes."""
        foreman = self.round_on(commit)
        tell(foreman, f"pass-{commit[:7]}", outcome="review-pass", hand=HAND)
        wait("the round to pass", lambda: any(r["commit"] == commit and r.get("verdict") == "passed"
                                              for c in entities("card") if c["id"] == foreman.split("/")[0]
                                              for r in c["review"]["rounds"]))

    def published(self, commit):
        """Waits until that commit is the PR's head and the operator is asked for it."""
        asked = lambda: any(commit in a["text"] for a in self.asks("approve-pr"))
        pr = lambda: self.card().get("pr")
        wait(f"{self.id}'s PR at {commit[:7]}", lambda: pr() and self.forge.head(pr()) == commit and asked())
        return pr()

    def alarmed(self):
        return wait(f"{self.id}'s alarm", lambda: self.asks("alarm"))[0]

    def acknowledge(self):
        ok, said = ctl("ack", self.alarmed()["id"])
        if not ok:
            raise RuntimeError(f"ack: {said}")

    def lands(self):
        wait(f"{self.id} to land", lambda: self.card()["stage"] == "done")

    def leaves_nothing(self):
        """Whether no container of the card, or of a review of its branch or its PR, is left."""
        own = self.card()
        reviews = [c for c in entities("card") if c["mode"] == "review" and c["project"] == own["project"]]
        cards = {self.id, *(c["id"] for c in reviews if c["branch"] == own["branch"] or c.get("pr") == own["pr"])}
        left = lambda: [c for c in entities("container") if c["card"] in cards]
        return within(f"{self.id}'s containers to go", lambda: not left())


def tied(kind, commit):
    """What the journal has of the checks or the suites that passed on that commit."""
    passed = lambda r: r.get("passed") is True or r.get("result") == "passed"
    return [r for r in results(kind) if passed(r) and commit in (r["head"], r.get("commit"))]


def host_jobs():
    """What the host itself ran for the cards of the projects with containers, by what each was for: a candidate has a
    container of its own."""
    of = lambda j: (j["owner"], (j.get("purpose") or {}).get("card") or "")
    here = [(what, j) for what, j in work() if not j["spec"].get("container") and not common.apart(what, j)]
    return [what for what, j in here if any(x.startswith(CONTAINED) for x in of(j))]


def nothing_on_the_host():
    return not host_jobs() and not os.path.exists(MARK)


def again(edit=None):
    """Starts Mork again, with other settings when `edit` gives them, while a card may be held."""
    kill_main()
    if edit is not None:
        write(CONFIG, edit)
    start(losing=True)


def repository(server, project, at, commands=True):
    """A repository on a simulated forge, and the operator's checkout of it."""
    forge = Forge(server, project, at)
    os.makedirs(forge.bare, mode=0o700)
    bare = os.path.relpath(forge.bare, ROOT)
    git("init", "-q", "--bare", "-b", "master", "--object-format=sha1", at=bare)
    write(f"{forge.bare}/hooks/post-receive", RECEIVED)
    os.chmod(f"{forge.bare}/hooks/post-receive", 0o755)
    os.makedirs(f"{ROOT}/{at}/tools", mode=0o700)
    write(f"{ROOT}/{at}/README.md", f"The disposable repository of {project}.\n")
    write(f"{ROOT}/{at}/.gitignore", "node_modules/\nreport.txt\n")
    for name, does in COMMANDS.items() if commands else ():
        waits = "" if name == "install" else WAITS % name
        text = COMMAND % {"planted": PLANTED, "name": name, "waits": waits, "does": does}
        write(f"{ROOT}/{at}/tools/{name}.sh", text)
    git("init", "-q", "-b", "master", "--object-format=sha1", at=at)
    git("remote", "add", "origin", forge.bare, at=at)
    git("add", "-A", at=at)
    git("commit", "-qm", "Start", at=at)
    theirs.add(git("rev-parse", "HEAD", at=at))
    git("push", "-q", "origin", "master", at=at)
    if isinstance(server, FakeGitHub):
        server.repo(forge.repo)
    else:
        server.repos[forge.repo] = {}
    return forge


def prepare():
    global bitbucket, github
    for d in ("home/agent-home", "user/.config/mork", "run", "tools", "bin", "lib", "home/logins/claude/main",
              "home/logins/codex"):
        os.makedirs(f"{ROOT}/{d}", mode=0o700)
    for tool in ("git", "sh", "tar", "true"):
        os.symlink(shutil.which(tool), f"{TOOLS}/{tool}")
    shutil.copy2(os.environ["MORK_BIN"], BIN)
    # The host's own seats run the stand-in too, by the Node of the containers' image. Mork finds it beside itself.
    here = os.path.dirname(os.path.realpath(__file__))
    shutil.copy(f"{here}/steps.js", f"{ROOT}/lib/")
    write(f"{ROOT}/bin/claude", open(f"{here}/claude").read().replace("/usr/bin/env node", f"{ROOT}/node", 1))
    os.chmod(f"{ROOT}/bin/claude", 0o755)
    write(f"{ROOT}/gh.token", f"{TOKEN}\n")
    write(f"{ROOT}/user/.config/mork/bitbucket-token", f"token={BITBUCKET_TOKEN}\nuser={BOT}\napprover={APPROVER}\n")
    write(f"{ROOT}/user/.config/mork/merge-token", f"token={MERGE_TOKEN}\nuser={APPROVER}\n")
    bitbucket, github = FakeBitbucket(f"{ROOT}/bitbucket"), FakeGitHub(f"{ROOT}/github", live=True)

    made = [repository(bitbucket, "host", "host", commands=False), repository(bitbucket, "demo", "repo"),
            repository(github, "hub", "hub"), repository(bitbucket, "copied", "copied"),
            repository(bitbucket, "unfit", "unfit")]
    cards = {"host": ["A card on the host."], "demo": ["The first card.", "The second card."],
             "hub": ["A card on GitHub."], "copied": ["Not started."], "unfit": ["Not started."]}
    for name, texts in cards.items():
        for sub in ("tasks", "completed", "archive/tasks"):
            os.makedirs(f"{ROOT}/{name}-board/backlog/{sub}", mode=0o700)
        board(f"{ROOT}/{name}-board", name, texts)
    own = {
        "host": 'test = "true"\n',
        "demo": f"install = \"sh tools/install.sh\"\nchecks = '{CHECKS}'\ntest = \"{SUITE}\"\nslots = 4\n{SECTION}",
        "hub": f"install = \"sh tools/install.sh\"\nchecks = '{CHECKS}'\ntest = \"{SUITE}\"\nslots = 4\n{SECTION}",
        "copied": f'test = "true"\ncopy = ["settings.local"]\n{SECTION}',
        "unfit": f'checks = "sh {ROOT}/unfit/check.sh"\ntest = "true"\n{SECTION}',
    }
    projects = ""
    for forge in made:
        hosted = (f'kind = "github", owner = "{OWNER}", repo = "{forge.repo}", token = "{ROOT}/gh.token", '
                  f'approver = "{APPROVER}", merge = "manual"' if forge.on_github
                  else f'kind = "bitbucket", workspace = "{OWNER}", slug = "{forge.repo}", merge = "approval"')
        projects += (f'[projects.{forge.project}]\nrepo = "{ROOT}/{forge.at}"\nforge = {{ {hosted} }}\n'
                     f'board = {{ kind = "markdown", path = "{ROOT}/{forge.project}-board" }}\n{own[forge.project]}')
    unwalled = "".join(f'[seats.{role}]\nwall = "none"\n' for role in ("builder", "review-foreman", "reviewer"))
    write(CONFIG, f"""[mork]
poll_seconds = 1
max_test_runs = 6
update_check_url = ""
[git]
author = "Demo <demo@example.invalid>"
[pools.main]
cli = "claude"
monthly = 200
{SEATS}{unwalled}{projects}""")
    sign_in("demo-access-1")
    return made[:3]


def conflicting(full, name, base, scene_words):
    """Somebody replaces the card's branch by a commit that conflicts with its head, which holds the base already. The
    builder is asked to merge that very commit, and does."""
    forge, head, pushes = full.forge, full.head, len(full.forge.pushed(full.branch))
    held = full.there("merge-base", head, "origin/master") == full.there("rev-parse", "origin/master") == base
    commit = forge.outside(full.branch, "origin/master", "Another take", **{f"{name}_txt": "theirs\n"})
    alarm = full.alarmed()
    check(f"{scene_words}: the outside push raises the alarm, and the card's head holds the base already",
          held and "moved outside Mork" in alarm["text"], alarm["text"])
    full.acknowledge()
    asked = within("the request to merge the PR's head", lambda: full.asked("Merge the PR's head"))
    told = full.asked("Merge the PR's head")
    check(f"{scene_words}: once it is acknowledged, the builder is asked to merge the PR's head",
          asked and len(told) == 1 and commit in told[0]["text"] and not full.asked("Join the base"),
          told[0]["text"] if told else {k: full.card().get(k) for k in ("stage", "join", "landing")})
    if not asked:
        raise RuntimeError(f"{full.id} waits in {full.card()['stage']} with no request to its builder")
    idle(full.builder)
    ref = f"refs/remotes/pr/{commit[:7]}"
    check(f"{scene_words}: that commit is in its clone under its own name, and the base's names stay where they were",
          full.there("rev-parse", ref) == commit and full.there("rev-parse", "origin/master") == base
          and len(forge.pushed(full.branch)) == pushes, full.there("for-each-ref", "refs/remotes"))
    if full.contained:
        full.quiet()
        full.replaced("once-more")
        check(f"{scene_words}: Docker loses that container, and the next one's clone has both under the same names",
              full.there("rev-parse", ref) == commit and full.there("rev-parse", "origin/master") == base,
              full.there("for-each-ref", "refs/remotes"))
    merged = full.builds("merge-theirs", f"! git merge -q {commit}", f"echo both > {name}.txt", f"git add {name}.txt",
                         "git commit -q --no-edit")
    full.passes(merged)
    pr = full.published(merged)
    check(f"{scene_words}: the merged commit passes and updates the same PR, on top of the outside commit",
          len(forge.prs()) == pr and forge.pushed(full.branch)[pushes:] == [merged]
          and full.there("merge-base", merged, commit) == commit, forge.pushed(full.branch))
    return pr, merged


def merged_on_approval(full, pr, commit, scene_words):
    forge = full.forge
    forge.looks()
    check(f"{scene_words}: nothing merges it before the operator approves that head",
          forge.merges(pr) == 0 and full.card()["stage"] == "merging", full.card()["stage"])
    forge.approve(pr)
    full.lands()
    check(f"{scene_words}: the approval merges it once, and the card lands",
          forge.merges(pr) == 1 and git("merge-base", "--is-ancestor", commit, "master",
                                       at=os.path.relpath(forge.bare, ROOT)) == "", forge.prs()[pr - 1]["state"])


def on_the_host(forge):
    scene("1. A card on the host: an outside push that conflicts while its head holds the base (Bitbucket)")
    full = Full("host-1", forge, contained=False)
    full.starts()
    base = forge.tip("master")
    head = full.builds("one", "echo ours > one.txt", "git add one.txt", "git commit -qm One")
    full.passes(head)
    full.published(head)
    pr, merged = conflicting(full, "one", base, "on the host")
    merged_on_approval(full, pr, merged, "on the host")
    check("no seat of it had a container", not entities("container"))


def refusals():
    scene("2. What a full card can't have in such a project is refused, and nothing is made")
    made = lambda: [c["id"] for c in entities("card") if not c["id"].startswith(("host", "branch-host", "pr-host"))]
    for what, words, cid, more in (("a project with `copy` files", "`copy`", "copied-1", []),
                                   ("checks that no container can run", "`checks`", "unfit-1", [])):
        ok, said = ctl("start", cid, "--mode", "full", "--difficulty", "2.0", *more)
        check(what, not ok and "container" in said and words in said and not made(), said)


def failing(full):
    scene("3. Bitbucket: what fails publishes nothing")
    forge = full.forge
    full.starts()
    check("the card's one clone is in its builder's container, and the host has none",
          full.there("branch", "--show-current") == full.branch and not os.path.exists(f"{HOME}/clones/{full.id}"))
    head = full.builds("one", "echo wrong > one.txt", "echo yes > fail-suite.txt", "git add -A", "git commit -qm One")
    foreman = full.round_on(head)
    gate, reviewer = foreman.split("/")[0], f"{foreman.split('/')[0]}/reviewer-1"
    look = line(reviewer, "look", outcome="review-fail", run=[f"cd {full.clone} && {c}" for c in finding(
        "one", "one.txt", "one.txt has the wrong word", "Run its index.sh from the root: it exits 1.", index_sh=SCRIPT,
        wanted="fixed\n")])
    full.seat_takes(foreman, "spawn", "working", [
        f"mork ctl spawn {gate} reviewer 'Read the change.\n{ours(look)}' --topic correctness"
        " --difficulty correctness=2.0"])
    did(reviewer, "look")
    full.seat_takes(foreman, "fail", "review-fail", accepted=["1"], fix_difficulty="backend=2.0")
    told = wait("the failures", lambda: full.told("one.txt has the wrong word"))
    idle(full.builder)
    check("the builder gets the failed suite and the reviewer's finding", "The suite failed" in told[0]["text"]
          and [r["passed"] for r in results("suite.result") if head in (r["head"], r.get("commit"))] == [False],
          told[0]["text"])
    check("the whole log it is told of is in its clone", full.log_named().startswith(".git/")
          and WHY in run_inside(full.builder, "cat", f"{full.clone}/{full.log_named()}").stdout, full.log_named())
    check("and nothing was published: the forge has no branch, no push and no PR",
          forge.branches() == ["master"] and not forge.pushed(full.branch) and not forge.prs() and not forge.opened(),
          forge.branches())
    return gate, foreman, reviewer


def publishing(full, gate, foreman, reviewer):
    forge = full.forge
    hold = f"{forge.bare}/hold"
    os.mkfifo(hold)
    proof = f"sh {FOUND}/existing/1/index.sh"
    head = full.builds("fix", f"! {proof}", "echo fixed > one.txt", "git rm -q fail-suite.txt", proof, "git add -A",
                       "git commit -qm Fix")
    full.round_on(head)
    again_ = line(reviewer, "again", outcome="review-pass",
                  run=[f"cd {full.clone} && {c}" for c in (proof, f"mork ctl resolve {gate} 1")])
    full.seat_takes(foreman, "call", "working", [
        f"mork ctl say {reviewer}/dm --to reviewer-1 --kind request --text 'Check the fix.\n{ours(again_)}'"])
    did(reviewer, "again")
    full.passes(head)
    wait("the push to be taken", lambda: os.path.exists(f"{forge.bare}/reached"))
    kill_main()
    os.unlink(hold)
    unsaid = full.card().get("pushed") is None and forge.tip(full.branch) == head
    bitbucket.opening.arm()
    start()
    wait("the PR to be made", bitbucket.opening.reached.is_set)
    kill_main()
    bitbucket.opening.over.set()
    unsaid = unsaid and full.card().get("pr") is None and len(forge.prs()) == 1
    check("Mork was killed after the forge took the push and again after it made the PR, before it knew of either",
          unsaid)
    start()
    pr = full.published(head)
    forge.looks()
    check("started again it goes on with both: one push and one PR", forge.pushed(full.branch) == [head]
          and forge.opened() == 1 and len(forge.prs()) == pr == 1, (forge.pushed(full.branch), forge.opened()))
    ran = {kind: [r.get("image") for r in tied(kind, head)] for kind in ("checks.result", "suite.result")}
    image = docker("image", "inspect", "--format", "{{.Id}}", IMAGE).stdout.strip()
    check("its head is the commit that passed the checks, the suite and the review, in the builder's container",
          forge.head(pr) == head == full.there("rev-parse", "HEAD") and all(set(v) == {image} for v in ran.values())
          and f"test {head}" in inside(full.builder, "sh", "-c", 'cat "$HOME/runs"')[1], ran)
    return pr, head


def bare_of_secrets(full, box):
    """Whether a verification container has no agent, login, forge token or host checkout, and Mork refuses it."""
    seat, info = full.verify, common.inspect(box["id"])
    mounts = [m["Source"] for m in info["Mounts"]]
    hidden = (f"{ROOT}/repo", f"{ROOT}/hub", f"{ROOT}/user", f"{ROOT}/gh.token", f"{HOME}/clones", f"{HOME}/trains",
              f"{HOME}/mirrors", f"{HOME}/logins")
    tokens = "|".join((TOKEN, BITBUCKET_TOKEN, MERGE_TOKEN, forges.basic(BOT, BITBUCKET_TOKEN).split()[1]))
    looks = f"env | grep -E '{tokens}'; grep -rlE '{tokens}' $HOME {full.clone} /run/mork 2>/dev/null"
    found = inside(seat, "sh", "-c", looks)
    asked = run_inside(seat, "mork", "ctl", "status")
    saw = {"mounts": [m for m in mounts if m.startswith(hidden)], "found": found[1],
           "agent": [a["key"] for a in entities("agent") if a["key"] == seat],
           "login": inside(seat, "ls", "/run/mork/login")[0] == 0, "asks": asked.returncode == 0,
           "docker": [t for t in tokens.split("|") if t in str(info)]}
    return not any(saw.values()), saw


def moved_base(full, pr, head):
    scene("4. Bitbucket: the operator's approval, and a base that moved before it")
    forge = full.forge
    forge.looks()
    check("nothing merges before the approval", forge.merges(pr) == 0 and full.card()["stage"] == "merging")
    tip = forge.outside("master", "origin/master", "Move the base", base_txt="newer\n")
    forge.approve(pr)
    at, box = candidate(full.id)
    under_way("checks", at, of=full.id)
    parents = [full.there("rev-parse", ref, seat=full.verify) for ref in ("HEAD^1", "HEAD^2", "origin/master")]
    check("the approved head merged with the new base is checked in a verification container, in a clone of its own",
          parents == [head, tip, tip] and box["id"] != container(full.builder)["id"], parents)
    clean, saw = bare_of_secrets(full, box)
    check("that container has no agent, login, forge token or host checkout, and Mork refuses it", clean, saw)
    full.seat_takes(full.builder, "meanwhile", "working")
    check("the builder answers a message while that run goes on",
          full.card()["landing"].get("clone") == box["candidate"] and full.there("rev-parse", "HEAD") == head)

    docker("rm", "-f", box["id"])
    first = wait("a red ask", stuck, losing=True)
    check("the container is lost: the card waits behind a red ask", len(first) == 1 and full.id in first[0], first)
    config, jobs = open(CONFIG).read(), len(host_jobs())
    begin = config.index("[projects.demo]")
    again(config[:begin] + config[begin:].replace(SECTION, "", 1))
    ok, said = ctl("resume", full.id)
    second = wait("another red ask", lambda: [a for a in stuck() if a not in first], losing=True)
    # The lost container's record goes a little after the card is held again: only another one would be the retry's.
    cleared = gone(box)
    boxes = [c["name"] for c in entities("container") if c["agent"] == full.verify]
    ran = host_jobs()[jobs:]
    check("with the project's section gone, `resume` is held again, no container is made and nothing runs on the host",
          ok and cleared and not boxes and not ran and nothing_on_the_host(), (said, second, cleared, boxes, ran))
    again(config)
    ok, said = ctl("resume", full.id)
    wait("the ask to close", lambda: not stuck(), losing=True)
    same, new = candidate(full.id)
    check("with the section back, `resume` makes a new container at the same commit",
          ok and same == at and new["name"] != box["name"], said)
    let("checks", "test", of=full.id)
    full.lands()
    check("the pass pushed nothing and asked nobody again: the approved head merged, once",
          forge.pushed(full.branch) == [head] and forge.merges(pr) == 1 and forge.opened() == 1
          and forge.prs()[pr - 1]["state"] == "MERGED", forge.pushed(full.branch))
    check("no container of the card or its review is left", full.leaves_nothing() and gone(new), entities("container"))


def reviewed_too(full, pr, commit):
    """The outside push has the PR reviewed by itself. That review fails its suite and has a finding."""
    review = f"pr-{full.forge.project}-{pr}"
    foreman, before = f"{review}/foreman", full.log_named()
    at, box = candidate(review)
    let("checks", "test", of=review)
    rounds = lambda: next(c for c in entities("card") if c["id"] == review)["review"]["rounds"]
    wait(f"{review}'s round", lambda: rounds() and rounds()[-1].get("asked"))
    full.seat_takes(foreman, "fail", "review-fail", finding(
        "two", "needs.txt", "needs.txt has nothing beside it", "Run its index.sh from the root: it exits 1.",
        index_sh="#!/bin/sh\ntest -e gives.txt\n"), accepted=["new/two"], fix_difficulty="backend=2.0")
    told = wait("the PR's findings", lambda: full.asked(f"PR {pr}'s findings"))
    idle(full.builder)
    check("the PR's own review of that commit fails too: its suite and its finding go to the builder",
          at == commit and len(told) == 1 and "The suite failed" in told[0]["text"]
          and "needs.txt has nothing beside it" in told[0]["text"] and gone(box), told[0]["text"])
    named = full.log_named()
    text = run_inside(full.builder, "cat", f"{full.clone}/{FOUND}/existing/1/finding.md").stdout
    check("that suite's whole log and that finding's folder are in the builder's own container",
          named != before and WHY in run_inside(full.builder, "cat", named).stdout
          and "needs.txt has nothing beside it" in text, (named, text))


def outside_pushes(forge):
    scene("5. Bitbucket: somebody else pushes to the PR, first what merges, then what conflicts")
    full = Full("demo-2", forge)
    full.starts()
    base = forge.tip("master")
    head = full.builds("two", "echo ours > two.txt", "git add two.txt", "git commit -qm Two")
    full.passes(head)
    pr = full.published(head)
    commit = forge.outside(full.branch, "origin/master", "Rewrite the branch", two_txt="ours\n", needs_txt="gives\n")
    full.alarmed()
    forge.approve(pr)
    forge.looks()
    check("the alarm holds the card, though the operator approved the outside commit",
          forge.merges(pr) == 0 and not [c for c in entities("container") if c["agent"] == full.verify])
    full.acknowledge()
    at, box = candidate(full.id)
    under_way("checks", at, of=full.id)
    seen = {full.there("rev-parse", ref, seat=full.verify) for ref in ("HEAD^1", "HEAD^2")}
    check("acknowledged, Mork's merge of both heads is checked in a verification container, and nothing is published",
          seen == {commit, head} and forge.pushed(full.branch) == [head] and forge.merges(pr) == 0, seen)
    full.replaced("anew")
    ran = inside(full.builder, "sh", "-c", 'cat "$HOME/runs"')[1].splitlines()
    check("Docker loses the builder's container during that run: the next one gets the project's install, and the run"
          " goes on", ran == [f"install {head}"] and container(full.verify)["name"] == box["name"], ran)
    let("checks", "test", of=full.id)
    full.passes(at)
    told = wait("the failed suite", lambda: full.told("The suite failed"))
    idle(full.builder)
    check("its suite fails there: the builder is told, nothing is pushed and the container goes",
          len(told) == 1 and "verification container" in told[0]["text"] and forge.pushed(full.branch) == [head]
          and forge.head(pr) == commit and gone(box), told[0]["text"])
    check("the whole log it is told of outlives that container and is in the builder's own",
          WHY in run_inside(full.builder, "cat", full.log_named()).stdout, full.log_named())
    reviewed_too(full, pr, commit)
    proof = f"sh {FOUND}/existing/1/index.sh"
    fixed = full.builds("give", f"grep -q '{WHY}' {full.log_named()}", f"! {proof}", "echo given > gives.txt", proof,
                        "git add gives.txt", "git commit -qm Give")
    at, box = candidate(full.id)
    let("checks", "test", of=full.id)
    full.passes(at)
    full.published(at)
    forge.looks()
    check("with the builder's fix the merge passes there, and that very commit updates the same PR",
          at != fixed and forge.pushed(full.branch) == [head, at] and len(forge.prs()) == pr
          and tied("suite.result", at) and gone(box), forge.pushed(full.branch))
    check("the approval of the outside commit isn't one of this head: the operator is asked again",
          forge.merges(pr) == 0 and len(full.asks("approve-pr")) == 1, [a["text"] for a in full.asks("approve-pr")])
    pr, merged = conflicting(full, "two", base, "in a container")
    merged_on_approval(full, pr, merged, "in a container")
    check("no container of the card or of a review of its PR is left", full.leaves_nothing(), entities("container"))


def on_github(forge):
    scene("6. GitHub: a lost PR opening, the operator's own merge, and a merge by hand during a verification")
    full = Full("hub-1", forge)
    full.starts()
    github.opening.arm()
    head = full.builds("one", "echo ours > one.txt", "git add one.txt", "git commit -qm One")
    full.passes(head)
    wait("the PR's opening", github.opening.reached.is_set)
    kill_main()
    github.opening.over.set()
    none = not forge.prs()
    start()
    pr = full.published(head)
    check("Mork was killed before the forge made the PR: started again it makes one, with one push",
          none and len(forge.prs()) == pr == 1 and forge.opened() == 1 and forge.pushed(full.branch) == [head],
          (forge.opened(), forge.pushed(full.branch)))
    forge.approve(pr)
    forge.looks()
    check("the project merges by hand: an approval there merges nothing", forge.merges(pr) == 0
          and full.card()["stage"] == "merging" and "merge my PR" in full.asks("approve-pr")[0]["text"],
          full.asks("approve-pr")[0]["text"])
    commit = forge.outside(full.branch, "origin/master", "Rewrite the branch", one_txt="ours\n", more_txt="more\n")
    full.acknowledge()
    at, box = candidate(full.id)
    under_way("checks", at, of=full.id)
    clean, saw = bare_of_secrets(full, box)
    parents = {full.there("rev-parse", ref, seat=full.verify) for ref in ("HEAD^1", "HEAD^2")}
    check("an outside push is merged and verified in a container of its own, as on Bitbucket",
          clean and parents == {commit, head}, (saw, parents))
    let("checks", "test", of=full.id)
    full.passes(at)
    full.published(at)
    check("and that commit updates the same PR", forge.pushed(full.branch) == [head, at] and len(forge.prs()) == pr
          and gone(box), forge.pushed(full.branch))
    forge.outside(full.branch, f"origin/{full.branch}", "One more", last_txt="last\n")
    full.acknowledge()
    last, box = candidate(full.id)
    under_way("checks", last, of=full.id)
    idle(full.builder)
    tell(full.builder, "busy", until="never", records=1, outcome="working")
    wait("the builder's turn", lambda: log(full.builder, "wrote", "busy"))
    sha = forges.merge_branch(github.git_root, forge.repo, full.branch, "master")
    github.close_pr(forge.repo, pr, merged=True, merge_sha=sha)
    full.lands()
    check("merged by hand during that run and a turn of the builder, the card lands and Mork merges nothing itself",
          forge.merges(pr) == 0 and forge.pushed(full.branch) == [head, at], forge.pushed(full.branch))
    check("the run and the turn end, and no container is left", full.leaves_nothing() and gone(box),
          entities("container"))


def nothing_left(made):
    scene("7. The end")
    folder = lambda name: sorted(os.listdir(f"{HOME}/{name}")) if os.path.isdir(f"{HOME}/{name}") else []
    left = lambda: (entities("container"), list(processes("mini")), *map(folder, ("containers", "trains", "clones")),
                    docker("ps", "-aq", "--filter", f"ancestor={IMAGE}").stdout.split())
    check("no container, Mini-Mork or clone is left", within("the clean-up", lambda: not any(left())), left())
    networks = docker("network", "ls", "--filter", "label=mork.container", "--format", "{{.Name}}").stdout.split()
    own = {name for (name,) in rows("select json_extract(data, '$.name') from events where kind = 'container.cloned'")}
    check("nor a network of one", not own & set(networks), networks)
    ran = [j for j in turns() if j["owner"].startswith(CONTAINED)]
    check(f"all {len(ran)} turns of the cards in containers ran there",
          ran and all(j["spec"].get("container") for j in ran))
    check("for those cards the host ran nothing, neither a candidate's Git nor a command of the projects",
          nothing_on_the_host(), sorted(set(host_jobs())))
    candidates = [j for what, j in work() if common.apart(what, j)]
    check(f"the {len(candidates)} candidates' containers are gone",
          candidates and within("them to go", lambda: not common.candidates_left()), common.candidates_left())
    branches = lambda project: {c["branch"] for c in entities("card") if (c["mode"], c["project"]) == ("full", project)}
    pushed = [commit for forge in made for branch in branches(forge.project) for commit in forge.pushed(branch)]
    unproven = [commit for commit in pushed if commit not in passed_rounds()]
    check(f"each of the {len(pushed)} commits that Mork pushed was pushed once, after its review passed",
          len(pushed) == len(set(pushed)) and not unproven, unproven)


def passed_rounds():
    return {r["commit"] for c in entities("card") if c["mode"] == "review" for r in c["review"]["rounds"]
            if r.get("verdict") == "passed"}


def run():
    host, demo, hub = prepare()
    start()
    on_the_host(host)
    refusals()
    first = Full("demo-1", demo, visual=True)
    moved_base(first, *publishing(first, *failing(first)))
    outside_pushes(demo)
    on_github(hub)
    nothing_left((host, demo, hub))


if __name__ == "__main__":
    play(run)
