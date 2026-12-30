"""The simulated forges of docs/container-agents-demo.sh: GitHub for the PR review's scenario, and both
GitHub and Bitbucket for the hosted full cards'. Each answers on the host's loopback what Mork asks a forge, and its
branches are local bare Git repositories. No real forge is contacted.
"""

import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import shutil
import subprocess
import threading
import time
from urllib.parse import parse_qs, urlparse

import common
from common import ROOT

TOKEN = "ghp_demo_container_pr_token"
BOT = "review-bot"
APPROVER = "approver"
OWNER = "demo-org"
# Bitbucket's two: the review bot's, and the operator's own, which opens and merges PRs.
BITBUCKET_TOKEN, MERGE_TOKEN = "bb_demo_container_bot_token", "bb_demo_container_operator_token"

# Each update of a branch is written down. While `hold` is there the push waits, its commit taken, until it is ended. By
# the shell alone: Mork's own work on the host finds few programs here, and `sleep` isn't one.
RECEIVED = """#!/bin/sh
while read -r old new ref; do echo "$new ${ref#refs/heads/}" >> received; done
if test -p hold; then : > reached; read -r end < hold; fi
"""


def bare(git_root, repo_name):
    return f"{git_root}/{OWNER}/{repo_name}.git"


def branch_head(git_root, repo_name, branch):
    asked = ["git", "-C", bare(git_root, repo_name), "rev-parse", f"refs/heads/{branch}"]
    return subprocess.check_output(asked, env=common.environment(), text=True).strip()


def merge_branch(git_root, repo_name, branch, dest):
    """Merges a PR's branch as a forge does, and gives the merge commit."""
    tmp = f"{ROOT}/merge-tmp-{repo_name}-{int(time.time() * 1000)}"
    try:
        env = common.environment() | {
            "GIT_AUTHOR_DATE": "2026-01-01T00:00:00Z",
            "GIT_COMMITTER_DATE": "2026-01-01T00:00:00Z",
        }
        who = ["-c", "user.name=Demo", "-c", "user.email=demo@example.invalid"]
        subprocess.run(["git", *who, "clone", "-q", bare(git_root, repo_name), tmp], env=env, check=True,
                       capture_output=True)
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


class Hold:
    """Has one PR opening wait where its server stops it, until the scenario, having killed Mork, lets it go."""

    def __init__(self):
        self.armed, self.reached, self.over = False, threading.Event(), threading.Event()

    def arm(self):
        self.armed = True

    def stops(self):
        """Whether this request was held: whoever sent it is gone by now, and gets no answer."""
        if not self.armed:
            return False
        self.armed = False
        self.reached.set()
        self.over.wait(common.PATIENCE)
        return True


class FakeGitHub:
    """In-process GitHub REST + GraphQL stand-in backed by local bare Git repositories."""

    def __init__(self, git_root, live=False):
        self.git_root, self.live = git_root, live
        self.opening = Hold()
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

    def _open_pr_locked(self, repo_name, branch, dest, head, title, author="colleague", fork=False, body="", number=None):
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

    def open_pr(self, repo_name, branch, dest, head, title, author="colleague", fork=False, body="", number=None):
        with self.lock:
            return self._open_pr_locked(repo_name, branch, dest, head, title, author, fork, body, number)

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
            self._follow(repo_name, p)
            p["state"] = "closed"
            p["merged"] = merged
            if merged:
                p["merged_at"] = "2026-01-01T00:10:00Z"
                p["merge_commit_sha"] = merge_sha or p["head"]

    def pr_data(self, repo_name, n):
        with self.lock:
            return json.loads(json.dumps(self.repos[repo_name]["prs"][n]))

    def _pr_json(self, repo_name, p):
        self._follow(repo_name, p)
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

    def _branch_sha(self, repo_name, branch):
        return branch_head(self.git_root, repo_name, branch)

    def _follow(self, repo_name, p):
        """Reads an open PR's head from its branch, where the scenario has pushes alone move it."""
        if self.live and p["state"] == "open":
            p["head"] = self._branch_sha(repo_name, p["branch"])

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
                # Said, or a client may take the connection for its next request just as it closes.
                self.send_header("Connection", "close")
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

            def do_PATCH(self):
                if not self._auth():
                    return
                parsed = urlparse(self.path)
                parts = [x for x in parsed.path.split("/") if x]
                body = self._body()
                with gh.lock:
                    gh.requests.append(("PATCH", parsed.path))
                    if len(parts) == 5 and parts[0] == "repos" and parts[1] == OWNER and parts[3] == "pulls" and parts[4].isdigit():
                        repo_name, n = parts[2], int(parts[4])
                        p = gh.repos.get(repo_name, {}).get("prs", {}).get(n)
                        if p is None:
                            return self._send(404, {"message": "Not Found"})
                        if "title" in body:
                            p["title"] = body["title"]
                        if "body" in body:
                            p["body"] = body["body"]
                        return self._send(200, gh._pr_json(repo_name, p))
                self._send(404, {"message": f"Unhandled PATCH {parsed.path}"})

            def do_POST(self):
                if not self._auth():
                    return
                parsed = urlparse(self.path)
                parts = [x for x in parsed.path.split("/") if x]
                body = self._body()
                if parts[3:] == ["pulls"] and gh.opening.stops():
                    with gh.lock:
                        return gh.requests.append(("LOST", parsed.path))
                with gh.lock:
                    gh.requests.append(("POST", parsed.path))
                    if parts == ["graphql"]:
                        return self._graphql(body)
                    if len(parts) == 4 and parts[0] == "repos" and parts[1] == OWNER and parts[3] == "pulls":
                        repo_name = parts[2]
                        if repo_name not in gh.repos:
                            return self._send(404, {"message": "Not Found"})
                        head_sha = gh._branch_sha(repo_name, body["head"])
                        n = gh._open_pr_locked(
                            repo_name, body["head"], body["base"], head_sha, body["title"],
                            author=BOT, body=body.get("body", ""),
                        )
                        return self._send(201, gh._pr_json(repo_name, gh.repos[repo_name]["prs"][n]))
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
                    sha = merge_branch(gh.git_root, repo_name, branch, dest)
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


