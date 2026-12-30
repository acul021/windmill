/*
 * This file is not part of upstream Windmill. It is licensed under the AGPLv3 License,
 * see LICENSE-AGPL for a copy of the license.
 */

//! Sign-in through Keycloak with OpenID Connect: authorization code flow with PKCE, `state`
//! and `nonce`. The `openidconnect` crate validates the ID token (signature, issuer,
//! audience, expiry, nonce).
//!
//! An account is bound to the issuer and subject of its first SSO login in `fork_sso_identity`.
//! The email address is only used to find the account for that first login, and only when
//! Keycloak marks it as verified.
//!
//! With the setting `sso_groups_claim`, every login also updates the account's instance groups.
//! Only groups linked to an IdP group (`instance_group.external_id`) take part.

use std::collections::HashMap;

use axum::{
    extract::Path,
    response::Redirect,
    routing::{get, post},
    Extension, Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use openidconnect::{
    core::{CoreAuthenticationFlow, CoreClient, CoreJwsSigningAlgorithm, CoreProviderMetadata},
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, Nonce, PkceCodeChallenge,
    PkceCodeVerifier, RedirectUrl, Scope, TokenResponse,
};
use serde::{Deserialize, Serialize};
use tower_cookies::{
    cookie::{time::Duration, SameSite},
    Cookie, Cookies,
};
use windmill_api_groups::groups::{apply_instance_role, compute_effective_instance_role};
use windmill_api_workspaces::fork_group_members::{ensure_instance_username, sync_group_members};
use windmill_audit::{audit_oss::audit_log, ActionKind};
use windmill_common::{
    audit::AuditAuthor,
    error::{Error, JsonResult, Result},
    global_settings::{
        load_value_from_global_settings, AUTO_LOGIN_PROVIDER_SETTING, SSO_GROUPS_CLAIM_SETTING,
    },
    oauth2::REQUIRE_PREEXISTING_USER_FOR_OAUTH,
    users::{refuse_reserved_email, PENDING_OAUTH_LOGIN_TYPE},
    BASE_URL,
};
use windmill_oauth::{
    build_basic_client, set_sso_logout_cookie, AllClients, ClientWithScopes, OAuthClient,
    SsoLogout, IS_SECURE, OAUTH_CLIENTS,
};

use crate::db::DB;

const KEYCLOAK_AUTH_SUFFIX: &str = "/protocol/openid-connect/auth";
const FLOW_COOKIE: &str = "wm_sso_flow";
const FLOW_COOKIE_PATH: &str = "/api/oauth/login_callback";
const FLOW_MINUTES: i64 = 10;

lazy_static::lazy_static! {
    static ref HTTP: reqwest::Client = reqwest::Client::builder()
        .user_agent("windmill/sso")
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        // An identity provider answers these requests itself. Following a redirect would let it
        // point the server at an internal address.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("SSO HTTP client");
}

pub fn routes() -> Router {
    Router::new()
        .route("/login/{client}", get(login))
        .route("/login_callback/{client}", post(login_callback))
        .route("/list_logins", get(list_logins))
}

/// The realm URL of a Keycloak login entry, which is also its issuer.
fn keycloak_issuer(entry: &OAuthClient) -> Option<String> {
    let auth_url = &entry.login_config.as_ref()?.auth_url;
    let issuer = auth_url.strip_suffix(KEYCLOAK_AUTH_SUFFIX)?;
    (!issuer.is_empty() && !entry.id.is_empty() && !entry.secret.is_empty())
        .then(|| issuer.to_string())
}

/// The login clients of the instance's `oauths` setting. Only Keycloak entries are supported.
pub fn build_clients(base_url: &str, entries: Option<HashMap<String, OAuthClient>>) -> AllClients {
    let mut logins = HashMap::new();
    for (name, entry) in entries.unwrap_or_default() {
        let Some(login_config) = entry.login_config.clone() else {
            continue;
        };
        if keycloak_issuer(&entry).is_none() {
            tracing::warn!("Ignoring SSO provider {name}: this build only supports Keycloak");
            continue;
        }
        let token_url = login_config.token_url.clone();
        match build_basic_client(
            name.clone(),
            login_config.clone(),
            entry.clone(),
            true,
            base_url,
            None,
        ) {
            Ok((_, client)) => {
                logins.insert(
                    name,
                    ClientWithScopes {
                        display_name: entry.display_name,
                        client,
                        scopes: vec![],
                        extra_params: None,
                        extra_params_callback: None,
                        allowed_domains: entry.allowed_domains,
                        userinfo_url: login_config.userinfo_url,
                        connect_fields: None,
                        grant_types: vec!["authorization_code".to_string()],
                        token_response_path: None,
                        token_url,
                        has_shared_credentials: false,
                        shares_client_credentials: false,
                        pkce: true,
                        sso_logout: entry
                            .logout_url
                            .map(|url| SsoLogout { url, client_id: entry.id }),
                        entra_tenancy: None,
                    },
                );
            }
            Err(e) => tracing::error!("Ignoring SSO provider {name}: {e}"),
        }
    }
    AllClients { logins, connects: HashMap::new(), slack: None, slack_signing_secret: None }
}

#[derive(Serialize)]
struct LoginOption {
    r#type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

#[derive(Serialize)]
struct Logins {
    oauth: Vec<LoginOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    auto_login: Option<String>,
}

async fn list_logins(Extension(db): Extension<DB>) -> JsonResult<Logins> {
    let clients = OAUTH_CLIENTS.load();
    let mut oauth: Vec<_> = clients
        .logins
        .iter()
        .map(|(name, c)| LoginOption { r#type: name.clone(), display_name: c.display_name.clone() })
        .collect();
    oauth.sort_by(|a, b| a.r#type.cmp(&b.r#type));
    let auto_login = load_value_from_global_settings(&db, AUTO_LOGIN_PROVIDER_SETTING)
        .await?
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|name| clients.logins.contains_key(name));
    Ok(Json(Logins { oauth, auto_login }))
}

/// What the browser keeps between the redirect to Keycloak and the callback.
#[derive(Serialize, Deserialize)]
struct Flow {
    client: String,
    state: String,
    nonce: String,
    verifier: String,
}

impl Flow {
    fn cookie(value: String) -> Cookie<'static> {
        let mut cookie = Cookie::new(FLOW_COOKIE, value);
        cookie.set_path(FLOW_COOKIE_PATH);
        cookie.set_http_only(true);
        cookie.set_secure(IS_SECURE.load(std::sync::atomic::Ordering::Relaxed));
        cookie.set_same_site(Some(SameSite::Lax));
        cookie
    }

    fn store(&self, cookies: &Cookies) -> Result<()> {
        let json = serde_json::to_vec(self).map_err(|e| Error::internal_err(e.to_string()))?;
        let mut cookie = Self::cookie(URL_SAFE_NO_PAD.encode(json));
        cookie.set_max_age(Duration::minutes(FLOW_MINUTES));
        cookies.add(cookie);
        Ok(())
    }

    /// Reads the flow and deletes its cookie, so that each one is used at most once.
    fn take(cookies: &Cookies) -> Option<Self> {
        let value = cookies.get(FLOW_COOKIE)?.value().to_string();
        cookies.remove(Self::cookie(String::new()));
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(value).ok()?).ok()
    }

    fn matches(&self, client: &str, state: &str) -> bool {
        !self.state.is_empty() && self.client == client && self.state == state
    }
}

async fn http_call(
    request: openidconnect::HttpRequest,
) -> std::result::Result<openidconnect::HttpResponse, std::io::Error> {
    let (parts, body) = request.into_parts();
    let response = HTTP
        .request(parts.method, parts.uri.to_string())
        .headers(parts.headers)
        .body(body)
        .send()
        .await
        .map_err(std::io::Error::other)?;
    let mut out = openidconnect::http::Response::new(Vec::new());
    *out.status_mut() = response.status();
    *out.headers_mut() = response.headers().clone();
    *out.body_mut() = response
        .bytes()
        .await
        .map_err(std::io::Error::other)?
        .to_vec();
    Ok(out)
}

struct Provider {
    issuer: String,
    metadata: CoreProviderMetadata,
    entry: OAuthClient,
    redirect: RedirectUrl,
}

/// Builds the OIDC client. A macro because the type of a configured client is unwieldy.
macro_rules! oidc_client {
    ($provider:expr) => {
        CoreClient::from_provider_metadata(
            $provider.metadata.clone(),
            ClientId::new($provider.entry.id.clone()),
            Some(ClientSecret::new($provider.entry.secret.clone())),
        )
        .set_redirect_uri($provider.redirect.clone())
    };
}

async fn load_provider(db: &DB, name: &str) -> Result<Provider> {
    let unknown = || Error::BadRequest(format!("There is no SSO provider named {name}"));
    if !OAUTH_CLIENTS.load().logins.contains_key(name) {
        return Err(unknown());
    }
    let entry =
        load_value_from_global_settings(db, windmill_common::global_settings::OAUTH_SETTING)
            .await?
            .and_then(|v| v.get(name).cloned())
            .and_then(|v| serde_json::from_value::<OAuthClient>(v).ok())
            .ok_or_else(unknown)?;
    let issuer = keycloak_issuer(&entry).ok_or_else(unknown)?;
    let issuer_url = IssuerUrl::new(issuer.clone())
        .map_err(|e| Error::BadConfig(format!("Invalid realm URL of {name}: {e}")))?;
    // Discovery also checks that the document names this issuer.
    let metadata = CoreProviderMetadata::discover_async(issuer_url, &http_call)
        .await
        .map_err(|e| {
            tracing::error!("SSO discovery for {name} failed: {e:?}");
            Error::internal_err(format!("Could not reach the SSO provider {name}"))
        })?;
    let redirect = RedirectUrl::new(format!(
        "{}/user/login_callback/{name}",
        BASE_URL.load().trim_end_matches('/')
    ))
    .map_err(|e| Error::BadConfig(format!("Invalid base URL: {e}")))?;
    Ok(Provider { issuer, metadata, entry, redirect })
}

async fn login(
    Path(client): Path<String>,
    Extension(db): Extension<DB>,
    cookies: Cookies,
) -> Result<Redirect> {
    let provider = load_provider(&db, &client).await?;
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let oidc = oidc_client!(provider);
    let (url, state, nonce) = oidc
        .authorize_url(
            CoreAuthenticationFlow::AuthorizationCode,
            CsrfToken::new_random,
            Nonce::new_random,
        )
        .add_scope(Scope::new("email".to_string()))
        .add_scope(Scope::new("profile".to_string()))
        .set_pkce_challenge(challenge)
        .url();
    Flow {
        client,
        state: state.secret().clone(),
        nonce: nonce.secret().clone(),
        verifier: verifier.secret().clone(),
    }
    .store(&cookies)?;
    Ok(Redirect::to(url.as_str()))
}

#[derive(Deserialize)]
struct Callback {
    code: String,
    state: String,
}

/// Who Keycloak says is signing in.
#[derive(Debug, Clone)]
struct Identity {
    issuer: String,
    subject: String,
    email: String,
    name: Option<String>,
    /// Their groups at the identity provider. `None` when groups are not synced.
    groups: Option<Vec<String>>,
}

async fn login_callback(
    Path(client): Path<String>,
    Extension(db): Extension<DB>,
    cookies: Cookies,
    Json(callback): Json<Callback>,
) -> Result<String> {
    let flow = Flow::take(&cookies)
        .filter(|f| f.matches(&client, &callback.state))
        .ok_or_else(|| {
            Error::BadRequest("This sign-in has expired, please start it again".to_string())
        })?;
    let provider = load_provider(&db, &client).await?;
    let refused = |detail: String| {
        tracing::warn!("SSO login through {client} refused: {detail}");
        Error::BadRequest(format!("{client} did not confirm this sign-in"))
    };

    let oidc = oidc_client!(provider);
    let tokens = oidc
        .exchange_code(AuthorizationCode::new(callback.code))
        .map_err(|e| Error::BadConfig(format!("{client} has no token endpoint: {e}")))?
        .set_pkce_verifier(PkceCodeVerifier::new(flow.verifier))
        .request_async(&http_call)
        .await
        .map_err(|e| refused(format!("token request: {e:?}")))?;
    let id_token = tokens
        .id_token()
        .ok_or_else(|| refused("no ID token in the response".to_string()))?;
    let verifier = oidc.id_token_verifier().set_allowed_algs([
        CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
        CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha384,
        CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha512,
        CoreJwsSigningAlgorithm::RsaSsaPssSha256,
        CoreJwsSigningAlgorithm::EcdsaP256Sha256,
        CoreJwsSigningAlgorithm::EcdsaP384Sha384,
        CoreJwsSigningAlgorithm::EdDsa,
    ]);
    let claims = id_token
        .claims(&verifier, &Nonce::new(flow.nonce))
        .map_err(|e| refused(format!("ID token: {e}")))?;

    let email = verified_email(
        claims.email().map(|e| e.as_str()),
        claims.email_verified(),
        provider.entry.allowed_domains.as_deref(),
    )?;
    let groups = load_value_from_global_settings(&db, SSO_GROUPS_CLAIM_SETTING)
        .await?
        .and_then(|v| v.as_str().map(|s| s.trim().to_string()))
        .filter(|claim| !claim.is_empty())
        .map(|claim| groups_in(&id_token.to_string(), &claim))
        .transpose()?;
    let identity = Identity {
        issuer: provider.issuer.clone(),
        subject: claims.subject().to_string(),
        email,
        name: claims
            .name()
            .and_then(|n| n.get(None))
            .map(|n| n.to_string()),
        groups,
    };
    sign_in(&db, &client, &identity, &id_token.to_string(), cookies).await?;
    Ok("Successfully logged in".to_string())
}

/// The values of `claim` in an ID token whose signature has been checked. Keycloak leaves the
/// claim out for someone without groups, so a missing claim means no groups.
fn groups_in(verified_id_token: &str, claim: &str) -> Result<Vec<String>> {
    let unreadable = || Error::internal_err("Could not read the groups of the ID token");
    let payload = verified_id_token.split('.').nth(1).ok_or_else(unreadable)?;
    let payload = URL_SAFE_NO_PAD.decode(payload).map_err(|_| unreadable())?;
    let claims: serde_json::Value =
        serde_json::from_slice(&payload).map_err(|_| unreadable())?;
    match claims.get(claim) {
        None | Some(serde_json::Value::Null) => Ok(vec![]),
        Some(serde_json::Value::String(group)) => Ok(vec![group.clone()]),
        Some(groups) => serde_json::from_value(groups.clone())
            .map_err(|_| Error::BadConfig(format!("The claim {claim} is not a list of groups"))),
    }
}

/// Makes the linked instance groups of `email` match `groups`. `linked` are the names and IdP
/// groups of all linked instance groups, whose rows the caller has locked.
async fn sync_groups(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    email: &str,
    groups: &[String],
    linked: &[(String, String)],
) -> Result<()> {
    let (join, leave): (Vec<_>, Vec<_>) =
        linked.iter().partition(|(_, external_id)| groups.contains(external_id));
    let names = |l: Vec<&(String, String)>| l.into_iter().map(|g| g.0.clone()).collect::<Vec<_>>();
    let left: Vec<String> = sqlx::query_scalar(
        "DELETE FROM email_to_igroup WHERE email = $1 AND igroup = ANY($2) RETURNING igroup",
    )
    .bind(email)
    .bind(names(leave))
    .fetch_all(&mut **tx)
    .await?;
    let joined: Vec<String> = sqlx::query_scalar(
        "INSERT INTO email_to_igroup (email, igroup) SELECT $1, unnest($2::text[])
         ON CONFLICT DO NOTHING RETURNING igroup",
    )
    .bind(email)
    .bind(names(join))
    .fetch_all(&mut **tx)
    .await?;
    for (operation, group) in left
        .iter()
        .map(|g| ("igroup.removeuser", g))
        .chain(joined.iter().map(|g| ("igroup.adduser", g)))
    {
        audit_log(
            &mut **tx,
            &author(email, None),
            operation,
            ActionKind::Update,
            "global",
            Some(group),
            Some([("email", email)].into()),
        )
        .await?;
    }
    let role = compute_effective_instance_role(email, tx).await?;
    apply_instance_role(email, role.as_deref(), tx).await
}

fn verified_email(
    email: Option<&str>,
    verified: Option<bool>,
    allowed_domains: Option<&[String]>,
) -> Result<String> {
    let email = email
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .ok_or_else(|| Error::BadRequest("Your SSO account has no email address".to_string()))?;
    let domain = match email.rsplit_once('@') {
        Some((local, domain)) if !local.is_empty() && !domain.is_empty() => domain,
        _ => {
            return Err(Error::BadRequest(
                "Your SSO account has an invalid email address".to_string(),
            ))
        }
    };
    if verified != Some(true) {
        return Err(Error::BadRequest(
            "The email address of your SSO account is not verified".to_string(),
        ));
    }
    let allowed: Vec<_> = allowed_domains
        .unwrap_or_default()
        .iter()
        .map(|d| d.trim().trim_start_matches('@').to_lowercase())
        .filter(|d| !d.is_empty())
        .collect();
    // The whole domain has to match: `example.com` must not admit `notexample.com`.
    if !allowed.is_empty() && !allowed.iter().any(|d| d == domain) {
        return Err(Error::BadRequest(format!(
            "Accounts at {domain} may not sign in here"
        )));
    }
    refuse_reserved_email(&email)?;
    Ok(email)
}

#[derive(Debug, PartialEq)]
enum FirstLogin {
    Create,
    Link,
}

/// What the first login of an SSO identity does with its email address.
fn first_login(
    login_type: Option<&str>,
    linked_to_other_subject: bool,
    client: &str,
    require_preexisting: bool,
) -> Result<FirstLogin> {
    match login_type {
        _ if linked_to_other_subject => Err(Error::BadRequest(
            "An account with this email address belongs to another SSO user".to_string(),
        )),
        None if require_preexisting => Err(Error::BadRequest(
            "There is no account for this email address. Ask an administrator to create one"
                .to_string(),
        )),
        None => Ok(FirstLogin::Create),
        Some(t) if t == client || t == PENDING_OAUTH_LOGIN_TYPE || require_preexisting => {
            Ok(FirstLogin::Link)
        }
        Some(_) => Err(Error::BadRequest(
            "An account with this email address exists with a different login type".to_string(),
        )),
    }
}

async fn sign_in(
    db: &DB,
    client: &str,
    identity: &Identity,
    id_token: &str,
    cookies: Cookies,
) -> Result<()> {
    let mut tx = db.begin().await?;
    // Before the account's row, the order in which changes of a group lock them.
    let linked: Vec<(String, String)> = match identity.groups {
        Some(_) => {
            sqlx::query_as(
                "SELECT name, external_id FROM instance_group WHERE external_id IS NOT NULL
                 ORDER BY name FOR SHARE",
            )
            .fetch_all(&mut *tx)
            .await?
        }
        None => vec![],
    };
    let known: Option<String> = sqlx::query_scalar(
        "SELECT email FROM fork_sso_identity WHERE issuer = $1 AND subject = $2",
    )
    .bind(&identity.issuer)
    .bind(&identity.subject)
    .fetch_optional(&mut *tx)
    .await?;

    let email = match known {
        Some(email) => email,
        None => {
            // The row lock makes two first logins for one address wait for each other.
            let login_type: Option<String> =
                sqlx::query_scalar("SELECT login_type FROM password WHERE email = $1 FOR UPDATE")
                    .bind(&identity.email)
                    .fetch_optional(&mut *tx)
                    .await?;
            let taken: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM fork_sso_identity WHERE issuer = $1 AND email = $2)",
            )
            .bind(&identity.issuer)
            .bind(&identity.email)
            .fetch_one(&mut *tx)
            .await?;
            let action = first_login(
                login_type.as_deref(),
                taken,
                client,
                REQUIRE_PREEXISTING_USER_FOR_OAUTH.load(std::sync::atomic::Ordering::Relaxed),
            )?;
            match action {
                FirstLogin::Create => {
                    sqlx::query(
                        "INSERT INTO password (email, login_type, verified, name) \
                         VALUES ($1, $2, true, $3)",
                    )
                    .bind(&identity.email)
                    .bind(client)
                    .bind(&identity.name)
                    .execute(&mut *tx)
                    .await?;
                    audit(&mut tx, &identity.email, "users.create", None).await?;
                }
                FirstLogin::Link if login_type.as_deref() == Some(PENDING_OAUTH_LOGIN_TYPE) => {
                    sqlx::query(
                        "UPDATE password SET login_type = $2, password_hash = NULL, \
                         verified = true WHERE email = $1",
                    )
                    .bind(&identity.email)
                    .bind(client)
                    .execute(&mut *tx)
                    .await?;
                }
                FirstLogin::Link => {}
            }
            sqlx::query(
                "INSERT INTO fork_sso_identity (issuer, subject, email) VALUES ($1, $2, $3)",
            )
            .bind(&identity.issuer)
            .bind(&identity.subject)
            .bind(&identity.email)
            .execute(&mut *tx)
            .await?;
            identity.email.clone()
        }
    };

    ensure_instance_username(&mut tx, &email).await?;
    if let Some(groups) = &identity.groups {
        sync_groups(&mut tx, &email, groups, &linked).await?;
        sync_group_members(&mut tx, None, Some(std::slice::from_ref(&email))).await?;
    }

    // After the groups, which can change it.
    let super_admin: bool =
        sqlx::query_scalar("SELECT super_admin FROM password WHERE email = $1 AND NOT disabled")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| Error::BadRequest("This account is disabled".to_string()))?;
    let token = windmill_api_users::users::create_session_token(
        &email,
        super_admin,
        None,
        false,
        &mut tx,
        cookies.clone(),
    )
    .await?;
    audit(&mut tx, &email, "users.login", Some(&token)).await?;
    tx.commit().await?;
    set_sso_logout_cookie(&cookies, client, &email, Some(id_token));
    Ok(())
}

