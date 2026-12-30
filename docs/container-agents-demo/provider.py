"""A stand-in for both providers in the container demo with the real CLIs: made-up accounts, and a model that does what
`@demo` lines say.

It is a proxy that forwards nothing: it answers for the providers' names itself, with a certificate of its own. It
listens on one port for containers and one for the host, so that each request shows where it came from.

usage: provider.py <folder>, to make its certificates there beforehand; the authority to trust is `trust/ca.pem`.
"""

import base64
import gzip
import hashlib
import json
import os
import re
import socket
import ssl
import struct
import subprocess
import sys
import threading
import time
import urllib.parse

NAMES = ["anthropic.com", "claude.com", "claude.ai", "openai.com", "chatgpt.com"]
CLAIMS = "https://api.openai.com/auth"
LINE = re.compile(r"^[ \t]*@demo (\S+) (\S+) (\{.*\})[ \t]*$", re.M)
SEAT = re.compile(r"You are `[^`/]+/([^`/]+)`, the ")
WAITS = "&& echo GO-ON || echo not yet"
# What each model call says it used, told apart by CLI.
USED = {"claude": (11, 7), "codex": (13, 5)}


def openssl(*words):
    subprocess.run(["openssl", *words], check=True, capture_output=True)


def certificates(folder, hosts=NAMES):
    """Makes an authority for this run in `folder`, and a certificate of its for the names of the providers' hosts."""
    os.makedirs(f"{folder}/trust")
    ca, own = f"{folder}/trust/ca.pem", f"{folder}/own"
    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=container demo",
            "-addext", "keyUsage=critical,keyCertSign", "-keyout", f"{folder}/ca.key", "-out", ca)
    names = ",".join(f"DNS:{n},DNS:*.{n}" for n in hosts)
    openssl("req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=provider", "-keyout", f"{own}.key",
            "-out", f"{own}.csr")
    with open(f"{own}.ext", "w") as f:
        f.write(f"subjectAltName={names}\nextendedKeyUsage=serverAuth\n")
    openssl("x509", "-req", "-in", f"{own}.csr", "-CA", ca, "-CAkey", f"{folder}/ca.key", "-CAcreateserial",
            "-days", "2", "-extfile", f"{own}.ext", "-out", f"{own}.pem")


def jwt(claims, mark):
    part = lambda value: base64.urlsafe_b64encode(json.dumps(value).encode()).decode().rstrip("=")
    return f"{part({'alg': 'none'})}.{part(claims)}.{mark}"


def mark(token):
    """What tells a token apart, without what it says."""
    return token.rsplit(".", 1)[-1]


class Account:
    """One made-up account. `used` is the share of its limit it says is used, from 0 to 1."""

    def __init__(self, cli, name, used):
        self.cli, self.name, self.used = cli, name, used
        digit = f"{int(hashlib.sha256(name.encode()).hexdigest(), 16) % 10**12:012d}"
        self.user, self.org = f"00000000-0000-4000-8000-{digit}", f"00000000-0000-4000-9000-{digit}"
        self.email = f"{name}@example.invalid"

    def claims(self):
        return {CLAIMS: {"chatgpt_account_id": self.org, "chatgpt_user_id": self.user, "chatgpt_plan_type": "pro"}}


