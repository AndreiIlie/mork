"""A stand-in for Google in the container demo with the real agy: made-up accounts, and a model that does what `@demo`
lines say. It is provider.py's proxy with Google's names and answers, and like that one forwards nothing.

usage: google.py <folder>, to make its certificates there beforehand; the authority to trust is `trust/ca.pem`.
"""

import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.realpath(__file__)))
from provider import LINE, SEAT, Provider, certificates, jwt, mark, reply

HOSTS = ["googleapis.com", "google.com", "antigravity.google"]
# What each model call says it used.
USED = (17, 3)
# Google turns these on for an account, and agy reads a user's plugins and skills with them alone.
FLAGS = ["enable-customization-kind-plugin", "enable-customization-kind-rule", "enable-customization-kind-skill"]
MODELS = [f"{model}-{effort}" for model in ("gemini-4-neon", "gemini-4-carbon", "gemini-4-hydrogen", "gemini-helium",
                                            "claude-opus-5-5", "claude-sonnet-5-5")
          for effort in ("low", "medium", "high", "xhigh")]
POLL = "sleep 3; ls $HOME/go-{name} 2> /dev/null && echo GO-ON || echo not yet"


def lower(schema):
    """A tool's schema as Google words it, in the words of JSON Schema."""
    if isinstance(schema, dict):
        return {k: v.lower() if k == "type" and isinstance(v, str) else lower(v) for k, v in schema.items()} \
            | ({"enum": [int(v) for v in schema["enum"]]} if schema.get("type") == "INTEGER" and "enum" in schema
               else {})
    return [lower(v) for v in schema] if isinstance(schema, list) else schema


def planned(steps):
    """The commands of the steps, each with its step's name and whether it is repeated until `go`."""
    for name, spec in steps:
        yield from ((name, command, False) for command in spec.get("run", []))
        if spec.get("until"):
            yield name, POLL.format(name=name), True


