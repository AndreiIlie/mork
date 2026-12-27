"""The PR review's scenario of docs/container-agents-demo.sh: automatic, tagged and manual PR reviews in containers,
stopped seat containers kept while their PR stays open, thread reads, external deletion, compatible reload, the
incompatible-protocol upgrade exception, approval merging and PR closure clean-up against a local simulated GitHub.

usage: pr.py <scratch folder> <image> <the other build's commit>, as common.py says, with INCOMPAT_MORK_BIN and
INCOMPAT_COMMIT set for the incompatible-protocol build.
"""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import hashlib
import json
import os
import shutil
import subprocess
import sys
import threading
import time
from urllib.parse import parse_qs, urlparse

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
import builder
import common
from builder import CHECKS, CLONE, FOUND, HAND, MARK, MIRROR, PLANTED, finding, holds, in_clone, numbers, results, work
from common import (
    BIN, HOME, IMAGE, OTHER, ROOT, SEATS, TOOLS, board, check, container, ctl, did, docker, entities, git, idle,
    inside, line, log, play, processes, prompts, reload, rows, run_inside, scene, sign_in, start, stuck, tell, turns,
    wait, within, write,
)

INCOMPAT = os.environ["INCOMPAT_COMMIT"]
TOKEN = "ghp_demo_container_pr_token"
BOT = "review-bot"
APPROVER = "approver"
OWNER = "demo-org"
SUITE = "sh tools/test.sh"
PR1, PR2, PR3 = "pr-demo-1", "pr-demo-2", "pr-demo-3"
FOREMAN1, REV1, REV2 = f"{PR1}/foreman", f"{PR1}/reviewer-1", f"{PR1}/reviewer-2"
FOREMAN2, FOREMAN3 = f"{PR2}/foreman", f"{PR3}/foreman"

# Fails on `one.txt != "fixed\n"` and passes once fixed, without naming forbidden words in the proof text.
SCRIPT = '#!/bin/sh\ntest "$(cat one.txt)" = "$(cat "$(dirname "$0")/wanted")"\n'
SCRIPT3 = '#!/bin/sh\ntest "$(cat three.txt)" = "fixed3"\n'
COMMAND = """set -e
%(planted)s
echo "%(name)s $(git rev-parse HEAD)" >> "$HOME/runs"
while ! test -e "$HOME/go-%(name)s"; do sleep 0.1; done
%(does)s
"""
COMMANDS = {
    "install": "echo installed > node_modules/installed",
    "checks": 'test "$#" -eq 0',
    "test": "test -e node_modules/installed && ! test -e fail-suite.txt && echo passed > report.txt",
}