class FakeBitbucket:
    """In-process stand-in for Bitbucket's REST API: what Mork asks of it for a full card's PR and its review. A PR's
    head is what its branch is at, and commits have the short names that Bitbucket gives."""

    def __init__(self, git_root):
        self.git_root = git_root
        self.lock = threading.RLock()
        self.repos, self.requests, self.ticks, self.next_comment = {}, [], 0, 1
        self.opening = Hold()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), self._handler())
        self.api_url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def _now(self):
        self.ticks += 1
        return f"2026-01-01T{self.ticks // 3600:02d}:{self.ticks // 60 % 60:02d}:{self.ticks % 60:02d}.000000+00:00"

    def _follow(self, repo_name, p):
        """Reads an open PR's head from its branch, and adds an update to its activity when that moved."""
        if p["state"] != "OPEN":
            return
        head = branch_head(self.git_root, repo_name, p["branch"])
        if head != p["head"]:
            p["head"] = head
            p["activity"].insert(0, {"update": {"date": self._now(), "source": {"commit": {"hash": head[:12]}}}})

    def approve(self, repo_name, n):
        """The operator's approval, of the head the PR has now."""
        with self.lock:
            p = self.repos[repo_name][n]
            self._follow(repo_name, p)
            p["approved"] = True
            p["activity"].insert(0, {"approval": {"date": self._now(), "user": account(APPROVER)}})

    def prs(self, repo_name):
        with self.lock:
            for p in self.repos[repo_name].values():
                self._follow(repo_name, p)
            return json.loads(json.dumps(list(self.repos[repo_name].values())))

    def _json(self, repo_name, p):
        self._follow(repo_name, p)
        merged = {"merge_commit": {"hash": p["merge"][:12]}} if p["merge"] else {}
        return merged | {
            "id": p["id"], "state": p["state"], "title": p["title"], "description": p["description"],
            "author": account(APPROVER), "reviewers": [], "created_on": p["created"], "updated_on": p["created"],
            "source": {"branch": {"name": p["branch"]}, "commit": {"hash": p["head"][:12]}},
            "destination": {"branch": {"name": p["dest"]}},
            "participants": [{"user": account(APPROVER), "approved": p["approved"]}],
            "links": {"html": {"href": f"https://bitbucket.invalid/{OWNER}/{repo_name}/pull-requests/{p['id']}"}},
        }

    def _open(self, repo_name, body):
        n = len(self.repos[repo_name]) + 1
        p = self.repos[repo_name][n] = {
            "id": n, "state": "OPEN", "title": body["title"], "description": body["description"], "merge": None,
            "branch": body["source"]["branch"]["name"], "dest": body["destination"]["branch"]["name"], "head": "",
            "approved": False, "created": self._now(), "activity": [], "comments": [],
        }
        return self._json(repo_name, p)

    def _merge(self, repo_name, p):
        self._follow(repo_name, p)
        p["merge"] = merge_branch(self.git_root, repo_name, p["branch"], p["dest"])
        p["state"] = "MERGED"
        # Mork opens its PRs so that their branch goes with the merge.
        subprocess.run(["git", "-C", bare(self.git_root, repo_name), "update-ref", "-d", f"refs/heads/{p['branch']}"],
                       env=common.environment(), check=True)
        return self._json(repo_name, p)

    def _comment(self, p, body):
        c = {"id": self.next_comment, "content": body["content"], "created_on": self._now(), "user": account(BOT),
             **{k: body[k] for k in ("inline", "parent") if k in body}}
        self.next_comment += 1
        p["comments"].append(c)
        return c

    def _get(self, repo_name, rest, query):
        prs = self.repos[repo_name]
        if rest == ["pullrequests"]:
            wanted = query.get("q", [None])[0]
            rows = [self._json(repo_name, p) for p in reversed(prs.values()) if p["state"] in query["state"]
                    and wanted in (None, f'source.branch.name="{p["branch"]}"')]
            return {"values": rows}
        if rest[0] == "commit":
            full = subprocess.check_output(["git", "-C", bare(self.git_root, repo_name), "rev-parse", rest[1]],
                                           env=common.environment(), text=True)
            return {"hash": full.strip()}
        p = prs[int(rest[1])]
        if rest[2:] == []:
            return self._json(repo_name, p)
        if rest[2:] == ["activity"]:
            self._follow(repo_name, p)
            return {"values": p["activity"]}
        if rest[2:] == ["comments"]:
            return {"values": p["comments"]}
        return next(c for c in p["comments"] if rest[2] == "comments" and c["id"] == int(rest[3]))

    def _write(self, method, repo_name, rest, body):
        if (method, rest) == ("POST", ["pullrequests"]):
            return self._open(repo_name, body)
        p = self.repos[repo_name][int(rest[1])]
        if method == "PUT" and rest[2:] == []:
            p.update(title=body["title"], description=body["description"])
            return self._json(repo_name, p)
        if method == "POST" and rest[2:] == ["comments"]:
            return self._comment(p, body)
        if method == "POST" and rest[2:] == ["merge"] and p["state"] == "OPEN":
            return self._merge(repo_name, p)
        raise LookupError(f"{method} {rest}")

    def _handler(self):
        bb = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, fmt, *args):
                pass

            def _answer(self, status, body):
                raw = json.dumps(body).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(raw)

            def _refuse(self, status, words):
                self._answer(status, {"error": {"message": words}})

            def _serve(self, method):
                url = urlparse(self.path)
                n = int(self.headers.get("Content-Length") or "0")
                body = json.loads(self.rfile.read(n)) if n else {}
                who = {basic(BOT, BITBUCKET_TOKEN): BOT, basic(APPROVER, MERGE_TOKEN): APPROVER}
                me = who.get(self.headers.get("Authorization"))
                if me is None:
                    return self._refuse(401, "Bad credentials")
                parts = [x for x in url.path.split("/") if x]
                if parts == ["2.0", "user"]:
                    return self._answer(200, account(me))
                repo_name, rest = parts[3], parts[4:]
                if method != "GET" and "comments" not in rest and me != APPROVER:
                    return self._refuse(403, "Only the operator's token opens, changes and merges PRs here")
                with bb.lock:
                    bb.requests.append((method, "/".join([repo_name, *rest])))
                    try:
                        said = (bb._get(repo_name, rest, parse_qs(url.query)) if method == "GET"
                                else bb._write(method, repo_name, rest, body))
                    except (LookupError, StopIteration, ValueError, subprocess.CalledProcessError) as e:
                        return self._refuse(404, f"{method} {self.path}: {e!r}")
                if (method, rest) == ("POST", ["pullrequests"]) and bb.opening.stops():
                    return None
                return self._answer(200, said)

            def do_GET(self):
                self._serve("GET")

            def do_POST(self):
                self._serve("POST")

            def do_PUT(self):
                self._serve("PUT")

        return Handler


def account(name):
    return {"nickname": name, "display_name": name, "uuid": f"{{{name}}}", "account_id": f"demo:{name}"}


def basic(user, token):
    return "Basic " + base64.b64encode(f"{user}:{token}".encode()).decode()