class Google(Provider):
    hosts = HOSTS

    def __init__(self, folder, inside=0):
        self.gives = {"outcome": "keep", "seconds": 3600}  # A renewal's outcome: "keep", "replace" or "fail".
        # By seat, an access and what lets go of its next model call on any other, which then fails as if it were busy.
        self.stalls = {}
        self.ends = {}  # When each access ends.
        super().__init__(folder, inside)

    def access_for(self, account, seconds):
        """New access for the account, and when it ends, in seconds."""
        access, ends = f"demo-access-{time.time_ns()}", int(time.time() + seconds)
        with self.lock:
            self.access[access], self.ends[access] = account, ends
        return access, ends

    def sign_in(self, account, seconds):
        """What a sign-in brings: new access, a new refresh token, and when the access ends."""
        renewer = f"demo-refresh-{time.time_ns()}"
        with self.lock:
            self.refresh[renewer] = account
        access, ends = self.access_for(account, seconds)
        return access, renewer, ends

    def renew(self, side, body):
        with self.lock:
            account = self.refresh.get(body.get("refresh_token"))
        how = self.gives["outcome"] if account else "fail"
        entry = self.note("renewal", side=side, account=account and account.name, how=how)
        if how == "fail":
            return 400, {"error": "invalid_grant", "error_description": "This made-up refresh token is refused."}
        access, _ = self.access_for(account, self.gives["seconds"])
        entry["gave"] = mark(access)
        more = {}
        if how == "replace":
            more["refresh_token"] = f"demo-refresh-{time.time_ns()}"
            with self.lock:
                self.refresh[more["refresh_token"]] = account
        if account.email:
            more["id_token"] = jwt({"sub": account.user, "email": account.email}, "demo-identity")
        return 200, {"access_token": access, "expires_in": self.gives["seconds"], "token_type": "Bearer",
                     "scope": "openid", **more}

    def answer(self, side, host, path, token, body):
        told = lambda code, value: (code, "application/json", json.dumps(value).encode())
        if host.startswith("oauth2.") and path.endswith("/token"):
            return told(*self.renew(side, body))
        account, asks = self.access.get(token), path.rsplit(":", 1)[-1]
        known = {"side": side, "token": mark(token), "account": account and account.name}
        if account is None or token in self.refused or time.time() >= self.ends[token]:
            self.note("refused", **known, host=host, path=path)
            return told(401, {"error": {"code": 401, "status": "UNAUTHENTICATED",
                                        "message": "This made-up access is refused."}})
        if asks == "streamGenerateContent":
            said = self.model(known, body)
            busy = {"error": {"code": 503, "status": "UNAVAILABLE", "message": "This made-up model is busy."}}
            return (200, "text/event-stream", said) if said else told(503, busy)
        self.note("other", **known, host=host, path=path)
        tier = {"id": "g1-pro-tier", "name": "Google AI Pro"}
        if asks == "loadCodeAssist":
            return told(200, {"currentTier": tier, "paidTier": tier, "allowedTiers": [{**tier, "isDefault": True}],
                              "cloudaicompanionProject": "demo-project"})
        if asks == "listExperiments":
            return told(200, {"flags": [{"name": f, "boolValue": True} for f in FLAGS]})
        if asks == "fetchAvailableModels":
            return told(200, {"models": {m: self.offered(n, m) for n, m in enumerate(MODELS)},
                              "defaultAgentModelId": MODELS[0],
                              "agentModelSorts": [{"displayName": "Recommended", "groups": [{"modelIds": MODELS}]}]})
        if asks == "retrieveUserQuotaSummary":
            bucket = lambda window, left: {"window": window, "remainingFraction": 1 - account.used, "resetTime":
                                           time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + left))}
            both = [bucket("5h", 9000), bucket("weekly", 300000)]
            return told(200, {"groups": [{"displayName": name, "buckets": both}
                                         for name in ("Gemini Models", "Claude and GPT models")]})
        if path.endswith("userinfo"):
            return told(200, {"id": account.user, "email": account.email, "name": "Demo"})
        return told(200, {})

    @staticmethod
    def offered(number, name):
        return {"displayName": name, "model": f"MODEL_PLACEHOLDER_M{number + 8}", "maxTokens": 1048576,
                "apiProvider": "API_PROVIDER_GOOGLE_GEMINI", "modelProvider": "MODEL_PROVIDER_GOOGLE",
                "tokenizerType": "LLAMA_WITH_SPECIAL", "maxOutputTokens": 65535, "supportsThinking": True,
                "thinkingBudget": 1000, "recommended": True,
                "quotaInfo": {"remainingFraction": 0.8, "resetTime": "2100-01-01T00:00:00Z"}}

    def model(self, known, body):
        """The next thing the model does. It has no memory: what the conversation holds says which commands are done, so
        a command runs twice if a conversation has lost it."""
        asked = body["request"]
        parts = [(c.get("role"), p) for c in asked["contents"] for p in c.get("parts", [])]
        texts = [p["text"] for role, p in parts if role == "user" and "text" in p]
        ran = [json.dumps(p["functionResponse"]) for _, p in parts
               if p.get("functionResponse", {}).get("name") == "run_command"]
        seat = next((m[1] for t in texts if (m := SEAT.search(t))), None)
        steps = {m[2]: json.loads(m[3]) for t in texts for m in LINE.finditer(t) if m[1] == seat}
        commands = list(planned(steps.items()))
        at = 0
        for answer in ran:
            if at < len(commands) and not (commands[at][2] and "GO-ON" not in answer):
                at += 1
        begun = {name for name, _, _ in commands[:at]}
        model, _, effort = body.get("model", "").rpartition("-")
        entry = self.note("model", **known, seat=seat, steps=list(steps), begun=sorted(begun), texts=texts,
                          model=model, effort=effort, conversation=asked.get("sessionId"),
                          system=json.dumps(asked.get("systemInstruction")))
        after, stall = self.stalls.get(seat, (None, None))
        if stall and known["token"] != after and not stall.is_set():
            entry["does"] = "stall"
            stall.wait()
            return None
        if at < len(commands):
            name, command, _ = commands[at]
            entry["does"] = name
            aside = isinstance(command, dict)
            call = {"name": "run_command", "args": {"CommandLine": command["aside"] if aside else command,
                                                    "WaitMsBeforeAsync": 500 if aside else 10000, "toolSummary": "x"}}
        else:
            entry["does"], entry["done"] = "finish", list(steps)
            tools = [d for t in asked.get("tools", []) for d in t.get("functionDeclarations", [])]
            schema = next(d["parameters"] for d in tools if d["name"] == "finish")
            last = next(reversed(steps.values()), {})
            call = {"name": "finish", "args": reply(lower(schema), last, " ".join(texts))}
        came, went = USED
        told = {"candidates": [{"content": {"role": "model", "parts": [
            {"functionCall": {**call, "id": f"call-{time.time_ns()}"}, "thoughtSignature": "c2ln"}]},
            "finishReason": "STOP"}], "modelVersion": model, "responseId": f"r-{time.time_ns()}",
            "usageMetadata": {"promptTokenCount": came, "candidatesTokenCount": went, "totalTokenCount": came + went}}
        return ("data: " + json.dumps({"response": told}) + "\r\n\r\n").encode()


if __name__ == "__main__":
    certificates(sys.argv[1], HOSTS)
