#!/usr/bin/env python3
"""End-to-end test of the Keycloak login against a running server. See fork/README.md.

Usage: test_sso.py WINDMILL_URL      (Keycloak must have imported realm.json)
"""
import html
import json
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from http.cookiejar import CookieJar, DefaultCookiePolicy

BASE = sys.argv[1].rstrip("/")
REALM = sys.argv[2] if len(sys.argv) > 2 else "http://localhost:18080/realms/test"


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a, **k):
        return None


class Browser:
    def __init__(self):
        # Browsers send Secure cookies to http://localhost too, which Keycloak relies on.
        self.jar = CookieJar(DefaultCookiePolicy(secure_protocols=("https", "http")))
        self.http = urllib.request.build_opener(
            urllib.request.HTTPCookieProcessor(self.jar), NoRedirect)

    def call(self, method, url, body=None, form=None, token=None):
        data, headers = None, {}
        if body is not None:
            data, headers["Content-Type"] = json.dumps(body).encode(), "application/json"
        if form is not None:
            data = urllib.parse.urlencode(form).encode()
        if token:
            headers["Authorization"] = f"Bearer {token}"
        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            res = self.http.open(req, timeout=30)
        except urllib.error.HTTPError as e:
            res = e
        return res.status, res.headers, res.read().decode(errors="replace")

    def start(self):
        status, headers, text = self.call("GET", f"{BASE}/api/oauth/login/keycloak")
        assert status == 303, (status, text)
        return headers["Location"]

    def authenticate(self, url, user):
        """Sign in at Keycloak; returns the query of the redirect back to Windmill."""
        status, headers, page = self.call("GET", url)
        if status == 200:
            action = html.unescape(re.search(r'action="([^"]+)"', page).group(1))
            status, headers, page = self.call(
                "POST", action, form={"username": user, "password": "pw"})
        assert status in (302, 303), (status, page[:500])
        back = urllib.parse.urlsplit(headers["Location"])
        assert back.path == "/user/login_callback/keycloak", back
        return {k: v[0] for k, v in urllib.parse.parse_qs(back.query).items()}

    def callback(self, query, client="keycloak"):
        return self.call("POST", f"{BASE}/api/oauth/login_callback/{client}",
                         body={"code": query["code"], "state": query["state"]})

    def login(self, user):
        return self.callback(self.authenticate(self.start(), user))

    def whoami(self):
        status, _, text = self.call("GET", f"{BASE}/api/users/whoami")
        return json.loads(text) if status == 200 else None

    def cookie(self, name):
        return next((c for c in self.jar if c.name == name), None)


failures = 0


def check(name, ok, detail=""):
    global failures
    failures += not ok
    print(f"{'ok  ' if ok else 'FAIL'} {name}{'' if ok else f': {detail}'}")


def refused(name, response, text):
    status, _, body = response
    check(name, status == 400 and text in body, (status, body))


root = Browser()
status, _, admin = root.call("POST", f"{BASE}/api/auth/login",
                             body={"email": "admin@windmill.dev", "password": "changeme"})
assert status == 200, admin


def setting(key, value):
    status, _, text = root.call("POST", f"{BASE}/api/settings/global/{key}",
                                body={"value": value}, token=admin)
    assert status == 200, (key, text)


kc = f"{REALM}/protocol/openid-connect"
setting("base_url", BASE)
setting("oauths", {"keycloak": {
    "id": "windmill", "secret": "test-secret", "org": REALM, "display_name": "Firma",
    "allowed_domains": ["example.com", "windmill.dev"], "logout_url": f"{kc}/logout",
    "login_config": {"auth_url": f"{kc}/auth", "token_url": f"{kc}/token",
                     "userinfo_url": f"{kc}/userinfo", "scopes": ["openid"]}}})
import time
for _ in range(40):
    logins = json.loads(Browser().call("GET", f"{BASE}/api/oauth/list_logins")[2])
    if logins["oauth"]:
        break
    time.sleep(0.5)
check("login page lists Keycloak",
      logins["oauth"] == [{"type": "keycloak", "display_name": "Firma"}], logins)

check("requests without a session are refused", Browser().whoami() is None)

anna = Browser()
url = anna.start()
params = urllib.parse.parse_qs(urllib.parse.urlsplit(url).query)
check("redirect uses PKCE, state and nonce",
      params.get("code_challenge_method") == ["S256"]
      and all(params.get(k) for k in ("code_challenge", "state", "nonce")), params)
query = anna.authenticate(url, "anna")
status, _, text = anna.callback(query)
check("verified user signs in", status == 200, (status, text))
me = anna.whoami()
check("session belongs to the user", bool(me) and me["email"] == "anna@example.com", me)
check("new account is not a superadmin", bool(me) and not me.get("super_admin"), me)
session = anna.cookie("token")
check("session cookie is HttpOnly",
      session is not None and session.has_nonstandard_attr("HttpOnly"))
refused("a used callback cannot be replayed", anna.callback(query), "expired")

again = Browser()
status, _, text = again.login("anna")
check("second login finds the same account",
      status == 200 and again.whoami()["email"] == "anna@example.com", (status, text))

victim, attacker = Browser(), Browser()
victim.start()
stolen = attacker.authenticate(attacker.start(), "anna")
refused("a callback from another browser is refused", victim.callback(stolen), "expired")
b = Browser()
q = b.authenticate(b.start(), "anna")
refused("a wrong state is refused", b.callback({**q, "state": "x"}), "expired")
b = Browser()
b.start()
q = attacker.authenticate(attacker.start(), "anna")
b2 = Browser()
own = urllib.parse.parse_qs(urllib.parse.urlsplit(b2.start()).query)["state"][0]
refused("a code of another flow is refused (PKCE)",
        b2.callback({"code": q["code"], "state": own}), "did not confirm")

refused("unverified email is refused", Browser().login("ben"), "not verified")
refused("look-alike domain is refused", Browser().login("carl"), "may not sign in")
refused("SSO cannot take over the admin's password account",
        Browser().login("mallory"), "different login type")
status, _, text = Browser().call("GET", f"{BASE}/api/oauth/login/other")
check("unknown provider is refused", status == 400, (status, text))

status, headers, text = anna.call("GET", f"{BASE}/api/auth/logout")
check("logout ends the Windmill session", anna.whoami() is None, (status, text))

print(f"{failures} failed" if failures else "all passed")
sys.exit(bool(failures))