class FakeGitHub:
    """In-process GitHub REST + GraphQL stand-in backed by local bare Git repositories."""

    def __init__(self, git_root):
        self.git_root = git_root
        self.lock = threading.Lock()
        self.repos = {}
        self.next_comment = 100
        self.next_issue_comment = 1000
        self.requests = []
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), self._handler())
        self.port = self.server.server_address[1]
        self.api_url = f"http://127.0.0.1:{self.port}/"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def repo(self, name):
        return self.repos.setdefault(name, {"next_pr": 1, "prs": {}})

    def open_pr(self, repo_name, branch, dest, head, title, author="colleague", fork=False, body="", number=None):
        with self.lock:
            r = self.repo(repo_name)
            n = number if number is not None else r["next_pr"]
            r["next_pr"] = max(r["next_pr"], n + 1)
            head_repo = f"other-org/{repo_name}" if fork else f"{OWNER}/{repo_name}"
            r["prs"][n] = {
                "number": n,
                "title": title,
                "body": body,
                "state": "open",
                "merged": False,
                "merged_at": None,
                "merge_commit_sha": None,
                "mergeable": True,
                "author": author,
                "branch": branch,
                "head": head,
                "head_repo": head_repo,
                "dest": dest,
                "updated_at": "2026-01-01T00:00:00Z",
                "reviews": [],
                "review_comments": [],
                "issue_comments": [],
                "threads": {},
            }
            return n

    def update_head(self, repo_name, n, head):
        with self.lock:
            p = self.repos[repo_name]["prs"][n]
            p["head"] = head
            p["updated_at"] = f"2026-01-01T00:00:{len(self.requests) % 59 + 1:02d}Z"

    def add_reply(self, repo_name, n, root_raw_id, body, author="colleague"):
        with self.lock:
            p = self.repos[repo_name]["prs"][n]
            cid = self.next_comment
            self.next_comment += 1
            p["review_comments"].append({
                "id": cid,
                "body": body,
                "in_reply_to_id": root_raw_id,
                "user": {"login": author},
                "created_at": f"2026-01-01T00:01:{cid % 59:02d}Z",
            })
            return cid

    def approve(self, repo_name, n, head, by=APPROVER):
        with self.lock:
            p = self.repos[repo_name]["prs"][n]
            p["reviews"].append({"user": {"login": by}, "state": "APPROVED", "commit_id": head})

    def close_pr(self, repo_name, n, merged=False, merge_sha=None):
        with self.lock:
            p = self.repos[repo_name]["prs"][n]
            p["state"] = "closed"
            p["merged"] = merged
            if merged:
                p["merged_at"] = "2026-01-01T00:10:00Z"
                p["merge_commit_sha"] = merge_sha or p["head"]

    def pr_data(self, repo_name, n):
        with self.lock:
            return json.loads(json.dumps(self.repos[repo_name]["prs"][n]))

    def _pr_json(self, repo_name, p):
        return {
            "number": p["number"],
            "title": p["title"],
            "body": p["body"],
            "state": p["state"],
            "merged": p["merged"],
            "merged_at": p["merged_at"],
            "merge_commit_sha": p["merge_commit_sha"],
            "mergeable": p["mergeable"],
            "user": {"login": p["author"]},
            "head": {"ref": p["branch"], "sha": p["head"], "repo": {"full_name": p["head_repo"]}},
            "base": {"ref": p["dest"]},
            "updated_at": p["updated_at"],
            "html_url": f"http://127.0.0.1:{self.port}/{OWNER}/{repo_name}/pull/{p['number']}",
        }

    def _merge_git(self, repo_name, branch, dest):
        bare = f"{self.git_root}/{OWNER}/{repo_name}.git"
        tmp = f"{ROOT}/merge-tmp-{repo_name}-{int(time.time() * 1000)}"
        try:
            env = common.environment() | {
                "GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z",
                "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z",
            }
            who = ["-c", "user.name=Demo", "-c", "user.email=demo@example.invalid"]
            subprocess.run(["git", *who, "clone", "-q", bare, tmp], env=env, check=True, capture_output=True)
            subprocess.run(["git", *who, "-C", tmp, "checkout", "-q", dest], env=env, check=True, capture_output=True)
            subprocess.run(
                ["git", *who, "-C", tmp, "merge", "-q", "--no-ff", f"origin/{branch}", "-m", f"Merge {branch}"],
                env=env, check=True, capture_output=True,
            )
            sha = subprocess.check_output(["git", "-C", tmp, "rev-parse", "HEAD"], env=env, text=True).strip()
            subprocess.run(["git", "-C", tmp, "push", "-q", "origin", dest], env=env, check=True, capture_output=True)
            return sha
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def _handler(self):
        gh = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, fmt, *args):
                pass

            def _send(self, status, body):
                raw = json.dumps(body).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def _auth(self):
                if self.headers.get("Authorization") != f"Bearer {TOKEN}":
                    self._send(401, {"message": "Bad credentials"})
                    return False
                return True

            def _body(self):
                n = int(self.headers.get("Content-Length", "0"))
                return json.loads(self.rfile.read(n).decode()) if n else {}

            def do_GET(self):
                if not self._auth():
                    return
                parsed = urlparse(self.path)
                parts = [x for x in parsed.path.split("/") if x]
                qs = parse_qs(parsed.query)
                with gh.lock:
                    gh.requests.append(("GET", parsed.path))
                    if parts == ["user"]:
                        return self._send(200, {"login": BOT})
                    if len(parts) >= 4 and parts[0] == "repos" and parts[1] == OWNER:
                        repo_name = parts[2]
                        r = gh.repos.get(repo_name)
                        if r is None:
                            return self._send(404, {"message": "Not Found"})
                        if parts[3:] == ["pulls"]:
                            want_state = qs.get("state", ["open"])[0]
                            want_head = qs.get("head", [None])[0]
                            out = []
                            for p in r["prs"].values():
                                if want_state != "all" and p["state"] != want_state:
                                    continue
                                if want_head and f"{OWNER}:{p['branch']}" != want_head:
                                    continue
                                out.append(gh._pr_json(repo_name, p))
                            return self._send(200, out)
                        if len(parts) >= 5 and parts[3] in ("pulls", "issues") and parts[4].isdigit():
                            p = r["prs"].get(int(parts[4]))
                            if p is None:
                                return self._send(404, {"message": "Not Found"})
                            if parts[3] == "pulls" and len(parts) == 5:
                                return self._send(200, gh._pr_json(repo_name, p))
                            if parts[3] == "pulls" and parts[5:] == ["reviews"]:
                                return self._send(200, list(p["reviews"]))
                            if parts[3] == "pulls" and parts[5:] == ["comments"]:
                                return self._send(200, list(p["review_comments"]))
                            if parts[3] == "issues" and parts[5:] == ["comments"]:
                                return self._send(200, list(p["issue_comments"]))
                self._send(404, {"message": f"Unhandled GET {parsed.path}"})

            def do_POST(self):
                if not self._auth():
                    return
                parsed = urlparse(self.path)
                parts = [x for x in parsed.path.split("/") if x]
                body = self._body()
                with gh.lock:
                    gh.requests.append(("POST", parsed.path))
                    if parts == ["graphql"]:
                        return self._graphql(body)
                    if len(parts) >= 6 and parts[0] == "repos" and parts[1] == OWNER:
                        repo_name = parts[2]
                        r = gh.repos.get(repo_name)
                        if r is None or not parts[4].isdigit():
                            return self._send(404, {"message": "Not Found"})
                        p = r["prs"].get(int(parts[4]))
                        if p is None:
                            return self._send(404, {"message": "Not Found"})
                        if parts[3] == "pulls" and parts[5:] == ["comments"]:
                            cid = gh.next_comment
                            gh.next_comment += 1
                            row = {
                                "id": cid,
                                "body": body["body"],
                                "path": body.get("path"),
                                "line": body.get("line"),
                                "original_line": body.get("line"),
                                "commit_id": body.get("commit_id"),
                                "subject_type": body.get("subject_type"),
                                "user": {"login": BOT},
                                "created_at": f"2026-01-01T00:02:{cid % 59:02d}Z",
                            }
                            p["review_comments"].append(row)
                            tid = f"thread-{cid}"
                            p["threads"][tid] = {"id": tid, "root_id": cid, "isResolved": False, "resolvedBy": None}
                            return self._send(201, row)
                        if parts[3] == "pulls" and len(parts) == 8 and parts[5] == "comments" and parts[7] == "replies":
                            parent = int(parts[6])
                            cid = gh.next_comment
                            gh.next_comment += 1
                            row = {
                                "id": cid,
                                "body": body["body"],
                                "in_reply_to_id": parent,
                                "user": {"login": BOT},
                                "created_at": f"2026-01-01T00:03:{cid % 59:02d}Z",
                            }
                            p["review_comments"].append(row)
                            return self._send(201, row)
                        if parts[3] == "issues" and parts[5:] == ["comments"]:
                            cid = gh.next_issue_comment
                            gh.next_issue_comment += 1
                            row = {
                                "id": cid,
                                "body": body["body"],
                                "user": {"login": BOT},
                                "created_at": f"2026-01-01T00:04:{cid % 59:02d}Z",
                            }
                            p["issue_comments"].append(row)
                            return self._send(201, row)
                self._send(404, {"message": f"Unhandled POST {parsed.path}"})

            def do_PUT(self):
                if not self._auth():
                    return
                parsed = urlparse(self.path)
                parts = [x for x in parsed.path.split("/") if x]
                body = self._body()
                if len(parts) == 6 and parts[0] == "repos" and parts[1] == OWNER and parts[3] == "pulls" and parts[5] == "merge":
                    repo_name, n = parts[2], int(parts[4])
                    with gh.lock:
                        gh.requests.append(("PUT", parsed.path))
                        p = gh.repos.get(repo_name, {}).get("prs", {}).get(n)
                        if p is None:
                            return self._send(404, {"message": "Not Found"})
                        if body.get("sha") and p["head"] != body["sha"]:
                            return self._send(409, {"message": "Head branch was modified"})
                        branch, dest = p["branch"], p["dest"]
                    sha = gh._merge_git(repo_name, branch, dest)
                    with gh.lock:
                        p = gh.repos[repo_name]["prs"][n]
                        p["state"] = "closed"
                        p["merged"] = True
                        p["merged_at"] = "2026-01-01T00:05:00Z"
                        p["merge_commit_sha"] = sha
                    return self._send(200, {"merged": True, "sha": sha})
                self._send(404, {"message": f"Unhandled PUT {parsed.path}"})

            def _graphql(self, body):
                q, v = body.get("query", ""), body.get("variables") or {}
                if "reviewThreads" in q:
                    r = gh.repos.get(v.get("repo"), {})
                    p = r.get("prs", {}).get(v.get("pr"))
                    if p is None:
                        return self._send(200, {"errors": [{"message": "PR not found"}]})
                    nodes = []
                    for t in p["threads"].values():
                        root = next(c for c in p["review_comments"] if c["id"] == t["root_id"])
                        nodes.append({
                            "id": t["id"],
                            "isResolved": t["isResolved"],
                            "resolvedBy": {"login": t["resolvedBy"]} if t["resolvedBy"] else None,
                            "comments": {"nodes": [{"fullDatabaseId": t["root_id"],
                                                    "author": {"login": root["user"]["login"]}}]},
                        })
                    return self._send(200, {"data": {"repository": {"pullRequest": {
                        "reviewThreads": {"pageInfo": {"hasNextPage": False, "endCursor": None}, "nodes": nodes}
                    }}}})
                if "resolveReviewThread" in q:
                    tid = v.get("id")
                    for r in gh.repos.values():
                        for p in r["prs"].values():
                            if tid in p["threads"]:
                                p["threads"][tid]["isResolved"] = True
                                p["threads"][tid]["resolvedBy"] = BOT
                                return self._send(200, {"data": {"resolveReviewThread": {
                                    "thread": {"isResolved": True}
                                }}})
                    return self._send(200, {"errors": [{"message": f"Thread {tid} not found"}]})
                self._send(200, {"errors": [{"message": "Unsupported GraphQL operation"}]})

        return Handler


