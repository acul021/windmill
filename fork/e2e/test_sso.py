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
from concurrent.futures import ThreadPoolExecutor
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
OAUTH = {
    "id": "windmill", "secret": "test-secret", "org": REALM, "display_name": "Firma",
    "allowed_domains": ["example.com", "windmill.dev"], "logout_url": f"{kc}/logout",
    "login_config": {"auth_url": f"{kc}/auth", "token_url": f"{kc}/token",
                     "userinfo_url": f"{kc}/userinfo", "scopes": ["openid"]}}
setting("oauths", {"keycloak": OAUTH})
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

# --- Groups. dora is in devs and unlinked at Keycloak, emil in leads.


def api(path, body=None, method=None, token=None, ok=True):
    method = method or ("GET" if body is None else "POST")
    status, _, text = root.call(method, f"{BASE}/api/{path}", body=body, token=token or admin)
    if ok:
        assert status in (200, 201), (path, status, text)
    try:
        return status, json.loads(text)
    except ValueError:
        return status, text


KC_ADMIN = REALM.replace("/realms/", "/admin/realms/")


def move(user, group, join):
    """Change a membership at Keycloak."""
    kc_admin = Browser()
    _, _, text = kc_admin.call(
        "POST", REALM.rsplit("/", 1)[0] + "/master/protocol/openid-connect/token",
        form={"grant_type": "password", "client_id": "admin-cli",
              "username": "admin", "password": "admin"})
    token = json.loads(text)["access_token"]

    def find(kind, query, key, name):
        _, _, found = kc_admin.call("GET", f"{KC_ADMIN}/{kind}?{query}", token=token)
        return next(x["id"] for x in json.loads(found) if x[key] == name)

    user_id = find("users", f"username={user}&exact=true", "username", user)
    group_id = find("groups", f"search={group}", "name", group)
    status, _, text = kc_admin.call("PUT" if join else "DELETE",
                                    f"{KC_ADMIN}/users/{user_id}/groups/{group_id}", token=token)
    assert status == 204, (status, text)


def sign_in(user):
    browser = Browser()
    status, _, text = browser.login(user)
    assert status == 200, (user, status, text)
    return browser


def groups_of(email):
    _, groups = api("groups/list")
    return sorted(g["name"] for g in groups if email in (g.get("emails") or []))


def member(email, workspace="team"):
    _, users = api(f"w/{workspace}/users/list")
    user = next((u for u in users if u["email"] == email), None)
    return user and (user["is_admin"], user["operator"], (user.get("added_via") or {}).get("group"))


DORA, EMIL = "dora@example.com", "emil@example.com"
for name, idp in (("developers", "devs"), ("managers", "leads"), ("manual", None)):
    api("groups/create", {"name": name, "external_id": idp})
api("workspaces/create", {"id": "team", "name": "team"})
api("workspaces/create", {"id": "other", "name": "other"})

sign_in("dora")
check("without the setting, groups are ignored", groups_of(DORA) == [], groups_of(DORA))
status, text = api("w/other/workspaces/add_user", {"email": DORA, "is_admin": False, "operator": False},
                   ok=False)
check("an SSO account can be added to a workspace", status == 201, (status, text))

setting("sso_groups_claim", "groups")
attach = "w/team/workspaces/edit_instance_groups"
api(attach, {"groups": ["developers"], "roles": {"developers": "operator"}})
check("a group without members adds nobody", member(DORA) is None, member(DORA))
dora = sign_in("dora")
check("login joins the linked group only", groups_of(DORA) == ["developers"], groups_of(DORA))
check("the group gives access to its workspace",
      member(DORA) == (False, True, "developers"), member(DORA))
check("a member added by hand stays as they are",
      member(DORA, "other") == (False, False, None), member(DORA, "other"))
status, _, text = dora.call("GET", f"{BASE}/api/w/team/users/whoami")
check("the member can use the workspace", status == 200, (status, text))
status, _, text = dora.call("POST", f"{BASE}/api/{attach}", body={"groups": [], "roles": {}})
check("a member who is no admin cannot change the groups", status in (400, 401, 403), (status, text))
status, text = api(attach, {"groups": ["nope"], "roles": {}}, ok=False)
check("an unknown group is refused", status == 400, (status, text))
status, text = api(attach, {"groups": ["developers"], "roles": {"developers": "nope"}}, ok=False)
check("an unknown role is refused", status == 400, (status, text))

api("groups/adduser/manual", {"email": DORA})
api(attach, {"groups": ["developers", "managers"],
             "roles": {"developers": "developer", "managers": "admin"}})
check("a changed role reaches the members at once",
      member(DORA) == (False, False, "developers"), member(DORA))
move("dora", "leads", True)
check("a change at Keycloak waits for the next login", groups_of(DORA) == ["developers", "manual"])
sign_in("dora")
check("the highest role of several groups counts",
      member(DORA) == (True, False, "managers"), member(DORA))
