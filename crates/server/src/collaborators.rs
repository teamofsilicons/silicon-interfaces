use super::*;
pub fn routes() -> Router<App> {
    Router::new()
        .route("/v1/people", get(people))
        .route("/v1/interfaces/{id}/invites", get(list).post(invite))
        .route("/v1/invites/{id}/accept", post(accept))
        .route("/v1/invites/{id}/decline", post(decline))
        .route("/v1/interfaces/{id}/leave", post(leave))
}
async fn list(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    owned(&app, &id, &a).await?;
    let rows=sqlx::query("SELECT id,target,status,created_at::text FROM invitations WHERE interface_id=$1 ORDER BY created_at DESC").bind(id).fetch_all(&app.db).await?;
    Ok(Json(
        json!({"invites":rows.iter().map(|r|json!({"id":r.get::<Uuid,_>("id"),"target":app.config.current_links(r.get("target")),"status":r.get::<String,_>("status"),"created_at":r.get::<String,_>("created_at")})).collect::<Vec<_>>()}),
    ))
}
async fn invite(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let key = request_key(&headers)?;
    let hash = request_hash("invite", &id, &b)?;
    {
        let mut tx = app.db.begin().await?;
        lock_key(&mut tx, &a.uuid, &key).await?;
        let (i, _) = locked(&app, &mut tx, &id).await?;
        if !i.permits(&a, Permission::Manage) {
            return Err(Error::forbidden());
        }
        if let Some(response) = receipt(&app, &mut tx, &a.uuid, &key, &hash).await? {
            tx.commit().await?;
            return Ok(Json(response));
        }
        tx.commit().await?;
    }
    let target = field(&b, "target")?;
    let (target_id, profile) = if let Some(org) = target.strip_prefix("org:") {
        let base = app.config.organizations_url.as_deref().ok_or_else(|| {
            Error::new(
                503,
                "organizations_unavailable",
                "Organizations is unavailable.",
            )
        })?;
        let publisher = silicon_publishing_policy::lookup_publisher(
            base,
            &a.app_audience,
            bearer(&headers).unwrap_or_default(),
            org,
        )
        .await
        .map_err(|e| Error::new(503, "organizations_unavailable", e))?
        .ok_or_else(|| Error::invalid("Choose an existing organization ID."))?;
        (
            target.to_owned(),
            json!({"organization_id":publisher.org_id,"id":target,"display_name":publisher.name}),
        )
    } else {
        if !target.starts_with("c:")
            && !target.starts_with("si:")
            && Uuid::parse_str(target).is_err()
        {
            return Err(Error::invalid(
                "Enter a Carbon, Silicon or organization ID.",
            ));
        }
        let encoded = url::form_urlencoded::byte_serialize(target.as_bytes()).collect::<String>();
        let account: Account = serde_json::from_value(
            internal(
                &app,
                reqwest::Method::GET,
                &format!("/accounts/{encoded}"),
                None,
                None,
            )
            .await?,
        )?;
        (account.uuid.clone(), serde_json::to_value(account)?)
    };
    let mut tx = app.db.begin().await?;
    lock_key(&mut tx, &a.uuid, &key).await?;
    let (i, pending) = locked(&app, &mut tx, &id).await?;
    if !i.permits(&a, Permission::Manage) {
        return Err(Error::forbidden());
    }
    if let Some(response) = receipt(&app, &mut tx, &a.uuid, &key, &hash).await? {
        tx.commit().await?;
        return Ok(Json(response));
    }
    if pending {
        return Err(Error::conflict("Finish the pending interface save first."));
    }
    if i.is_creator(&target_id)
        || target_id.strip_prefix("org:").is_some_and(|org| {
            i.organization_id.as_deref() == Some(org)
                || i.author_organizations.iter().any(|o| o == org)
        })
    {
        return Err(Error::conflict("This account is already a creator."));
    }
    let invite_id:Uuid=sqlx::query_scalar("INSERT INTO invitations(id,interface_id,inviter_uuid,target_uuid,target) VALUES($1,$2,$3,$4,$5) ON CONFLICT(interface_id,target_uuid) DO UPDATE SET id=EXCLUDED.id,status='pending',inviter_uuid=EXCLUDED.inviter_uuid,target=EXCLUDED.target,created_at=now() WHERE invitations.status <> 'pending' RETURNING id").bind(Uuid::new_v4()).bind(&id).bind(&a.uuid).bind(&target_id).bind(&profile).fetch_optional(&mut *tx).await?.ok_or_else(||Error::conflict("An invitation is already pending."))?;
    event(
        &mut tx,
        &id,
        &a.uuid,
        "creator_invited",
        json!({"invite_id":invite_id,"target_uuid":target_id}),
    )
    .await?;
    let response =
        json!({"invite":{"id":invite_id,"interface_id":id,"target":profile,"status":"pending"}});
    save_receipt(&mut tx, &a.uuid, &key, &hash, &response).await?;
    tx.commit().await?;
    Ok(Json(response))
}