github = None
_base_env = common.environment


def pr_environment():
    env = _base_env()
    env.pop("HTTP_PROXY", None)
    env.pop("ALL_PROXY", None)
    env["NO_PROXY"] = "127.0.0.1,localhost"
    if github is not None:
        env["DEMO_GITHUB_API"] = github.api_url
        env["DEMO_GITHUB_GIT_DIR"] = f"{ROOT}/github"
    return env


common.environment = pr_environment


def card(cid):
    return next(c for c in entities("card") if c["id"] == cid)


def has_card(cid):
    return any(c["id"] == cid for c in entities("card"))


def verify_key(cid):
    return f"{cid}/verify"


def there(*words, seat):
    r = run_inside(seat, "git", "-C", CLONE, *words)
    return r.stdout.strip() if r.returncode == 0 else f"exit {r.returncode}: {r.stderr.strip()}"


def candidate(cid):
    vkey = verify_key(cid)

    def ready():
        made = [c for c in entities("container") if c["agent"] == vkey]
        tag = (card(cid).get("landing") or {}).get("clone")
        fits = lambda c: tag and c["candidate"] == tag and c["phase"] == "live" and c.get("stands")
        return len(made) == 1 and fits(made[0]) and made

    box = wait(f"{cid}'s verification container", ready)[0]
    return box["stands"], box


def let(cid, *names):
    vkey = verify_key(cid)
    for name in names:
        code, said = inside(vkey, "sh", "-c", f': > "$HOME/go-{name}"')
        if code:
            raise RuntimeError(f"{cid} {name} can't go on: {said}")


def noted(cid):
    code, text = inside(verify_key(cid), "sh", "-c", 'cat "$HOME/runs"')
    return text.splitlines() if code == 0 else []


def under_way(cid, name, commit):
    wait(f"{cid} {name} to begin", lambda: noted(cid)[-1:] == [f"{name} {commit}"])


def gone(box):
    left = lambda: (any(c["name"] == box["name"] for c in entities("container"))
                    or docker("container", "inspect", box["id"], ok=False).returncode == 0
                    or docker("network", "inspect", box["name"], ok=False).returncode == 0
                    or os.path.exists(f"{HOME}/containers/{box['name']}"))
    return within(f"{box['name']} to go", lambda: not left(), patience=30)


def rounds(cid):
    made = [c["review"]["rounds"] for c in entities("card") if c["id"] == cid]
    return made[0] if made else []


