/*
 * This file is not part of upstream Windmill. It is licensed under the AGPLv3 License,
 * see LICENSE-AGPL for a copy of the license.
 */

use sqlx::{Postgres, Transaction};
use windmill_common::error::Result;

/// Lets one transaction at a time change instance groups, their members, the groups of a
/// workspace, or an account or workspace as a whole. Such a change locks rows in an order that
/// depends on the change, so without this two of them can deadlock or miss each other. Take it
/// first in the transaction.
pub async fn lock_group_changes(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('fork_group_members'))")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