sign_in("emil")
check("a first login gets its groups too", member(EMIL) == (True, False, "managers"), member(EMIL))

move("dora", "leads", False)
sign_in("dora")
check("leaving a group takes its role", member(DORA) == (False, False, "developers"), member(DORA))
move("dora", "devs", False)
sign_in("dora")
check("a group without a link is left alone", groups_of(DORA) == ["manual"], groups_of(DORA))
check("leaving the last group ends the access", member(DORA) is None, member(DORA))
check("but not the one given by hand", member(DORA, "other") is not None)

# Without any group Keycloak leaves the claim out.
move("dora", "unlinked", False)
move("dora", "devs", True)
sign_in("dora")
move("dora", "devs", False)
check("dora is back for the next check", member(DORA) is not None)
sign_in("dora")
check("a missing claim means no groups", member(DORA) is None, member(DORA))

api("groups/adduser/managers", {"email": DORA})
check("adding someone by hand gives access", member(DORA) == (True, False, "managers"), member(DORA))
api("groups/removeuser/managers", {"email": DORA})
check("removing them ends it", member(DORA) is None, member(DORA))
api("groups/delete/managers", method="DELETE")
check("deleting a group ends its access", member(EMIL) is None, member(EMIL))

move("dora", "devs", True)
sign_in("dora")
api("w/team/workspaces/archive", method="POST")
move("dora", "devs", False)
sign_in("dora")
api("workspaces/unarchive/team", method="POST")
check("unarchiving does not bring back revoked access", member(DORA) is None, member(DORA))

move("dora", "devs", True)
sign_in("dora")
# The open source version allows two workspaces.
api("workspaces/delete/other", method="DELETE")
status, text = api("w/team/workspaces/create_fork",
                   {"id": "team-dev", "name": "dev", "copy_members": True,
                    "is_dev_workspace": True}, ok=False)
check("a dev workspace with the members can be created", status in (200, 201), (status, text))
before = member(DORA, "team-dev")
sign_in("dora")
check("members copied into a dev workspace stay",
      before is not None and member(DORA, "team-dev") == before, (before, member(DORA, "team-dev")))

status, text = api("w/team-dev/users/convert_to_group/dora", method="POST", ok=False)
check("someone without a listed group cannot be converted", status == 400, (status, text))
api("groups/adduser/developers", {"email": "Emil@Example.com"})
check("the spelling of an address does not matter", member(EMIL) is not None, member(EMIL))
api("groups/removeuser/developers", {"email": EMIL})

setting("oauths", {"keycloak": {**OAUTH, "allowed_domains": []}})
time.sleep(1)
odd = Browser().login("odd")
check("an address that workspaces refuse can still sign in", odd[0] == 200, odd)
status, text = api(attach, {"groups": ["developers"], "roles": {}}, ok=False)
check("and does not block the group for others", status == 200, (status, text))

api("groups/update/developers", {"new_summary": "", "instance_role": "devops"})
move("dora", "devs", True)
dora = sign_in("dora")
me = dora.whoami()
check("a role on the group is applied and the new session works",
      bool(me) and me.get("devops") is True and not me.get("super_admin"), me)
move("dora", "devs", False)
after = sign_in("dora").whoami()
check("and is lost with the group", bool(after) and not after.get("devops"), after)
# The server clears deleted sessions from its cache every few seconds.
for _ in range(60):
    if dora.whoami() is None:
        break
    time.sleep(0.5)
check("older sessions end with the role", dora.whoami() is None)

move("dora", "devs", True)
with ThreadPoolExecutor(12) as pool:
    logins = [pool.submit(lambda u: Browser().login(u)[0], u) for u in ["dora", "emil"] * 8]
    edits = [pool.submit(api, f"groups/{'adduser' if i % 2 else 'removeuser'}/developers",
                         {"email": EMIL}, None, None, False) for i in range(16)]
    edits += [pool.submit(api, attach, {"groups": ["developers"], "roles": {}}, None, None, False)
              for i in range(8)]
    results = [f.result() for f in logins] + [f.result()[0] for f in edits]
check("logins and changes at the same time all succeed", set(results) == {200}, results)
check("and leave the right members", member(DORA) == (False, False, "developers"), member(DORA))

setting("sso_groups_claim", "email_verified")
refused_login = Browser().login("dora")
check("a claim that is no list of groups stops the login", refused_login[0] >= 400, refused_login)
setting("sso_groups_claim", "")

api("groups/adduser/developers", {"email": EMIL})
before = member(EMIL)
api("w/team/workspaces/change_workspace_id", {"new_id": "renamed", "new_name": "renamed"})
check("renaming a workspace keeps its group members",
      before is not None and member(EMIL, "renamed") == before, (before, member(EMIL, "renamed")))
api("groups/removeuser/developers", {"email": EMIL})
check("and they still leave with their group", member(EMIL, "renamed") is None)

print(f"{failures} failed" if failures else "all passed")
sys.exit(bool(failures))