class Brain:
    """The model: for each seat it does the steps it finds in the seat's messages, each once, by the CLI's own shell."""

    def __init__(self):
        self.threads = {}
        self.taken = {}  # The thread that does each step: another takes over one that its thread didn't finish.
        self.results, self.done = {}, []
        self.given = {}  # How often a step's line was in one request, at most.

    def think(self, thread, texts, output, token):
        """The next thing the model does: ("run", command) or ("end", last step). `show` puts the thread's access in a
        command, "now" its present one and otherwise the one before, and `then` goes on in that command."""
        t = self.threads.setdefault(thread, {"seat": None, "steps": [], "running": None, "last": {}, "tokens": []})
        if token not in t["tokens"]:
            t["tokens"].append(token)
        for text in texts:
            if t["seat"] is None and (found := SEAT.search(text)):
                t["seat"] = found[1]
        lines = [(m[2], m[3]) for text in texts for m in LINE.finditer(text) if m[1] == t["seat"]]
        for name, spec in lines:
            key = (t["seat"], name)
            self.given[key] = max(self.given.get(key, 0), sum(n == name for n, _ in lines))
            if key not in self.done and self.taken.get(key) != thread:
                self.taken[key] = thread
                t["steps"].append({"name": name, **json.loads(spec)})
        if t["running"] is not None:
            step, command = t["running"]
            # A turn that ended in the middle: the next one runs the command again.
            if output is None:
                return "run", command
            self.results.setdefault((t["seat"], step["name"]), []).append(output)
            if command.endswith(WAITS) and "GO-ON" not in output:
                return "run", command
            t["running"] = None
        while t["steps"]:
            step = t["steps"][0]
            if step.get("run"):
                return self.run(t, step, step["run"].pop(0))
            if show := step.pop("show", False):
                return self.run(t, step, f": {t['tokens'][-1 if show == 'now' else -2]}{step.get('then', '')}")
            if step.pop("until", False):
                return self.run(t, step, f"sleep 1; ls $HOME/go-{step['name']} 2> /dev/null {WAITS}")
            t["last"] = t["steps"].pop(0)
            self.done.append((t["seat"], t["last"]["name"]))
        return "end", t["last"]

    @staticmethod
    def named(texts):
        """The steps that a request's texts name, whoever they are for."""
        return [m[2] for text in texts for m in LINE.finditer(text)]

    @staticmethod
    def run(t, step, command):
        t["running"] = (step, command)
        return "run", command


def smallest(s):
    """The smallest value a reply's schema allows."""
    if "anyOf" in s:
        return None if any(x.get("type") == "null" for x in s["anyOf"]) else smallest(s["anyOf"][0])
    if "enum" in s:
        return s["enum"][0]
    kind = s["type"][0] if isinstance(s.get("type"), list) else s.get("type")
    if kind == "object":
        return {k: smallest(v) for k, v in s.get("properties", {}).items()}
    return {"array": [], "string": "", "integer": 0, "number": 0, "boolean": False}.get(kind)


def reply(schema, last, asked):
    said = smallest(schema)
    # Before the seat goes, Mork asks it for feedback, and takes "nothing" for none.
    if "Before you go: did you meet" in asked:
        said.update(feedback="nothing", mork_feedback="nothing")
    outcomes = schema["properties"]["outcome"]["enum"]
    said["outcome"] = last.get("outcome", "reported" if "reported" in outcomes else outcomes[0])
    message = last.get("message", "Nothing more to do.")
    said["hand"] |= {"color": "green", "headline": "A made-up turn", "message": message}
    return said


def words_of(content):
    """The text of a message, without what tools answered."""
    if isinstance(content, str):
        return [content]
    return [c["text"] for c in content or [] if c.get("type") in ("text", "input_text")]