def round_asked(cid, n):
    foreman = f"{cid}/foreman"
    wait(f"{cid} round {n}", lambda: len(rounds(cid)) == n and rounds(cid)[-1].get("asked"))
    commit = rounds(cid)[-1]["commit"]
    wait(f"{foreman}'s turn for round {n}", lambda: any(j.get("head") == commit for j in turns(foreman)))
    idle(foreman)


def ends(seat, step, outcome, run=(), **reply):
    idle(seat)
    tell(seat, step, run=in_clone(run), outcome=outcome, hand=HAND, reply=reply)
    did(seat, step)
    wrong = [r for r in log(seat, "ran", step) if r["code"] != 0]
    if wrong:
        raise RuntimeError(f"{seat}'s step {step}: {wrong}")


def ask_reviewer(cid, reviewer, step, outcome, run=()):
    foreman = f"{cid}/foreman"
    ask = line(reviewer, step, outcome=outcome, run=in_clone(run)).replace("'", "'\"'\"'")
    name = reviewer.split("/")[-1]
    ends(foreman, f"ask-{step}", "working",
         [f"mork ctl say {reviewer}/dm --to {name} --kind request --text 'Check this.\n{ask}'"])
    did(reviewer, step)
    wrong = [r for r in log(reviewer, "ran", step) if r["code"] != 0]
    if wrong:
        raise RuntimeError(f"{reviewer}'s step {step}: {wrong}")


def ruled(cid, step, outcome, run=(), **reply):
    foreman = f"{cid}/foreman"
    idle(foreman)
    tell(foreman, step, run=in_clone(run), outcome=outcome, hand=HAND, reply=reply)
    wait(f"{cid} to complete", lambda: card(cid)["stage"] == "done")


def parked(seats):
    """Waits for each seat's container to reach `stopped`, with Docker stopped, no Mini-Mork and no login."""
    def all_parked():
        cs = {c["agent"]: c for c in entities("container") if c["agent"] in seats}
        if len(cs) != len(seats) or any(c["phase"] != "stopped" for c in cs.values()):
            return False
        minis = processes("mini")
        return all(f"{HOME}/containers/{c['name']}" not in minis for c in cs.values())

    wait("seat containers to stop", all_parked)
    out = {}
    for seat in seats:
        c = container(seat)
        info = common.inspect(c["id"])
        login_path = f"{HOME}/containers/{c['name']}/agent/login"
        out[seat] = {
            "id": c["id"],
            "name": c["name"],
            "running": info["State"]["Running"],
            "login": os.path.exists(login_path),
            "protocol": c.get("protocol"),
        }
    return out


def commit_push(branch, message, base=None, delete=(), **files):
    if base is not None:
        git("checkout", "-q", "-B", branch, base)
    else:
        git("checkout", "-q", branch)
    for name in delete:
        path = f"{ROOT}/repo/{name}"
        if os.path.exists(path):
            os.remove(path)
    for name, text in files.items():
        write(f"{ROOT}/repo/{name}", text)
    git("add", "-A")
    git("commit", "-qm", message)
    head = git("rev-parse", "HEAD")
    git("push", "-q", "origin", branch)
    git("checkout", "-q", "master")
    return head


def install_build(bin_path, commit, subject):
    git("commit", "-q", "--allow-empty", "-m", subject, at="mork-repo")
    got = git("rev-parse", "HEAD", at="mork-repo")
    if got != commit:
        raise RuntimeError(f"build `{subject}` expected commit {commit}, got {got}")
    at = f"{HOME}/builds/{commit}"
    os.makedirs(at)
    shutil.copy2(bin_path, f"{at}/mork")
    code = open(f"{at}/mork", "rb").read()
    manifest = json.loads(subprocess.check_output([f"{at}/mork", "version", "--json"], env=common.environment()))
    manifest |= {
        "format": 1, "commit": commit, "dirty": False, "built_ms": 1, "time_ms": 1,
        "sha256": hashlib.sha256(code).hexdigest(), "size": len(code), "subject": subject,
    }
    write(f"{at}/manifest.json", json.dumps(manifest))
    return commit


def make_bare(name):
    bare = f"{ROOT}/github/{OWNER}/{name}.git"
    os.makedirs(bare, mode=0o700)
    git("init", "-q", "--bare", "-b", "master", "--object-format=sha1", at=f"github/{OWNER}/{name}.git")
    return bare


