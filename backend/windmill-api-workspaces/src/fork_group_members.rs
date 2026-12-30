/*
 * This file is not part of upstream Windmill. It is licensed under the AGPLv3 License,
 * see LICENSE-AGPL for a copy of the license.
 */

//! Workspace membership through instance groups. A workspace lists instance groups and a role
//! for each in `workspace_settings.auto_invite`. Members of those groups get a `usr` row marked
//! `added_via.source = "instance_group"`, and lose it when no listed group has them any more.
//! Rows with any other origin are never touched.

use std::collections::{BTreeSet, HashMap};

use serde::Deserialize;
use serde_json::json;
use sqlx::{Postgres, Transaction};
pub use windmill_api_users::fork_group_lock::lock_group_changes;
use windmill_api_users::users::{delete_workspace_user_internal, set_workspace_role};
use windmill_audit::{audit_oss::audit_log, ActionKind};
use windmill_common::{
    audit::AuditAuthor,
    error::{Error, Result},
    global_settings::AUTOMATE_USERNAME_CREATION_SETTING,
    usernames::{generate_instance_wide_unique_username, get_instance_username_or_create_pending},
    users::{compute_highest_workspace_role, usr_accepts_email},
    workspaces::check_new_member_sso,
};

/// The author of changes that follow from a group rather than from someone's request.
const AUTHOR: &str = "instance_group_sync";

#[derive(Deserialize)]
pub struct InstanceGroupsConfig {
    #[serde(default)]
    pub groups: Vec<String>,
    #[serde(default)]
    pub roles: HashMap<String, String>,
}

#[derive(sqlx::FromRow)]
struct Member {
    username: String,
    is_admin: bool,
    workspace_role: Option<String>,
    operator: bool,
    added_via: Option<serde_json::Value>,
}

impl Member {
    fn group(&self) -> Option<&str> {
        let via = self.added_via.as_ref()?;
        (via.get("source")?.as_str()? == "instance_group")
            .then(|| via.get("group").and_then(|g| g.as_str()).unwrap_or_default())
    }
}

/// Makes the group members of workspaces match their instance groups.
///
/// `workspace` limits this to one workspace and `emails` to these people. Every change of a
/// group's members or of a workspace's groups has to be followed by a call in the same
/// transaction, which holds the lock of [`lock_group_changes`].
///
/// AUTHORIZATION: checks nothing, the caller has to.
pub async fn sync_group_members(
    tx: &mut Transaction<'_, Postgres>,
    workspace: Option<&str>,
    emails: Option<&[String]>,
) -> Result<()> {
    let workspaces: Vec<String> = sqlx::query_scalar(
        "SELECT w.id FROM workspace w JOIN workspace_settings ws ON ws.workspace_id = w.id
         WHERE NOT w.deleted AND w.id <> 'admins' AND ($1::text IS NULL OR w.id = $1)
           AND (jsonb_path_exists(ws.auto_invite, '$.instance_groups[*]')
                OR EXISTS (SELECT 1 FROM usr WHERE usr.workspace_id = w.id
                           AND usr.added_via->>'source' = 'instance_group'))
         ORDER BY w.id",
    )
    .bind(workspace)
    .fetch_all(&mut **tx)
    .await?;
    for w_id in workspaces {
        sync_workspace(tx, &w_id, emails).await?;
    }
    Ok(())
}

async fn sync_workspace(
    tx: &mut Transaction<'_, Postgres>,
    w_id: &str,
    emails: Option<&[String]>,
) -> Result<()> {
    let config: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT auto_invite FROM workspace_settings WHERE workspace_id = $1")
            .bind(w_id)
            .fetch_optional(&mut **tx)
            .await?
            .flatten();
    let part = |key: &str| config.as_ref().and_then(|c| c.get(key)).cloned();
    let groups: Vec<String> = part("instance_groups")
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let roles: HashMap<String, String> = part("instance_groups_roles")
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let role_order: Vec<String> = windmill_common::roles::workspace_roles_on(&mut **tx, w_id)
        .await?
        .iter()
        .map(|r| r.name.clone())
        .collect();

    let mut wanted: HashMap<String, Vec<String>> = HashMap::new();
    for (email, group) in sqlx::query_as::<_, (String, String)>(
        "SELECT email, igroup FROM email_to_igroup
         WHERE igroup = ANY($1) AND ($2::text[] IS NULL OR email = ANY($2)) ORDER BY igroup",
    )
    .bind(&groups)
    .bind(emails)
    .fetch_all(&mut **tx)
    .await?
    {
        wanted.entry(email).or_default().push(group);
    }
    let granted: Vec<String> = sqlx::query_scalar(
        "SELECT email FROM usr WHERE workspace_id = $1
         AND added_via->>'source' = 'instance_group' AND ($2::text[] IS NULL OR email = ANY($2))",
    )
    .bind(w_id)
    .bind(emails)
    .fetch_all(&mut **tx)
    .await?;

    let everyone: BTreeSet<String> = wanted.keys().cloned().chain(granted).collect();
    for email in everyone {
        // The account before the membership, the order in which an admin's removal locks them.
        sqlx::query("SELECT 1 FROM password WHERE email = $1 FOR UPDATE")
            .bind(&email)
            .execute(&mut **tx)
            .await?;
        let current: Option<Member> = sqlx::query_as(
            "SELECT username, is_admin, workspace_role, operator, added_via FROM usr
             WHERE workspace_id = $1 AND email = $2 FOR UPDATE",
        )
        .bind(w_id)
        .bind(&email)
        .fetch_optional(&mut **tx)
        .await?;
        let target = wanted
            .get(&email)
            .map(|g| compute_highest_workspace_role(g, &groups, &roles, &role_order));
        match (current, target) {
            (Some(member), None) => {
                if member.group().is_some() {
                    delete_workspace_user_internal(w_id, &member.username, &email, tx, None)
                        .await?;
                    audit(tx, w_id, "users.delete", ActionKind::Delete, &email).await?;
                }
            }
            (current, Some((group, is_admin, role))) => {
                // A role the workspace no longer has. Falling back to another one could give
                // more rights than intended.
                if !role_order.contains(&role) {
                    tracing::warn!("Group {group} has the unknown role {role} in {w_id}");
                    if current.is_some_and(|m| m.group().is_some()) {
                        revoke_role(tx, w_id, &email, &role).await?;
                    }
                    continue;
                }
                match current {
                    Some(member) => {
                        update(tx, w_id, &email, member, &group, is_admin, &role).await?
                    }
                    None => add(tx, w_id, &email, &group, is_admin, &role).await?,
                }
            }
            (None, None) => {}
        }
    }
    Ok(())
}

