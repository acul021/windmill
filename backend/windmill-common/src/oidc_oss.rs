
/*
 * Author: Ruben Fiszel
 * Copyright: Windmill Labs, Inc 2023
 * This file and its contents are licensed under the AGPLv3 License.
 * Please see the included NOTICE for copyright information and
 * LICENSE-AGPL for a copy of the license.
 */

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

#[cfg(all(feature = "openidconnect", not(feature = "private")))]
use openidconnect::AdditionalClaims;

#[cfg(all(feature = "openidconnect", not(feature = "private")))]
impl AdditionalClaims for JobClaim {}

#[cfg(all(feature = "openidconnect", not(feature = "private")))]
impl AdditionalClaims for WorkspaceClaim {}

#[cfg(all(feature = "openidconnect", not(feature = "private")))]
impl AdditionalClaims for InstanceClaim {}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct WorkspaceClaim {
    pub workspace: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct InstanceClaim {}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct JobClaim {
    pub job_id: String,
    pub path: Option<String>,
    pub flow_path: Option<String>,
    pub groups: Vec<String>,
    pub username: String,
    pub email: String,
    pub workspace: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_parent_workspace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_user_email: Option<String>,
    pub job_kind: String,
    pub deployed: bool,
    pub root_job_id: String,
    pub root_path: Option<String>,
    pub root_job_kind: String,
    pub root_trigger_kind: Option<String>,
    pub root_trigger: Option<String>,
    pub latest: bool,
    pub version: Option<String>,
    pub root_version: Option<String>,
    pub digest: Option<String>,
    pub root_digest: Option<String>,
    pub tag: String,
    pub worker_group: Option<String>,
    pub run_as_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_token_scopes: Option<Vec<String>>,
    pub jti: String,
}

lazy_static::lazy_static! {
    static ref PRIVATE_KEY: RwLock<Option<String>> = RwLock::new(None);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OidcCaller {
    JobMint,
    S3Instance,
    S3Workspace,
    Vault,
    Sqs,
    Bedrock,
    Anthropic,
    GoogleVertex,
}

pub async fn generate_id_token<T: AdditionalClaims>(
    _caller: OidcCaller,
    _db: Option<&DB>,
    _claim: T,
    _audience: &str,
    _identifier: String,
    _email: Option<String>,
    _expires_in: Option<i64>,
) -> Result<WindmillIdToken> {
    Err(Error::internal_err(
        "Not implemented in Windmill's Open Source repository".to_string(),
    ))
}

