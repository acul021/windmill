# Windmill fork with Keycloak login

This is Windmill's AGPLv3 code plus a login through Keycloak that has no user limit.
Upstream's proprietary code is not in this repository, and neither is it in the git history.

## Branches

- `vendor` holds one generated commit per imported upstream release. Never edit it by hand.
- `main` is `vendor` plus our changes.

`upstream` is the remote of the original repository. Its tags are kept in `refs/upstream-tags/`
and its history contains proprietary code, so never merge `upstream/main` and never push it.
The `pre-push` hook refuses that. A new clone needs this setup once:

```bash
git remote add --no-tags upstream https://github.com/windmill-labs/windmill.git
git remote set-url --push upstream DISABLED
git config --replace-all remote.upstream.fetch '+refs/heads/main:refs/remotes/upstream/main'
git config --add remote.upstream.fetch '+refs/tags/v*:refs/upstream-tags/v*'
git config core.hooksPath fork/hooks
git branch vendor origin/vendor
```

## Update to a new release

```bash
fork/import-upstream.sh v1.923.0
git merge vendor
```

Then run the checks below. The import stops if it finds proprietary code it cannot remove.

## What the import removes

- Rust code that only compiles with the features `enterprise` or `private` (`strip_rust.py`).
- Frontend branches that need a license, found through `enterpriseLicense` (`strip_frontend.mjs`).
- Upstream's CI workflows and the scripts that fetch its private repository.

Components that only a removed branch used stay in the tree as unused files.

## Our changes

- `backend/windmill-api/src/fork_sso.rs` is the login, with its table in the `fork_sso_identity`
  migration. `oauth2_oss.rs` calls it in place of upstream's stubs.
- `backend/windmill-api-workspaces/src/fork_group_members.rs` gives instance groups access to
  workspaces. The endpoint `edit_instance_groups` and the group functions in `groups.rs` call it.
  Every function that changes groups, or accounts and workspaces as a whole, first calls
  `lock_group_changes`. Check after an upstream update that new ones do too.
- The user limits in `oauth2_oss.rs` are gone.
- `go_executor.rs` uses the worker's `GOPRIVATE` and `GOPROXY` without a license.
- The Cargo feature set `oss` no longer includes `no_auth`.
- The `Dockerfile` accepts `CARGO_PROFILE_RELEASE_LTO` and `CARGO_PROFILE_RELEASE_DEBUG`.
- `noUnusedLocals` is off in the frontend, because removed branches leave unused imports behind.

## Set up the login

In Keycloak, create an OpenID Connect client with client authentication and the standard flow.
Set the redirect URI to `<BASE_URL>/user/login_callback/keycloak` and the PKCE method to `S256`.
Users need a verified email address.

In Windmill, open the instance settings, enable Keycloak under SSO and enter the realm URL, for
example `https://keycloak.example.com/realms/main`, with the client ID and secret. Set the
allowed domains as well.

The first login creates the account and binds it to the Keycloak user, not to the email address.
An existing password account is not linked unless `require_preexisting_user_for_oauth` is on.

### Groups

The instance setting "SSO groups claim" names the claim of the ID token that lists a user's groups.
Every login then updates the user's membership in the instance groups that have an "IdP group".
The IdP group has to be spelled exactly like the value in the claim.

- Instance groups without an IdP group are never changed by a login.
- A login without the claim removes the user from all linked groups, because Keycloak leaves the
  claim out for a user without groups.
- A change in Keycloak takes effect at the next login. It does not end a running session.

A workspace admin chooses under "Auto-add members" which instance groups have access and with which
role. Members are added and removed with their groups. Removing someone from a workspace also deletes
their drafts there. Members added by hand are never touched.

An account that already goes by different usernames in several workspaces cannot be added through a
group. The server logs a warning. Give it one username in the instance settings first.

## Container images

`.github/workflows/images.yml` builds two images on every push to `main` and publishes them on
`ghcr.io/acul021` with the tags `latest`, the Windmill version and `sha-<commit>`.

- `windmill` is the server and the worker.
- `windmill-extra` has the language servers for the script editor. Upstream builds it on its
  enterprise image, we build it on our own.

The workflow compiles the frontend and the binaries in jobs of their own and hands them to the
`Dockerfile`. Its Rust jobs repeat packages and commands from the `Dockerfile`, so compare the two
after an upstream update. Branches named `ci-*` build and test the images without publishing them.

`docker buildx bake -f fork/docker-bake.hcl` builds the same images locally. The `Dockerfile` has
two extra build arguments, so that the build fits on a GitHub runner.

## Before going live

A new instance has the account `admin@windmill.dev` with the password `changeme`, and the open
source code cannot change passwords. So before anyone else can reach the instance:

1. Sign in once through Keycloak.
2. As `admin@windmill.dev`, make your own account a superadmin.
3. Turn on the instance setting that disables password logins, and check that the old one fails.

Do not build with the feature `no_auth` and do not set `NO_AUTH`. Both turn the login off.
The AGPL also requires that users of the instance can get this source code.

## Checks

```bash
(cd fork && node --test && ~/.cache/windmill-strip-venv/bin/python -m unittest)
(cd backend && SQLX_OFFLINE=true cargo test -p windmill-api --lib --features oauth2 fork_sso)
(cd frontend && npm run generate-backend-client && npm run check -- --threshold error)
```

`fork/e2e/test_sso.py` signs in through a real Keycloak and tries the known attacks. It needs an
empty database, Keycloak with `fork/e2e/realm.json` on port 18080 and the server on port 18000:

```bash
docker run --rm -p 127.0.0.1:18080:8080 \
  -e KC_BOOTSTRAP_ADMIN_USERNAME=admin -e KC_BOOTSTRAP_ADMIN_PASSWORD=admin -v "$PWD/fork/e2e:/opt/keycloak/data/import:ro" \
  quay.io/keycloak/keycloak:26.4 start-dev --import-realm
python3 fork/e2e/test_sso.py http://localhost:18000
```