def prepare():
    global github
    for d in ("home/agent-home", "user", "run", "tools", "bin", "mork-repo", "repo", "copied", "unfit",
              "mork-board/backlog/tasks", "mork-board/backlog/completed", "mork-board/backlog/archive/tasks",
              "board/backlog/tasks", "board/backlog/completed", "board/backlog/archive/tasks",
              "home/logins/claude/main", "home/logins/codex"):
        os.makedirs(f"{ROOT}/{d}", mode=0o700)
    for tool in ("git", "sh", "tar", "true"):
        os.symlink(shutil.which(tool), f"{TOOLS}/{tool}")
    shutil.copy2(os.environ["MORK_BIN"], BIN)
    write(f"{ROOT}/gh.token", f"{TOKEN}\n")
    github = FakeGitHub(f"{ROOT}/github")

    # Mork's own repo, with deterministic commits for the compatible and incompatible reload builds.
    write(f"{ROOT}/mork-repo/README.md", "A disposable repository.\n")
    git("init", "-q", "-b", "master", "--object-format=sha1", at="mork-repo")
    git("add", "-A", at="mork-repo")
    git("commit", "-qm", "Start", at="mork-repo")
    install_build(os.environ["OTHER_MORK_BIN"], OTHER, "The other build")
    install_build(os.environ["INCOMPAT_MORK_BIN"], INCOMPAT, "An incompatible protocol build")

    # Main GitHub-backed repository `demo-repo`.
    demo_bare = make_bare("demo-repo")
    write(f"{ROOT}/repo/README.md", "A disposable PR repository.\n")
    write(f"{ROOT}/repo/.gitignore", "node_modules/\n")
    os.makedirs(f"{ROOT}/repo/tools")
    for name, does in COMMANDS.items():
        write(f"{ROOT}/repo/tools/{name}.sh", COMMAND % {"planted": PLANTED, "name": name, "does": does})
    git("init", "-q", "-b", "master", "--object-format=sha1")
    git("remote", "add", "origin", demo_bare)
    git("add", "-A")
    git("commit", "-qm", "Start")
    git("push", "-q", "origin", "master")
    # Non-base destination branch `release` with its own distinct tip.
    release_tip = commit_push("release", "Start release branch", base="master", **{"release.txt": "r1\n"})
    # Fork PR #98 in demo-repo (must be excluded automatically and on manual `review`).
    fork_head = commit_push("fork-branch", "Fork change", base="master", **{"fork.txt": "fork\n"})
    github.open_pr("demo-repo", "fork-branch", "master", fork_head, "Fork PR", fork=True, number=98)

    # Secondary repos for `copy` and unfit-`checks` refusal/skip checks.
    for name in ("copied", "unfit"):
        bare = make_bare(f"{name}-repo")
        write(f"{ROOT}/{name}/README.md", f"{name}\n")
        git("init", "-q", "-b", "master", "--object-format=sha1", at=name)
        git("remote", "add", "origin", bare, at=name)
        git("add", "-A", at=name)
        git("commit", "-qm", "Start", at=name)
        git("push", "-q", "origin", "master", at=name)
        git("checkout", "-q", "-b", "pr-branch", at=name)
        write(f"{ROOT}/{name}/a.txt", "a\n")
        git("add", "-A", at=name)
        git("commit", "-qm", "PR change", at=name)
        head = git("rev-parse", "HEAD", at=name)
        git("push", "-q", "origin", "pr-branch", at=name)
        github.open_pr(f"{name}-repo", "pr-branch", "master", head, f"Open {name} PR", number=99)

    board(f"{ROOT}/mork-board", "mork", ["Not started."])
    board(f"{ROOT}/board", "demo", ["Not started."])
    gh_forge = lambda repo, extra="": (
        f'forge = {{ kind = "github", owner = "{OWNER}", repo = "{repo}", token = "{ROOT}/gh.token"{extra} }}'
    )
    write(f"{ROOT}/mork.toml", f"""[mork]
project = "mork"
poll_seconds = 1
update_check_url = ""
[git]
author = "Demo <demo@example.invalid>"
[pools.main]
cli = "claude"
monthly = 200
{SEATS}[seats.review-foreman]
wall = "none"
[seats.reviewer]
wall = "none"
[projects.mork]
repo = "{ROOT}/mork-repo"
test = "true"
board = {{ kind = "markdown", path = "{ROOT}/mork-board" }}
container = {{ image = "{IMAGE}" }}
[projects.demo]
repo = "{ROOT}/repo"
install = "sh tools/install.sh"
checks = '{CHECKS}'
test = "{SUITE}"
{gh_forge("demo-repo", f', approver = "{APPROVER}", review_tag = "[review]", merge = "approval"')}
board = {{ kind = "markdown", path = "{ROOT}/board" }}
container = {{ image = "{IMAGE}" }}
[projects.copied]
repo = "{ROOT}/copied"
test = "true"
copy = ["settings.local"]
{gh_forge("copied-repo")}
board = {{ kind = "markdown", path = "{ROOT}/board" }}
container = {{ image = "{IMAGE}" }}
[projects.unfit]
repo = "{ROOT}/unfit"
checks = "sh {ROOT}/unfit/check.sh"
test = "true"
{gh_forge("unfit-repo")}
board = {{ kind = "markdown", path = "{ROOT}/board" }}
container = {{ image = "{IMAGE}" }}
""")
    sign_in("demo-access-1")
    return release_tip


def refusals():
    scene("1. Refusals, exclusions and automatic skip on ineligible container projects")
    wait("initial open PR polls", lambda: len([p for p in github.requests if p == ("GET", f"/repos/{OWNER}/demo-repo/pulls")]) >= 2)
    time.sleep(1.5)
    made = lambda: rows("select kind, id from entities where kind in ('card', 'agent', 'container')")
    check("automatic PR review skips fork PRs, `copy` projects and unfit `checks` projects", not made(), made())

    ok, said = ctl("review", "copied", "99", "--difficulty", "2.0")
    check("manual `review` refused on project with `copy` files", not ok and "`copy`" in said and not made(), said)
    ok, said = ctl("review", "unfit", "99", "--difficulty", "2.0")
    check("manual `review` refused when no container can run `checks`", not ok and "container" in said and not made(), said)
    ok, said = ctl("review", "demo", "98", "--difficulty", "2.0")
    check("manual `review` refused for a GitHub fork PR", not ok and "fork" in said and not made(), said)
    ok, said = ctl("lookback", "demo")
    check("`lookback` stays refused in a container project with updated wording",
          not ok and "branch or PR reviews" in said and not made(), said)
    ok, said = ctl("start", "demo-1", "--mode", "full", "--difficulty", "2.0")
    check("full card `start` stays refused on a hosted forge container project", not ok and not made(), said)
    ok, said = ctl("start", "mork-1", "--mode", "full", "--difficulty", "2.0")
    check("full card `start` stays refused on Mork's own project", not ok and not made(), said)