fn request_hash(action: &str, target: &str, body: &Value) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(
            &json!({"action":action,"target":target,"body":body})
        )?)
    ))
}

async fn lock_key(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor: &str,
    key: &str,
) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("interfaces-collaboration:{actor}:{key}"))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

fn checked_receipt(row: Option<sqlx::postgres::PgRow>, hash: &str) -> Result<Option<Value>> {
    match row {
        None => Ok(None),
        Some(row) if row.get::<String, _>("request_hash") == hash => Ok(Some(row.get("response"))),
        Some(_) => Err(Error::conflict(
            "This Idempotency-Key was used for a different collaboration operation.",
        )),
    }
}

async fn receipt(
    app: &App,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor: &str,
    key: &str,
    hash: &str,
) -> Result<Option<Value>> {
    let row = sqlx::query(
        "SELECT request_hash,response FROM collaboration_receipts WHERE actor_uuid=$1 AND key=$2",
    )
    .bind(actor)
    .bind(key)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(checked_receipt(row, hash)?.map(|saved| app.config.current_links(saved)))
}

async fn save_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor: &str,
    key: &str,
    hash: &str,
    response: &Value,
) -> Result<()> {
    sqlx::query("INSERT INTO collaboration_receipts(actor_uuid,key,request_hash,response) VALUES($1,$2,$3,$4)")
        .bind(actor).bind(key).bind(hash).bind(response).execute(&mut **tx).await?;
    Ok(())
}
async fn locked(
    app: &App,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: &str,
) -> Result<(Interface, bool)> {
    let row = sqlx::query(
        "SELECT state,pending_operation FROM interfaces WHERE interface_id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(Error::missing)?;
    Ok((
        app.config.interface(row.get("state"))?,
        row.get::<Option<Uuid>, _>("pending_operation").is_some(),
    ))
}
async fn event(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: &str,
    actor: &str,
    action: &str,
    detail: Value,
) -> Result<()> {
    sqlx::query("INSERT INTO events(interface_id,actor_uuid,action,detail) VALUES($1,$2,$3,$4)")
        .bind(id)
        .bind(actor)
        .bind(action)
        .bind(detail)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
async fn save(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, i: &mut Interface) -> Result<()> {
    i.revision += 1;
    sqlx::query(
        "UPDATE interfaces SET state=$2,revision=$3,updated_at=now() WHERE interface_id=$1",
    )
    .bind(&i.interface_id)
    .bind(serde_json::to_value(&*i)?)
    .bind(i.revision)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
async fn accept(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    answer(app, id, headers, true).await
}
async fn decline(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    answer(app, id, headers, false).await
}
async fn answer(app: App, id: String, headers: HeaderMap, accept: bool) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let key = request_key(&headers)?;
    let action = if accept { "accept" } else { "decline" };
    let hash = request_hash(action, &id, &json!({}))?;
    let invite_id = Uuid::parse_str(&id).map_err(|_| Error::missing())?;
    let mut tx = app.db.begin().await?;
    lock_key(&mut tx, &a.uuid, &key).await?;
    let interface_id: String =
        sqlx::query_scalar("SELECT interface_id FROM invitations WHERE id=$1")
            .bind(invite_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(Error::missing)?;
    let (mut i, pending) = locked(&app, &mut tx, &interface_id).await?;
    let row = sqlx::query(
        "SELECT interface_id,target_uuid,status FROM invitations WHERE id=$1 FOR UPDATE",
    )
    .bind(invite_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(Error::missing)?;
    let target_id: String = row.get("target_uuid");
    let organization = target_id.strip_prefix("org:");
    if !organization.map_or_else(
        || target_id == a.uuid,
        |org| a.publishing.can_answer(org, ResourceKind::Interfaces),
    ) {
        return Err(Error::forbidden());
    }
    if i.deleted_at.is_some() {
        return Err(Error::missing());
    }
    if let Some(response) = receipt(&app, &mut tx, &a.uuid, &key, &hash).await? {
        tx.commit().await?;
        return Ok(Json(response));
    }
    let status = row.get::<String, _>("status");
    let desired = if accept { "accepted" } else { "declined" };
    if status == desired {
        let response = if accept {
            json!({"accepted":true})
        } else {
            json!({"declined":true})
        };
        save_receipt(&mut tx, &a.uuid, &key, &hash, &response).await?;
        tx.commit().await?;
        return Ok(Json(response));
    }
    if status != "pending" {
        return Err(Error::conflict("This invitation is no longer pending."));
    }
    if pending {
        return Err(Error::conflict(
            "An interface save is pending. Try this invitation again after it finishes.",
        ));
    }
    if accept
        && organization.is_none()
        && let Some(org) = &i.organization_id
    {
        if a.publishing.organization(org).is_none() {
            return Err(Error::forbidden());
        }
        i.organization_access
            .grants
            .extend(ResourcePolicy::for_creator(&a.uuid).grants);
    }
    if accept {
        if let Some(org) = organization {
            if !i.author_organizations.iter().any(|o| o == org) {
                i.author_organizations.push(org.to_owned());
            }
        } else if !i.is_creator(&a.uuid) {
            i.creators.push(a.clone());
        }
        save(&mut tx, &mut i).await?;
    }
    sqlx::query("UPDATE invitations SET status=$2 WHERE id=$1")
        .bind(invite_id)
        .bind(desired)
        .execute(&mut *tx)
        .await?;
    event(
        &mut tx,
        &interface_id,
        &a.uuid,
        if accept {
            "creator_joined"
        } else {
            "invitation_declined"
        },
        json!({"invite_id":invite_id}),
    )
    .await?;
    let response = if accept {
        json!({"accepted":true})
    } else {
        json!({"declined":true})
    };
    save_receipt(&mut tx, &a.uuid, &key, &hash, &response).await?;
    tx.commit().await?;
    Ok(Json(response))
}
async fn leave(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let key = request_key(&headers)?;
    let hash = request_hash("leave", &id, &b)?;
    let mut tx = app.db.begin().await?;
    lock_key(&mut tx, &a.uuid, &key).await?;
    if let Some(response) = receipt(&app, &mut tx, &a.uuid, &key, &hash).await? {
        tx.commit().await?;
        return Ok(Json(response));
    }
    let (mut i, pending) = locked(&app, &mut tx, &id).await?;
    if !i.is_creator(&a.uuid) || !i.permits(&a, Permission::Read) {
        return Err(Error::forbidden());
    }
    registry::check_revision(&i, &b)?;
    if pending {
        return Err(Error::conflict("Finish the pending interface save first."));
    }
    if i.organization_id.is_none() && i.creators.len() == 1 {
        return Err(Error::conflict(
            "Invite another creator and wait for them to accept before leaving.",
        ));
    }
    i.creators.retain(|c| c.uuid != a.uuid);
    i.organization_access
        .grants
        .retain(|g| g.subject != Some(silicon_publishing_policy::Subject::Account(a.uuid.clone())));
    save(&mut tx, &mut i).await?;
    event(&mut tx, &id, &a.uuid, "creator_left", json!({})).await?;
    let response = json!({"left":true});
    save_receipt(&mut tx, &a.uuid, &key, &hash, &response).await?;
    tx.commit().await?;
    Ok(Json(response))
}

async fn people(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    Ok(Json(json!({"items":known(&app, &a.uuid).await?})))
}
/// Everybody with whom this person exchanged invitations, the closest first.
pub(crate) async fn known(app: &App, uuid: &str) -> Result<Vec<Value>> {
    // Count committed invitation events, not the current pending invitation row.
    // Idempotency receipts do not append events, so retries never inflate ranking.
    let rows = sqlx::query(
        "WITH peers AS (
          SELECT CASE WHEN actor_uuid=$1 THEN detail->>'target_uuid' ELSE actor_uuid END peer,
           count(*) FILTER(WHERE actor_uuid=$1)::bigint sent,
           count(*) FILTER(WHERE detail->>'target_uuid'=$1)::bigint received,
           max(created_at) last_invited_at
          FROM events
          WHERE action='creator_invited' AND (actor_uuid=$1 OR detail->>'target_uuid'=$1)
           AND detail->>'target_uuid' IS NOT NULL AND detail->>'target_uuid' NOT LIKE 'org:%'
          GROUP BY peer ORDER BY 2*count(*) FILTER(WHERE actor_uuid=$1)+count(*) FILTER(WHERE detail->>'target_uuid'=$1) DESC,max(created_at) DESC
          LIMIT 1000
         )
         SELECT peer,sent,received,last_invited_at::text,COALESCE(
          (SELECT target FROM invitations WHERE target_uuid=peer ORDER BY created_at DESC LIMIT 1),
          (SELECT c FROM interfaces i CROSS JOIN LATERAL jsonb_array_elements(i.state->'creators') c
           WHERE i.state->'creators' @> jsonb_build_array(jsonb_build_object('uuid',peer)) AND c->>'uuid'=peer LIMIT 1),
          '{}') profile
         FROM peers WHERE peer<>$1 ORDER BY 2*sent+received DESC,peers.last_invited_at DESC",
    )
    .bind(uuid)
    .fetch_all(&app.db)
    .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let profile = app.config.current_links(row.get("profile"));
            json!({"uuid":row.get::<String,_>("peer"),"id":profile["id"],"display_name":profile["display_name"],"pfp_url":profile["pfp_url"],"sent":row.get::<i64,_>("sent"),"received":row.get::<i64,_>("received"),"last_invited_at":row.get::<String,_>("last_invited_at")})
        })
        .collect())
}