/// Leaves a member with a role that does not exist, which grants nothing.
async fn revoke_role(
    tx: &mut Transaction<'_, Postgres>,
    w_id: &str,
    email: &str,
    role: &str,
) -> Result<()> {
    let username: Option<String> = sqlx::query_scalar(
        "UPDATE usr SET is_admin = false, operator = true, workspace_role = $3
         WHERE workspace_id = $1 AND email = $2 AND (is_admin OR workspace_role IS DISTINCT FROM $3)
         RETURNING username",
    )
    .bind(w_id)
    .bind(email)
    .bind(role)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(username) = username {
        windmill_common::roles::invalidate_member_role_cache(w_id, &username);
        audit(tx, w_id, "users.update", ActionKind::Update, email).await?;
    }
    Ok(())
}

async fn update(
    tx: &mut Transaction<'_, Postgres>,
    w_id: &str,
    email: &str,
    member: Member,
    group: &str,
    is_admin: bool,
    role: &str,
) -> Result<()> {
    let Some(old_group) = member.group() else {
        return Ok(());
    };
    let old_role =
        windmill_common::roles::resolve_role_name(member.workspace_role.clone(), member.operator);
    if old_group == group && member.is_admin == is_admin && old_role == role {
        return Ok(());
    }
    sqlx::query(
        "UPDATE usr SET is_admin = $1, added_via = $2 WHERE workspace_id = $3 AND username = $4",
    )
    .bind(is_admin)
    .bind(json!({ "source": "instance_group", "group": group }))
    .bind(w_id)
    .bind(&member.username)
    .execute(&mut **tx)
    .await?;
    set_workspace_role(tx, w_id, &member.username, role).await?;
    audit(tx, w_id, "users.update", ActionKind::Update, email).await
}

async fn add(
    tx: &mut Transaction<'_, Postgres>,
    w_id: &str,
    email: &str,
    group: &str,
    is_admin: bool,
    role: &str,
) -> Result<()> {
    // One person who cannot join must not undo the change for everyone else.
    let username = match member_username(tx, w_id, email).await {
        Ok(username) => username,
        Err(Error::BadRequest(reason)) => {
            tracing::warn!("Group {group} could not add {email} to {w_id}: {reason}");
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    sqlx::query(
        "INSERT INTO usr (workspace_id, email, username, is_admin, operator, added_via)
         VALUES ($1, $2, $3, $4, false, $5)",
    )
    .bind(w_id)
    .bind(email)
    .bind(&username)
    .bind(is_admin)
    .bind(json!({ "source": "instance_group", "group": group }))
    .execute(&mut **tx)
    .await?;
    set_workspace_role(tx, w_id, &username, role).await?;
    sqlx::query("DELETE FROM workspace_invite WHERE workspace_id = $1 AND email = $2")
        .bind(w_id)
        .bind(email)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "INSERT INTO usr_to_group (workspace_id, usr, group_) VALUES ($1, $2, 'all')
         ON CONFLICT DO NOTHING",
    )
    .bind(w_id)
    .bind(&username)
    .execute(&mut **tx)
    .await?;
    audit(tx, w_id, "users.add_to_workspace", ActionKind::Create, email).await
}

async fn member_username(
    tx: &mut Transaction<'_, Postgres>,
    w_id: &str,
    email: &str,
) -> Result<String> {
    // `usr` has a constraint that accounts and groups do not have.
    if !usr_accepts_email(&mut **tx, email).await? {
        return Err(Error::BadRequest("the email address is not valid".to_string()));
    }
    ensure_instance_username(tx, email).await?;
    let username = if automate_usernames(tx).await? {
        get_instance_username_or_create_pending(tx, email).await?
    } else {
        generate_instance_wide_unique_username(tx, email).await?
    };
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM usr WHERE workspace_id = $1 AND username = $2)",
    )
    .bind(w_id)
    .bind(&username)
    .fetch_one(&mut **tx)
    .await?;
    if taken {
        return Err(Error::BadRequest(format!("the username {username} is taken")));
    }
    check_new_member_sso(&mut **tx, w_id, email, Some(&username)).await?;
    Ok(username)
}