def automatic_pr_and_park():
    scene("2. Automatic base PR review: isolation, parallelism, findings posted, seat containers stop")
    head = commit_push("feat-pr1", "PR 1 initial", base="master",
                       **{"one.txt": "bad\n", "two.txt": "bad\n", "fail-suite.txt": "yes\n"})
    base = commit_push("master", "Advance master", **{"base.txt": "moved\n"})
    n = github.open_pr("demo-repo", "feat-pr1", "master", head, "Add one and two", number=1)
    assert n == 1

    at, box = candidate(PR1)
    under_way(PR1, "install", at)
    vkey = verify_key(PR1)
    seen = {ref: there("rev-parse", ref, seat=vkey) for ref in ("HEAD^1", "HEAD^2", "origin/master")}
    check("verification container has merged candidate with moved base and `origin/master`",
          there("rev-parse", "HEAD", seat=vkey) == at and {seen["HEAD^1"], seen["HEAD^2"]} == {head, base}
          and seen["origin/master"] == base, seen)
    check("verification container has no agent record and no login",
          all(a["key"] != vkey for a in entities("agent")) and inside(vkey, "ls", "/run/mork/login")[0] != 0)
    asked = run_inside(vkey, "mork", "ctl", "status")
    check("`mork ctl` from inside verification container is refused",
          asked.returncode != 0 and "no longer in use" in asked.stdout + asked.stderr, asked.stderr.strip())
    mounts = [m["Source"] for m in common.inspect(box["id"])["Mounts"]]
    check("no host checkout or clone is mounted in verification container",
          not [m for m in mounts if m.startswith((f"{ROOT}/repo", f"{HOME}/clones", f"{HOME}/trains", MIRROR))], mounts)

    let(PR1, "install")
    under_way(PR1, "checks", at)
    check("no review round asked before checks pass", not rounds(PR1) and not turns(FOREMAN1))
    let(PR1, "checks")
    under_way(PR1, "test", at)
    round_asked(PR1, 1)
    check("suite and review round run in parallel in separate containers",
          there("rev-parse", "HEAD", seat=FOREMAN1) == at and container(FOREMAN1)["id"] != box["id"])

    let(PR1, "test")
    wait("failed suite result", lambda: results("suite.result"))
    check("failed suite recorded and verification container removed while round 1 stays open",
          results("suite.result")[-1]["passed"] is False and gone(box) and not rounds(PR1)[0].get("verdict"))

    ends(FOREMAN1, "spawn", "working", [
        f"mork ctl spawn {PR1} reviewer 'Check one.txt.' --topic correctness --difficulty correctness=2.0",
        f"mork ctl spawn {PR1} reviewer 'Check two.txt.' --topic design --difficulty design=2.0",
    ])
    wait("both reviewers' first turns", lambda: turns(REV1) and turns(REV2))
    idle(REV1)
    idle(REV2)

    f1 = finding("one", "one.txt", "one.txt has wrong content", "Run the saved index.sh script.",
                 index_sh=SCRIPT, wanted="fixed\n")
    f2 = finding("two", "two.txt", "two.txt has wrong content", "Reading two.txt settles it: expected ok.")
    ask_reviewer(PR1, REV1, "find-1", "review-fail", f1)
    ask_reviewer(PR1, REV2, "find-2", "review-fail", f2)
    wrote1 = holds(REV1, "new/one")
    ruled(PR1, "fail-r1", "review-fail", accepted=["1", "2"])

    pr1 = github.pr_data("demo-repo", 1)
    check("both inline findings posted cleanly without tag prefix and failed suite commented",
          len(pr1["review_comments"]) == 2
          and all(not c["body"].startswith(("[reviewer-", "#")) for c in pr1["review_comments"])
          and any("one.txt has wrong content" in c["body"] for c in pr1["review_comments"])
          and any("two.txt has wrong content" in c["body"] for c in pr1["review_comments"])
          and any("suite" in c["body"].lower() or "test" in c["body"].lower() for c in pr1["issue_comments"]),
          (pr1["review_comments"], pr1["issue_comments"]))

    parked1 = parked([FOREMAN1, REV1, REV2])
    check("completed PR review stops all 3 seat containers in Docker with no login and no Mini-Mork",
          all(not p["running"] and not p["login"] for p in parked1.values())
          and not processes("mini") and len(results("container.parked")) == 3, parked1)
    check("finding folders stay on the host while findings are open",
          os.path.isdir(f"{HOME}/findings/{PR1}") and bool(os.listdir(f"{HOME}/findings/{PR1}")))
    return parked1, pr1, wrote1