fn author(email: &str, token_prefix: Option<String>) -> AuditAuthor {
    AuditAuthor {
        email: email.to_string(),
        username: email.to_string(),
        username_override: None,
        token_prefix,
    }
}

async fn audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    email: &str,
    operation: &'static str,
    token: Option<&str>,
) -> Result<()> {
    let prefix = token.and_then(|t| t.get(..10)).map(str::to_string);
    audit_log(
        &mut **tx,
        &author(email, prefix.clone()),
        operation,
        ActionKind::Create,
        "global",
        Some(prefix.as_deref().unwrap_or(email)),
        None,
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(auth_url: &str) -> OAuthClient {
        serde_json::from_value(serde_json::json!({
            "id": "windmill", "secret": "s", "org": "ignored",
            "login_config": { "auth_url": auth_url, "token_url": "https://kc/t" }
        }))
        .unwrap()
    }

    #[test]
    fn only_keycloak_entries_have_an_issuer() {
        let kc = entry("https://kc.example.com/realms/main/protocol/openid-connect/auth");
        assert_eq!(
            keycloak_issuer(&kc).as_deref(),
            Some("https://kc.example.com/realms/main")
        );
        assert_eq!(keycloak_issuer(&entry("https://accounts.google.com/auth")), None);
        assert_eq!(keycloak_issuer(&OAuthClient { secret: String::new(), ..kc }), None);
    }

    #[test]
    fn email_has_to_be_verified_and_in_an_allowed_domain() {
        let allowed = ["example.com".to_string(), "@Other.org".to_string()];
        let check = |email, verified| verified_email(email, verified, Some(&allowed));
        assert_eq!(check(Some(" A@Example.com "), Some(true)).unwrap(), "a@example.com");
        assert!(check(Some("a@other.org"), Some(true)).is_ok());
        assert!(check(Some("a@example.com"), Some(false)).is_err());
        assert!(check(Some("a@example.com"), None).is_err());
        assert!(check(Some("a@notexample.com"), Some(true)).is_err());
        assert!(check(Some("a@example.com@evil.org"), Some(true)).is_err());
        assert!(check(Some("@example.com"), Some(true)).is_err());
        assert!(check(None, Some(true)).is_err());
        assert!(verified_email(Some("a@any.net"), Some(true), None).is_ok());
    }

    #[test]
    fn first_login_never_takes_over_a_foreign_account() {
        let go = |t, taken, pre| first_login(t, taken, "keycloak", pre).ok();
        assert_eq!(go(None, false, false), Some(FirstLogin::Create));
        assert_eq!(go(None, false, true), None);
        assert_eq!(go(Some("keycloak"), false, false), Some(FirstLogin::Link));
        assert_eq!(go(Some(PENDING_OAUTH_LOGIN_TYPE), false, false), Some(FirstLogin::Link));
        assert_eq!(go(Some("password"), false, false), None);
        assert_eq!(go(Some("password"), false, true), Some(FirstLogin::Link));
        assert_eq!(go(Some("keycloak"), true, false), None);
        assert_eq!(go(Some("password"), true, true), None);
    }

    #[test]
    fn groups_come_from_the_named_claim() {
        let read = |claims: serde_json::Value, claim| {
            let token = format!("h.{}.s", URL_SAFE_NO_PAD.encode(claims.to_string()));
            groups_in(&token, claim).ok()
        };
        let list = |l: &[&str]| Some(l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let both = serde_json::json!({ "groups": ["a", "b"] });
        assert_eq!(read(both.clone(), "groups"), list(&["a", "b"]));
        assert_eq!(read(both, "roles"), list(&[]));
        assert_eq!(read(serde_json::json!({ "groups": null }), "groups"), list(&[]));
        assert_eq!(read(serde_json::json!({ "groups": "a" }), "groups"), list(&["a"]));
        assert_eq!(read(serde_json::json!({ "groups": [1] }), "groups"), None);
        assert_eq!(read(serde_json::json!({ "groups": { "a": true } }), "groups"), None);
        assert!(groups_in("broken", "groups").is_err());
    }

    #[test]
    fn flow_is_bound_to_client_and_state() {
        let flow = Flow {
            client: "keycloak".into(),
            state: "s".into(),
            nonce: "n".into(),
            verifier: "v".into(),
        };
        assert!(flow.matches("keycloak", "s"));
        assert!(!flow.matches("keycloak", "other"));
        assert!(!flow.matches("other", "s"));
        assert!(!Flow { state: String::new(), ..flow }.matches("keycloak", ""));
    }
}