async fn automate_usernames(tx: &mut Transaction<'_, Postgres>) -> Result<bool> {
    let value: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT value FROM global_settings WHERE name = $1")
            .bind(AUTOMATE_USERNAME_CREATION_SETTING)
            .fetch_optional(&mut **tx)
            .await?;
    Ok(value.and_then(|v| v.as_bool()).unwrap_or(true))
}

/// Gives an account the instance-wide username that joining a workspace needs. Does nothing if
/// it has one, if usernames are chosen by hand, or if it already goes by several names.
pub async fn ensure_instance_username(
    tx: &mut Transaction<'_, Postgres>,
    email: &str,
) -> Result<()> {
    let missing: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM password WHERE email = $1 AND username IS NULL)",
    )
    .bind(email)
    .fetch_one(&mut **tx)
    .await?;
    if !missing || !automate_usernames(tx).await? {
        return Ok(());
    }
    // The name reserved when someone was added to a workspace before their first login.
    let pending: Option<String> =
        sqlx::query_scalar("DELETE FROM pending_user WHERE email = $1 RETURNING username")
            .bind(email)
            .fetch_optional(&mut **tx)
            .await?;
    let used: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT username FROM usr WHERE email = $1")
            .bind(email)
            .fetch_all(&mut **tx)
            .await?;
    let username = match (used.as_slice(), pending) {
        ([], Some(pending)) => pending,
        ([], None) => generate_instance_wide_unique_username(tx, email).await?,
        ([one], _) => {
            let conflict: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM usr WHERE username = $1 AND email <> $2
                 UNION SELECT 1 FROM password WHERE username = $1
                 UNION SELECT 1 FROM pending_user WHERE username = $1)",
            )
            .bind(one)
            .bind(email)
            .fetch_one(&mut **tx)
            .await?;
            if conflict {
                return Ok(());
            }
            one.clone()
        }
        _ => return Ok(()),
    };
    sqlx::query("UPDATE password SET username = $1 WHERE email = $2")
        .bind(username)
        .bind(email)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Stores which instance groups give access to a workspace, and applies it.
///
/// AUTHORIZATION: the caller has to be an admin of `w_id`.
pub async fn set_instance_groups(
    tx: &mut Transaction<'_, Postgres>,
    w_id: &str,
    config: &InstanceGroupsConfig,
) -> Result<()> {
    if w_id == "admins" {
        return Err(Error::BadRequest(
            "The admins workspace is reserved for superadmins".to_string(),
        ));
    }
    lock_group_changes(tx).await?;
    let known: Vec<String> =
        sqlx::query_scalar("SELECT name FROM instance_group WHERE name = ANY($1) ORDER BY name")
            .bind(&config.groups)
            .fetch_all(&mut **tx)
            .await?;
    if let Some(unknown) = config.groups.iter().find(|g| !known.contains(g)) {
        return Err(Error::BadRequest(format!("There is no instance group {unknown}")));
    }
    let roles = windmill_common::roles::workspace_roles_on(&mut **tx, w_id).await?;
    if let Some((group, role)) = config
        .roles
        .iter()
        .find(|(_, role)| *role != "admin" && !roles.iter().any(|r| r.name == **role))
    {
        return Err(Error::BadRequest(format!(
            "The role {role} of group {group} is not defined in workspace {w_id}"
        )));
    }
    let roles: HashMap<_, _> = config.roles.iter().filter(|(g, _)| known.contains(g)).collect();
    sqlx::query(
        "UPDATE workspace_settings SET auto_invite =
             CASE WHEN jsonb_typeof(auto_invite) = 'object' THEN auto_invite ELSE '{}'::jsonb END
             || $2 WHERE workspace_id = $1",
    )
    .bind(w_id)
    .bind(json!({ "instance_groups": known, "instance_groups_roles": roles }))
    .execute(&mut **tx)
    .await?;
    sync_group_members(tx, Some(w_id), None).await
}

async fn audit(
    tx: &mut Transaction<'_, Postgres>,
    w_id: &str,
    operation: &'static str,
    kind: ActionKind,
    email: &str,
) -> Result<()> {
    let author = AuditAuthor {
        email: AUTHOR.to_string(),
        username: AUTHOR.to_string(),
        username_override: None,
        token_prefix: None,
    };
    audit_log(&mut **tx, &author, operation, kind, w_id, Some(email), None).await?;
    Ok(())
}