def threads_selective_restart_and_retry(parked1, pr1, wrote1):
    scene("3. New commit on PR 1: colleague thread replies, retry after fault, selective restart, clean pass")
    c1 = next(c for c in pr1["review_comments"] if "one.txt" in c["body"])
    c2 = next(c for c in pr1["review_comments"] if "two.txt" in c["body"])
    github.add_reply("demo-repo", 1, c1["id"], "Fixed one.txt in the next commit.")
    github.add_reply("demo-repo", 1, c2["id"], "two.txt content is intentional by spec.")

    head2 = commit_push("feat-pr1", "Fix one.txt and suite", delete=("fail-suite.txt",), **{"one.txt": "fixed\n"})
    github.update_head("demo-repo", 1, head2)

    at, box1 = candidate(PR1)
    let(PR1, "install")
    under_way(PR1, "checks", at)
    inside(verify_key(PR1), "sh", "-c", f"echo dirty >> {CLONE}/README.md")
    let(PR1, "checks")
    words = wait("red ask for dirty tracked file", stuck, losing=True)[0]
    check("tracked file mutation in verification container holds behind red ask and discards container",
          "discarded" in words and "its verification container" in words and gone(box1), words)

    ok, said = ctl("resume", PR1)
    wait("red ask closed after resume", lambda: not stuck(), losing=True)
    again, box2 = candidate(PR1)
    check("`resume` creates a new verification container at the same commit",
          ok and again == at and box2["name"] != box1["name"], said)
    let(PR1, "install", "checks", "test")
    round_asked(PR1, 2)
    check("foreman restarted in the exact same Docker container and read colleague thread replies",
          container(FOREMAN1)["id"] == parked1[FOREMAN1]["id"]
          and any("Fixed one.txt in the next commit." in p and "two.txt content is intentional by spec." in p
                  for p in prompts(FOREMAN1, 0)))

    # While only foreman and reviewer-1 work, reviewer-2 must stay stopped with no Mini-Mork.
    rev2_info = common.inspect(parked1[REV2]["id"])
    check("untouched reviewer-2 stays stopped in Docker with no Mini-Mork while round 2 runs",
          container(REV2)["phase"] == "stopped" and not rev2_info["State"]["Running"]
          and f"{HOME}/containers/{parked1[REV2]['name']}" not in processes("mini"))

    ask_reviewer(PR1, REV1, "verify-1", "review-pass",
                 [f"sh {FOUND}/existing/1/index.sh", f"mork ctl resolve {PR1} 1"])
    t1_resolved = within(
        "thread #1 resolved on GitHub",
        lambda: next(t for t in github.pr_data("demo-repo", 1)["threads"].values() if t["root_id"] == c1["id"])["isResolved"],
    )
    check("reviewer-1 restarted in its exact same container, ran its kept script and resolved thread #1",
          container(REV1)["id"] == parked1[REV1]["id"] and holds(REV1, "existing/1") == wrote1 and t1_resolved)
    check("reviewer-2 still stayed stopped while reviewer-1 verified finding #1",
          not common.inspect(parked1[REV2]["id"])["State"]["Running"])

    ask_reviewer(PR1, REV2, "drop-2", "review-pass",
                 [f"mork ctl resolve {PR1} 2 --dropped 'Agreed, intentional by spec.'"])
    t2_resolved = within(
        "thread #2 resolved on GitHub",
        lambda: next(t for t in github.pr_data("demo-repo", 1)["threads"].values() if t["root_id"] == c2["id"])["isResolved"],
    )
    check("reviewer-2 restarted in its exact same container and dropped finding #2 with reply",
          container(REV2)["id"] == parked1[REV2]["id"] and t2_resolved)

    wait("verification container gone", lambda: gone(box2))
    ruled(PR1, "pass-r2", "review-pass")
    pr1_after = github.pr_data("demo-repo", 1)
    check("clean round posts `No findings.`",
          any(c["body"].strip() == "No findings." for c in pr1_after["issue_comments"]), pr1_after["issue_comments"])
    parked2 = parked([FOREMAN1, REV1, REV2])
    check("all 3 seat containers stop again keeping their same Docker container IDs",
          {s: p["id"] for s, p in parked2.items()} == {s: p["id"] for s, p in parked1.items()}
          and all(not p["running"] for p in parked2.values()) and not processes("mini"), parked2)
    return parked2


def compatible_reload_and_external_rm(parked2):
    scene("4. Compatible reload preserves stopped containers; externally removed one recreates cleanly")
    reload(OTHER)
    after = parked([FOREMAN1, REV1, REV2])
    check("compatible reload preserves all 3 stopped containers with identical IDs and no Mini-Mork",
          {s: p["id"] for s, p in after.items()} == {s: p["id"] for s, p in parked2.items()}
          and not processes("mini"), after)

    docker("rm", "-f", parked2[REV1]["id"])
    head3 = commit_push("feat-pr1", "Introduce three.txt", **{"three.txt": "bad3\n"})
    github.update_head("demo-repo", 1, head3)
    at, box = candidate(PR1)
    let(PR1, "install", "checks", "test")
    round_asked(PR1, 3)
    check("foreman still kept its container after compatible reload",
          container(FOREMAN1)["id"] == parked2[FOREMAN1]["id"])

    f3 = finding("three", "three.txt", "three.txt has wrong word", "Run the saved index.sh script.",
                 index_sh=SCRIPT3)
    ask_reviewer(PR1, REV1, "find-3", "review-fail", f3)
    rev1_new = container(REV1)
    check("externally removed stopped container recreated cleanly with fresh session and no red ask",
          rev1_new["id"] != parked2[REV1]["id"] and not log(REV1, "launch")[0]["resumed"] and not stuck(),
          (rev1_new["id"], parked2[REV1]["id"]))
    nums = [e["n"] for e in card(PR1)["review"]["registry"]["entries"]]
    check("new finding continues numbering at #3 while reviewer-2 stays stopped in its original container",
          nums == [1, 2, 3] and not common.inspect(parked2[REV2]["id"])["State"]["Running"], nums)
    wrote3 = holds(REV1, "new/three")
    wait("run 3 verify container gone", lambda: gone(box))
    ruled(PR1, "fail-r3", "review-fail", accepted=["3"])
    parked3 = parked([FOREMAN1, REV1, REV2])
    return parked3, wrote3