class Provider:
    hosts = NAMES

    def __init__(self, folder, inside=0):
        self.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.tls.load_cert_chain(f"{folder}/own.pem", f"{folder}/own.key")
        self.tls.set_alpn_protocols(["http/1.1"])
        self.lock, self.log, self.brain = threading.Lock(), [], Brain()
        self.access, self.refresh = {}, {}  # The account of each token.
        self.refused = set()  # Access that is refused everywhere.
        self.shown = {}  # Access that is told to be another account's.
        self.renewals = {"claude": "ok", "codex": "ok"}  # Or "fail".
        self.ends_old = True  # Whether a renewal ends the account's earlier access at once.
        self.held = {k: threading.Event() for k in ("claude", "codex", "usage")}  # Clear, it delays the answer.
        for event in self.held.values():
            event.set()
        self.hushed = {}  # By step, what lets go of Codex's model calls in it: until then they get no answer.
        self.ports = {"inside": self.listen("inside", inside), "outside": self.listen("outside", 0)}

    # What the scenario does with it.

    def issue(self, account, minutes):
        """New access and a new refresh token for the account, and when the access ends, in milliseconds."""
        stamp, ends = time.time_ns(), time.time() + minutes * 60
        access = f"demo-access-{stamp}"
        if account.cli == "codex":
            access = jwt({"exp": int(ends), "iat": int(time.time()), **account.claims()}, access)
        renewer = f"demo-refresh-{stamp}"
        with self.lock:
            self.access[access], self.refresh[renewer] = account, account
        return access, renewer, int(ends * 1000)

    def seen(self, kind, since=0.0, **fields):
        """The requests of that kind since then whose fields are these."""
        with self.lock:
            return [r for r in self.log if r["kind"] == kind and r["at"] >= since
                    and all(r.get(k) == v for k, v in fields.items())]

    def note(self, kind, **fields):
        entry = {"kind": kind, "at": time.time(), **fields}
        with self.lock:
            self.log.append(entry)
        return entry

    # The wire.

    def listen(self, side, port):
        server = socket.create_server(("127.0.0.1", port), backlog=128)

        def accept():
            while True:
                threading.Thread(target=self.serve, args=(server.accept()[0], side), daemon=True).start()

        threading.Thread(target=accept, daemon=True).start()
        return server.getsockname()[1]

    @staticmethod
    def head(f):
        line = f.readline().decode("latin1")
        fields = {}
        while (more := f.readline().decode("latin1").strip()):
            name, value = more.split(":", 1)
            fields[name.lower()] = value.strip()
        return line.split(), fields

    def serve(self, c, side):
        try:
            with c:
                asked, _ = self.head(c.makefile("rb", 0))
                if not asked:
                    return
                host = asked[1].rsplit(":", 1)[0]
                if asked[0] != "CONNECT" or not any(host == n or host.endswith(f".{n}") for n in self.hosts):
                    self.note("elsewhere", side=side, host=host)
                    c.sendall(b"HTTP/1.1 502 No\r\ncontent-length: 0\r\n\r\n")
                    return
                c.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
                with self.tls.wrap_socket(c, server_side=True) as s:
                    f = s.makefile("rb")
                    while self.request(s, f, side, host):
                        pass
        except (OSError, ValueError, IndexError) as e:
            self.note("broken", side=side, why=f"{type(e).__name__}: {e}")

    def request(self, s, f, side, host):
        asked, fields = self.head(f)
        if not asked:
            return False
        path = asked[1].split("?")[0]
        token = fields.get("authorization", "").removeprefix("Bearer ")
        # Whatever it asks for: Claude and agy send an API key in a field of its own, Codex as it sends its access.
        for how in [h for h, v in (("x-api-key", "x-api-key" in fields), ("x-goog-api-key", "x-goog-api-key" in fields),
                                   ("bearer", token and token not in self.access)) if v]:
            self.note("key", side=side, host=host, path=path, how=how)
        if fields.get("upgrade", "").lower() == "websocket":
            return self.websocket(s, f, side, token, fields)
        body = self.body(f, fields)
        code, kind, answer = self.answer(side, host, path, token, body)
        extra = ""
        if (account := self.access.get(token)) and account.cli == "claude":
            reset, week = int(time.time()) + 9000, int(time.time()) + 300000
            extra = "".join(f"anthropic-ratelimit-unified-{k}: {v}\r\n" for k, v in {
                "status": "allowed", "representative-claim": "five_hour", "reset": reset,
                "5h-status": "allowed", "5h-utilization": account.used, "5h-reset": reset,
                "7d-status": "allowed", "7d-utilization": account.used, "7d-reset": week}.items())
        head = f"HTTP/1.1 {code} X\r\ncontent-type: {kind}\r\n{extra}content-length: {len(answer)}\r\n\r\n"
        s.sendall(head.encode() + answer)
        return True

    @staticmethod
    def body(f, fields):
        if fields.get("transfer-encoding") == "chunked":
            body = b""
            while size := int(f.readline(), 16):
                body += f.read(size)
                f.readline()
            f.readline()
        else:
            body = f.read(int(fields.get("content-length", 0)))
        if fields.get("content-encoding") == "gzip":
            body = gzip.decompress(body)
        try:
            return json.loads(body) if body else {}
        except ValueError:
            return dict(urllib.parse.parse_qsl(body.decode("latin1")))

    def answer(self, side, host, path, token, body):
        told = lambda code, value: (code, "application/json", json.dumps(value).encode())
        if path.endswith("/oauth/token"):
            return told(*self.renew(side, body))
        account = self.access.get(token)
        known = {"side": side, "token": mark(token), "account": account and account.name}
        ok = account is not None and token not in self.refused
        denied = told(401, {"type": "error", "error": {"type": "authentication_error", "code": "token_expired",
                                                       "message": "This made-up access is refused."}, "status": 401})
        if path == "/v1/messages":
            return self.messages(known, ok, token, body) or denied
        if path.endswith("/oauth/profile") or path.endswith("/accounts/check"):
            self.note("account", **known, ok=ok)
            if not ok:
                return denied
            return told(200, self.profile(self.shown.get(token, account)))
        if path.endswith("/usage"):
            entry = self.note("usage", **known, ok=ok)
            self.held["usage"].wait()
            entry["until"] = time.time()
            if not ok:
                return denied
            window = lambda length, left: {"used_percent": round(account.used * 100), "limit_window_seconds": length,
                                           "reset_after_seconds": left, "reset_at": int(time.time()) + left}
            return told(200, {"plan_type": "pro", "rate_limit": {
                "allowed": True, "limit_reached": False, "primary_window": window(18000, 9000),
                "secondary_window": window(604800, 300000)}})
        # Codex, once refused over its WebSocket, asks here.
        if path.endswith("/responses") and not ok:
            return denied
        self.note("other", **known, host=host, path=path)
        return told(404, {"type": "error", "error": {"type": "not_found_error", "message": "Nothing is here."}})

    @staticmethod
    def profile(account):
        if account.cli == "codex":
            return {"accounts": [{"id": account.org, "name": "Made up", "structure": "personal", "plan_type": "pro",
                                  "workspace_backend_origin": "https://chatgpt.com",
                                  "account_routing_override": "NO_CONSTRAINT"}]}
        return {"account": {"uuid": account.user, "email": account.email, "full_name": "Demo", "display_name": "Demo",
                            "has_claude_max": True, "has_claude_pro": False, "created_at": "2026-01-01T00:00:00Z"},
                "organization": {"uuid": account.org, "name": "Demo", "organization_type": "claude_max",
                                 "rate_limit_tier": "default_claude_max_20x", "billing_type": "stripe_subscription",
                                 "has_extra_usage_enabled": False}}

    def renew(self, side, body):
        """Each refresh token works once, as the providers' do."""
        token = body.get("refresh_token")
        with self.lock:
            account = self.refresh.get(token)
        cli = account.cli if account else None
        entry = self.note("renewal", side=side, cli=cli, spent=account is None, account=account and account.name)
        if account is None:
            return 400, {"error": "invalid_grant", "error_description": "This refresh token isn't known, or was used."}
        self.held[cli].wait()
        entry["until"] = time.time()
        if self.renewals[cli] == "fail":
            return 500, {"error": "server_error"}
        with self.lock:
            # Two that came at once: only the first gets new access.
            if self.refresh.pop(token, None) is None:
                entry["spent"] = True
                return 400, {"error": "invalid_grant"}
            # The hardest case for a running turn: all earlier access ends at once.
            if self.ends_old:
                self.refused.update(t for t, a in self.access.items() if a is account)
        access, renewer, _ = self.issue(account, 480)
        entry["gave"] = mark(access)
        answer = {"token_type": "Bearer", "access_token": access, "refresh_token": renewer, "expires_in": 28800}
        if cli == "codex":
            told = {"email": account.email, "exp": int(time.time()) + 3600, **account.claims()}
            return 200, answer | {"id_token": jwt(told, "demo-identity")}
        return 200, answer | {
            "scope": "user:inference user:profile user:sessions:claude_code",
            "account": {"uuid": account.user, "email_address": account.email},
            "organization": {"uuid": account.org, "name": "Demo"}}

    # Claude's model.

    def messages(self, known, ok, token, body):
        tools = {t.get("name"): t for t in body.get("tools") or []}
        # Its small calls of its own, such as one for a title, bring no tools.
        kind = "model" if "Bash" in tools else "aside"
        # The rest of it names the account, which can change between two turns of one session.
        thread = json.loads((body.get("metadata") or {}).get("user_id") or "{}").get("session_id")
        entry = self.note(kind, **known, ok=ok, model=body.get("model"), thread=thread,
                          effort=(body.get("output_config") or {}).get("effort"))
        if not ok:
            return None
        if kind == "aside":
            return self.stream([{"type": "text", "text": "ok"}], "end_turn", body)
        asked = body["messages"]
        texts = [w for m in asked if m["role"] != "assistant" for w in words_of(m["content"])]
        output = None
        # A message that came during the turn can follow the tool's answer.
        for m in reversed(asked):
            parts = m["content"] if isinstance(m["content"], list) else []
            answers = [c for c in parts if c.get("type") == "tool_result"]
            if m["role"] == "assistant" or answers:
                output = json.dumps(answers[-1].get("content")) if answers else None
                break
        with self.lock:
            what, more = self.brain.think(thread, texts, output, token)
            entry["seat"] = self.brain.threads[thread]["seat"]
            entry["steps"] = self.brain.named(texts)
        use = lambda name, given: self.stream([{"type": "tool_use", "id": f"toolu_{time.time_ns()}", "name": name,
                                                "input": given}], "tool_use", body)
        if what == "run":
            return use("Bash", {"command": more, "description": "A step of the demo", "timeout": 600000})
        if "StructuredOutput" in tools and "Structured output provided" not in (output or ""):
            return use("StructuredOutput", reply(tools["StructuredOutput"]["input_schema"], more, " ".join(texts)))
        return self.stream([{"type": "text", "text": "done"}], "end_turn", body)

    @staticmethod
    def stream(blocks, stop, body):
        came, went = USED["claude"]
        usage = {"input_tokens": came, "output_tokens": went, "cache_creation_input_tokens": 0,
                 "cache_read_input_tokens": 0}
        events = [{"type": "message_start", "message": {
            "id": f"msg_{time.time_ns()}", "type": "message", "role": "assistant", "model": body.get("model"),
            "content": [], "stop_reason": None, "stop_sequence": None, "usage": usage}}]
        for i, b in enumerate(blocks):
            text = b["type"] == "text"
            begun = b | ({"text": ""} if text else {"input": {}})
            delta = {"type": "text_delta", "text": b["text"]} if text else \
                {"type": "input_json_delta", "partial_json": json.dumps(b["input"])}
            events += [{"type": "content_block_start", "index": i, "content_block": begun},
                       {"type": "content_block_delta", "index": i, "delta": delta},
                       {"type": "content_block_stop", "index": i}]
        events += [{"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None},
                    "usage": {"output_tokens": went}}, {"type": "message_stop"}]
        return 200, "text/event-stream", "".join(
            f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode()

    # Codex's model.

    def websocket(self, s, f, side, token, fields):
        account = self.access.get(token)
        ok = account is not None and token not in self.refused
        self.note("socket", side=side, token=mark(token), account=account and account.name, ok=ok)
        if not ok:
            s.sendall(b"HTTP/1.1 401 X\r\ncontent-length: 0\r\n\r\n")
            return False
        key = (fields["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()
        accept = base64.b64encode(hashlib.sha1(key).digest()).decode()
        s.sendall("HTTP/1.1 101 X\r\nupgrade: websocket\r\nconnection: Upgrade\r\n"
                  f"sec-websocket-accept: {accept}\r\n\r\n".encode())
        waiting = []  # Input of a call that asks for no answer; the next one builds on it.
        while (text := self.frame(s, f)) is not None:
            body = json.loads(text)
            if body.get("generate") is False:
                waiting = body.get("input", [])
                events = self.response("warm", None)
            else:
                body["input"] = waiting + body.get("input", [])
                waiting = []
                known = {"side": side, "token": mark(token), "account": account.name}
                events = self.responses(known, token not in self.refused, token, body)
                self.hush(s, body.get("prompt_cache_key"))
            for e in events:
                self.send(s, e)
        return False

    def hush(self, s, thread):
        """Keeps a call open while its step is hushed. Codex gives up on a silent model after five minutes."""
        steps = self.brain.threads.get(thread, {}).get("steps")
        step = steps[0]["name"] if steps else None
        if gate := self.hushed.get(step):
            self.note("hushed", step=step)
            while not gate.wait(20):
                self.send(s, {"type": "response.in_progress", "response": {"id": "hushed"}})

    @staticmethod
    def send(s, event):
        data = json.dumps(event).encode()
        size = struct.pack(">BH", 126, len(data)) if 126 <= len(data) < 65536 else \
            bytes([len(data)]) if len(data) < 126 else struct.pack(">BQ", 127, len(data))
        s.sendall(b"\x81" + size + data)

    @staticmethod
    def frame(s, f):
        """The next text message, or none once the other side closes."""
        text = b""
        while len(first := f.read(2)) == 2:
            kind, size = first[0] & 15, first[1] & 127
            if size > 125:
                size = int.from_bytes(f.read(2 if size == 126 else 8), "big")
            mask, data = f.read(4), f.read(size)
            whole = (mask * (size // 4 + 1))[:size]
            data = (int.from_bytes(data, "big") ^ int.from_bytes(whole, "big")).to_bytes(size, "big")
            if kind == 8:
                return None
            if kind == 9:
                s.sendall(bytes([0x8A, len(data)]) + data)
                continue
            text += data
            if first[0] & 128:
                return text
        return None

    @staticmethod
    def response(name, item):
        came, went = USED["codex"]
        usage = item and {"input_tokens": came, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": went,
                          "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": came + went}
        done = [{"type": "response.output_item.done", "output_index": 0, "item": item}] if item else []
        return [{"type": "response.created", "response": {"id": name}}, *done,
                {"type": "response.completed", "response": {"id": name, "usage": usage}}]

    def responses(self, known, ok, token, body):
        thread, name = body.get("prompt_cache_key"), f"resp_{time.time_ns()}"
        entry = self.note("model", **known, ok=ok, model=body.get("model"), thread=thread,
                          effort=(body.get("reasoning") or {}).get("effort"))
        if not ok:
            return [{"type": "error", "status": 401,
                     "error": {"code": "token_expired", "message": "This made-up access is refused."}}]
        given = body["input"]
        asked = [i for i in given if i.get("type") == "message" and i.get("role") == "user"]
        texts = [w for i in asked for w in words_of(i["content"])]
        # Only what came after the model's last word: a new connection brings the whole thread.
        own = max((n for n, i in enumerate(given) if i.get("role") == "assistant" or i.get("type") == "function_call"),
                  default=-1)
        outputs = [i for i in given[own + 1:] if i.get("type") == "function_call_output"]
        output = json.dumps(outputs[-1]["output"]) if outputs else None
        with self.lock:
            what, more = self.brain.think(thread, texts, output, token)
            entry["seat"] = self.brain.threads[thread]["seat"]
            entry["steps"] = self.brain.named(texts)
        if what == "run":
            given = json.dumps({"cmd": more, "yield_time_ms": 30000})
            return self.response(name, {"type": "function_call", "id": f"fc_{name}", "call_id": f"call_{name}",
                                        "name": "exec_command", "arguments": given})
        schema = ((body.get("text") or {}).get("format") or {}).get("schema")
        text = json.dumps(reply(schema, more, " ".join(texts))) if schema else "done"
        return self.response(name, {"type": "message", "role": "assistant", "id": f"msg_{name}",
                                    "content": [{"type": "output_text", "text": text}]})


if __name__ == "__main__":
    certificates(sys.argv[1])
