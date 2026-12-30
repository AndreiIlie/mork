"""A stand-in for Mistral in the container demo with the real Vibe: made-up accounts, and a model that does what `@demo`
lines say. It is provider.py's proxy with Mistral's names and answers, and like that one forwards nothing. Mork's own
billing reads come to a port of their own, over plain HTTP.

usage: mistral.py <folder>, to make its certificates there beforehand; the authority to trust is `trust/ca.pem`.
"""

import base64
import http.server
import json
import os
import subprocess
import sys
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
from provider import LINE, SEAT, Provider, certificates, mark, reply, words_of

HOSTS = ["mistral.ai"]
ISSUER, CLIENT = "https://auth.mistral.ai", "829da7e7-628f-4795-829a-8cca609c76d4"
ENTRY = "cli-oidc:v1:tokens"
# What each model call says it used.
USED = (17, 3)
# What the command prints isn't in its own words, which Vibe tells the model too.
POLL = "sleep 3; if [ -e $HOME/go-{name} ]; then echo GO-$((40 + 2)); else echo not yet; fi"
SCHEMA = "Reply with one raw JSON object matching this JSON Schema (no surrounding prose):\n"


def part(value):
    return base64.urlsafe_b64encode(value).rstrip(b"=").decode()


# What each identity token begins with, by which one is found again.
HEAD = part(json.dumps({"kid": "demo-identity", "alg": "RS256", "typ": "JWT"}).encode())


def planned(steps):
    """The commands of the steps, each with its step's name and whether it is repeated until `go`."""
    for name, spec in steps:
        yield from ((name, command, False) for command in spec.get("run", []))
        if spec.get("until"):
            yield name, POLL.format(name=name), True