def tagged_pr_and_upgrade_exception(release_tip, parked3, wrote3):
    scene("5. Tagged non-base PR (`origin/release`) and incompatible-protocol upgrade exception")
    head_rel = commit_push("feat-rel", "Release PR change", base="release", **{"rel_change.txt": "ok\n"})
    n = github.open_pr("demo-repo", "feat-rel", "release", head_rel, "[review] Release fix", number=2)
    assert n == 2

    at, box = candidate(PR2)
    under_way(PR2, "install", at)
    check("non-base PR verification container sets `origin/release` to release tip",
          there("rev-parse", "origin/release", seat=verify_key(PR2)) == release_tip)
    let(PR2, "install", "checks", "test")
    round_asked(PR2, 1)
    check("non-base PR foreman clone sets `origin/release` to release tip",
          there("rev-parse", "origin/release", seat=FOREMAN2) == release_tip)

    ok_pin, said_pin = ctl("pin", INCOMPAT)
    ok_rel, said_rel = ctl("reload", "--target", INCOMPAT)
    check("incompatible `pin` and `reload` are refused while a PR review is live",
          not ok_pin and not ok_rel and "protocol" in said_pin and "protocol" in said_rel, (said_pin, said_rel))

    wait("PR 2 verify container gone", lambda: gone(box))
    ruled(PR2, "pass-pr2", "review-pass")
    parked_all = parked([FOREMAN1, REV1, REV2, FOREMAN2])
    old_boxes = [container(s) for s in (FOREMAN1, REV1, REV2, FOREMAN2)]
    check("all 4 containers across PR 1 and PR 2 are now stopped with protocol 5",
          all(not p["running"] and p["protocol"] == 5 for p in parked_all.values()), parked_all)

    reload(INCOMPAT)
    check("incompatible reload succeeds once only stopped completed-PR containers remain, and discards all 4 on startup",
          within("incompatible containers discarded", lambda: not entities("container"), patience=30)
          and all(gone(b) for b in old_boxes))

    # Next commit on PR 1 recreates containers on protocol 6 with fresh sessions, preserving finding #3 and its script.
    head4 = commit_push("feat-pr1", "Fix three.txt", **{"three.txt": "fixed3\n"})
    github.update_head("demo-repo", 1, head4)
    at4, box4 = candidate(PR1)
    let(PR1, "install", "checks", "test")
    round_asked(PR1, 4)
    check("after upgrade discard, foreman recreated on protocol 6 with fresh session and finding #3",
          container(FOREMAN1)["protocol"] == 6 and not log(FOREMAN1, "launch")[0]["resumed"]
          and numbers(FOREMAN1) == ["3"], (container(FOREMAN1)["protocol"], numbers(FOREMAN1)))
    ask_reviewer(PR1, REV1, "verify-3", "review-pass",
                 [f"sh {FOUND}/existing/3/index.sh", f"mork ctl resolve {PR1} 3"])
    check("reviewer-1 recreated on protocol 6 with fresh session, ran finding #3's script and resolved it",
          container(REV1)["protocol"] == 6 and not log(REV1, "launch")[0]["resumed"]
          and holds(REV1, "existing/3") == wrote3, container(REV1)["protocol"])
    wait("run 4 verify container gone", lambda: gone(box4))
    ruled(PR1, "pass-r4", "review-pass")
    parked4 = parked([FOREMAN1, REV1])
    check("new protocol-6 seat containers stop cleanly once PR 1 run 4 completes",
          all(not p["running"] and p["protocol"] == 6 for p in parked4.values()), parked4)
    return [container(FOREMAN1), container(REV1)]


def merge_and_closure(pr1_boxes):
    scene("6. Manual `review.merge` (approval merge) and external PR closure remove stopped containers")
    head3 = commit_push("feat-merge", "Approval merge change", base="release", **{"merge_ok.txt": "yes\n"})
    n = github.open_pr("demo-repo", "feat-merge", "release", head3, "Untagged release PR", number=3)
    assert n == 3
    time.sleep(2.0)
    check("untagged non-base PR does not start automatically", not has_card(PR3))

    ok, said = ctl("review.merge", "demo", "3", "--difficulty", "2.0")
    check("manual `review.merge` starts on a container project", ok and has_card(PR3), said)
    at3, box3 = candidate(PR3)
    let(PR3, "install", "checks", "test")
    round_asked(PR3, 1)
    wait("PR 3 verify container gone", lambda: gone(box3))
    ruled(PR3, "pass-pr3", "review-pass")
    parked3 = parked([FOREMAN3])
    pr3_box = container(FOREMAN3)
    check("completed `review.merge` stops its container while waiting for approval",
          not parked3[FOREMAN3]["running"], parked3)

    github.approve("demo-repo", 3, head3)
    check("operator approval merges PR 3 and removes its stopped container",
          within("PR 3 merged and container removed",
                 lambda: github.pr_data("demo-repo", 3)["merged"] and card(PR3)["review"].get("pr_closed")
                 and not any(c["card"] == PR3 for c in entities("container")), patience=30)
          and gone(pr3_box))

    # Close PR 1 as declined and PR 2 as externally merged -> watch::left + ReadPr removes PR 1's stopped containers.
    github.close_pr("demo-repo", 1, merged=False)
    github.close_pr("demo-repo", 2, merged=True)
    check("declining PR 1 removes its stopped seat containers, networks and folders",
          within("PR 1 containers removed on decline",
                 lambda: card(PR1)["review"].get("pr_closed") and not entities("container"), patience=30)
          and all(gone(b) for b in pr1_boxes))


def host_isolation():
    scene("7. Host ran nothing of the project's scripts and no container leftovers remain")
    elsewhere = {what for what, j in work() if not j["spec"].get("container")}
    check(f"of all {len(work())} jobs, the host ran Git candidate jobs alone", elsewhere == {"candidate"}, elsewhere)
    left = lambda: (entities("container"), list(processes("mini")), os.listdir(f"{HOME}/containers"),
                    [n for d in ("clones", "trains") if os.path.isdir(f"{HOME}/{d}") for n in os.listdir(f"{HOME}/{d}")])
    check("no project script ran on the host and no containers, Mini-Morks or clones remain",
          within("all clones and containers gone", lambda: not any(left()), patience=20)
          and not os.path.exists(MARK), left())


def run():
    release_tip = prepare()
    start()
    refusals()
    parked1, pr1, wrote1 = automatic_pr_and_park()
    parked2 = threads_selective_restart_and_retry(parked1, pr1, wrote1)
    parked3, wrote3 = compatible_reload_and_external_rm(parked2)
    pr1_boxes = tagged_pr_and_upgrade_exception(release_tip, parked3, wrote3)
    merge_and_closure(pr1_boxes)
    host_isolation()


if __name__ == "__main__":
    try:
        play(run)
    finally:
        if github is not None:
            github.server.shutdown()