class Mistral(Provider):
    hosts = HOSTS

    def __init__(self, folder, inside=0):
        self.key = f"{folder}/ca.key"
        self.gives = {"outcome": "keep", "seconds": 3600}  # A renewal's outcome: "keep" or "fail".
        self.ends = {}  # When each identity token ends.
        self.subscription = {"plan_name": "INDIVIDUAL", "vibe_payg_enabled": False}
        self.used, self.readable = 5, True  # What Mork's billing reads are told.
        self.spent = False  # Whether the model refuses for want of quota.
        self.workspace = "ws-1"  # The one that Mistral says the sign-in is for.
        super().__init__(folder, inside)
        self.billing = self.plain()

    def plain(self):
        outer = self

        class Billing(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                token = self.headers.get("authorization", "").removeprefix("Bearer ")
                tenant = self.headers.get("x-external-organization-id"), self.headers.get("x-external-workspace-id")
                code, kind, answer = outer.answer("billing", "api.mistral.ai", self.path, token, {"tenant": tenant})
                self.send_response(code)
                self.send_header("content-type", kind)
                self.send_header("content-length", str(len(answer)))
                # Said, or a client may take the connection for its next request just as it closes.
                self.send_header("connection", "close")
                self.end_headers()
                self.wfile.write(answer)

            def log_message(self, *_):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Billing)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return server.server_address[1]

    # The logins.

    def sign(self, claims):
        text = f"{HEAD}.{part(json.dumps(claims).encode())}"
        made = subprocess.run(["openssl", "dgst", "-sha256", "-sign", self.key], input=text.encode(),
                              capture_output=True, check=True)
        return f"{text}.{part(made.stdout)}"

    def keys(self):
        said = subprocess.run(["openssl", "rsa", "-in", self.key, "-noout", "-modulus"], capture_output=True,
                              text=True, check=True).stdout
        modulus = part(bytes.fromhex(said.strip().split("=")[1]))
        return {"keys": [{"kty": "RSA", "use": "sig", "alg": "RS256", "kid": "demo-identity", "n": modulus,
                          "e": "AQAB"}]}

    def tokens_for(self, account, seconds):
        """A new identity token, access and refresh token, and when they end, in seconds."""
        stamp, ends = time.time_ns(), int(time.time() + seconds)
        identity = self.sign({"iss": ISSUER, "aud": CLIENT, "sub": account.user, "iat": int(time.time()), "exp": ends,
                              "jti": str(stamp)})
        with self.lock:
            self.access[identity], self.ends[identity] = account, ends
            self.refresh[f"demo-refresh-{stamp}"] = account
        return identity, f"demo-access-{stamp}", f"demo-refresh-{stamp}", ends

    def sign_in(self, account, seconds):
        """What `mork login vibe` leaves on the host."""
        identity, access, renewer, ends = self.tokens_for(account, seconds)
        return {"version": 1, "entries": {ENTRY: json.dumps({
            "version": 1, "issuer": ISSUER, "client_id": CLIENT, "audience": "https://api.mistral.ai",
            "subject": account.user, "access_token": access, "refresh_token": renewer, "id_token": identity,
            "expires_at": ends, "id_token_expires_at": ends, "nonce": None, "session_id": "demo-session",
            "tenant": {"selection": "", "organization_id": account.org, "workspace_id": "ws-1"}})}}

    def renew(self, side, body):
        """Each refresh token works once."""
        fails = self.gives["outcome"] == "fail"
        with self.lock:
            token = body.get("refresh_token")
            account = self.refresh.get(token) if fails else self.refresh.pop(token, None)
        entry = self.note("renewal", side=side, account=account and account.name, spent=account is None)
        if account is None or fails:
            return 400, {"error": "invalid_grant", "error_description": "This made-up refresh token is refused."}
        identity, access, renewer, _ = self.tokens_for(account, self.gives["seconds"])
        entry["gave"] = mark(identity)
        return 200, {"access_token": access, "refresh_token": renewer, "id_token": identity, "token_type": "Bearer",
                     "expires_in": self.gives["seconds"]}

    # What it answers.

    @staticmethod
    def body(f, fields):
        tenant = fields.get("x-external-organization-id"), fields.get("x-external-workspace-id")
        return {**Provider.body(f, fields), "tenant": tenant}

    def answer(self, side, host, path, token, body):
        told = lambda code, value: (code, "application/json", json.dumps(value).encode())
        if host.startswith("auth."):
            if path.endswith("/token"):
                return told(*self.renew(side, body))
            if path.endswith("/jwks"):
                return told(200, self.keys())
            return told(200, {"issuer": ISSUER, "authorization_endpoint": f"{ISSUER}/a", "jwks_uri": f"{ISSUER}/jwks",
                              "token_endpoint": f"{ISSUER}/oauth2/token",
                              "device_authorization_endpoint": f"{ISSUER}/d", "revocation_endpoint": f"{ISSUER}/r"})
        account = self.access.get(token)
        known = {"side": side, "token": mark(token), "account": account and account.name, "tenant": body.get("tenant")}
        if account is None or token in self.refused or time.time() >= self.ends[token]:
            self.note("refused", **known, host=host, path=path)
            return told(401, {"detail": "Unauthorized", "message": "This made-up access is refused."})
        if path.endswith("/chat/completions"):
            if self.spent:
                self.note("spent", **known)
                return told(402, {"detail": "Budget exceeded", "code": "vibe_budget_exceeded"})
            return self.model(known, body)
        self.note("other", **known, host=host, path=path)
        if path.endswith("/account-context"):
            return told(200, {"plan_type": "CHAT", "plan_name": "INDIVIDUAL", "organization_id": account.org,
                              "workspace_id": self.workspace, "prompt_switching_to_pro_plan": False})
        if path.endswith("/billing/subscription"):
            return told(200, self.subscription) if self.readable else told(503, {"detail": "Try later"})
        if path.endswith("/billing/budget"):
            return told(200, {"vibe_budget": {"initial_budget": 100, "currency": "USD", "usage_percentage": self.used,
                                              "reset_at": "2099-01-01T00:00:00Z", "payg_enabled": False}})
        if path.endswith("/model-catalog"):
            return told(200, {"models": [{
                "id": "mistral-5-0-flash", "label": "Mistral 5 Flash", "aliases": ["mistral-5-flash"],
                "publisher": "mistralai", "recommended": True, "max_context_length": 262144,
                "parameters": {"reasoning": ["none", "high", "max"]},
                "capabilities": {"completion_chat": True, "function_calling": True}}]})
        return told(404, {"detail": "Nothing is here"})

    def model(self, known, body):
        """The next thing the model does. It has no memory: what the conversation holds says which commands are done, so
        a command runs twice if a conversation has lost it."""
        asked = body["messages"]
        texts = [w for m in asked if m["role"] == "user" for w in words_of(m["content"])]
        ran = [json.dumps(m["content"]) for m in asked if m["role"] == "tool"]
        seat = next((m[1] for t in texts if (m := SEAT.search(t))), None)
        steps = {m[2]: json.loads(m[3]) for t in texts for m in LINE.finditer(t) if m[1] == seat}
        commands = list(planned(steps.items()))
        at = 0
        for answer in ran:
            if at < len(commands) and not (commands[at][2] and "GO-42" not in answer):
                at += 1
        tools = [t["function"]["name"] for t in body.get("tools") or []]
        entry = self.note("model" if tools else "aside", **known, seat=seat, steps=list(steps), texts=texts,
                          begun=sorted({name for name, _, _ in commands[:at]}), model=body.get("model"),
                          effort=body.get("reasoning_effort"), tools=tools,
                          told=json.dumps([m["content"] for m in asked if m["role"] == "system"] + body.get("tools", [])))
        said, call = "ok", None
        if tools and at < len(commands):
            entry["does"], command, _ = commands[at]
            call = {"id": f"c{time.time_ns() % 10**8:08d}", "index": 0, "type": "function",
                    "function": {"name": "bash", "arguments": json.dumps({"command": command})}}
        elif tools:
            entry["does"], entry["done"] = "finish", list(steps)
            schema = next(t.rsplit(SCHEMA, 1)[1] for t in reversed(texts) if SCHEMA in t)
            last = next(reversed(steps.values()), {})
            said = json.dumps(reply(json.JSONDecoder().raw_decode(schema)[0], last, " ".join(texts)))
        return self.said(body, "" if call else said, call)

    @staticmethod
    def said(body, text, call):
        came, went = USED
        usage = {"prompt_tokens": came, "completion_tokens": went, "total_tokens": came + went}
        message = {"role": "assistant", "content": text} | ({"tool_calls": [call]} if call else {})
        why = "tool_calls" if call else "stop"
        whole = {"id": f"r-{time.time_ns()}", "created": int(time.time()), "model": body.get("model")}
        if not body.get("stream"):
            made = {**whole, "object": "chat.completion", "usage": usage,
                    "choices": [{"index": 0, "message": message, "finish_reason": why}]}
            return 200, "application/json", json.dumps(made).encode()
        chunk = lambda delta, end, **more: "data: " + json.dumps({
            **whole, "object": "chat.completion.chunk", **more,
            "choices": [{"index": 0, "delta": delta, "finish_reason": end}]}) + "\n\n"
        text = chunk(message, None) + chunk({"content": ""}, why, usage=usage) + "data: [DONE]\n\n"
        return 200, "text/event-stream", text.encode()


if __name__ == "__main__":
    certificates(sys.argv[1], HOSTS)
