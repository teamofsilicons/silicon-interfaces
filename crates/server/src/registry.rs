use super::*;
const CELL_CLEANUP_AUDIENCE: &str = "internal-cells-unlink";

fn require_operation(i: &Interface, actor: &Account, action: &str) -> Result<()> {
    if action == "cells_unlink" {
        // Only the authenticated Cells bridge sets this identity. Its exact binding is checked by both services.
        return if actor.app_audience == CELL_CLEANUP_AUDIENCE {
            Ok(())
        } else {
            Err(Error::forbidden())
        };
    }
    let permission = match action {
        "create" => Permission::Create,
        "publish" | "unpublish" | "release" => Permission::Publish,
        "delete"
        | "restore"
        | "remove_organization"
        | "rotate"
        | "rotate_secret"
        | "cells_link"
        | "organization_access" => Permission::Manage,
        _ => Permission::Edit,
    };
    let lifecycle = matches!(action, "delete" | "restore");
    if i.deleted_at.is_some() && !lifecycle {
        return Err(Error::missing());
    }
    if !i.has_permission(actor, permission) {
        if let Some(error) = &actor.publishing_error
            && (i.organization_id.is_some() || !i.author_organizations.is_empty())
        {
            return Err(Error::new(503, "organizations_unavailable", error));
        }
        return Err(Error::forbidden());
    }
    Ok(())
}
async fn organization_access(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let mut i = owned(&app, &id, &a).await?;
    require_operation(&i, &a, "organization_access")?;
    let org = i
        .organization_id
        .as_deref()
        .ok_or_else(|| Error::invalid("This interface has a personal publisher."))?;
    if let Some(result) = replay(&app, &a, &headers, &id, "organization_access", &body).await? {
        return Ok(Json(result));
    }
    check_revision(&i, &body)?;
    let policy: ResourcePolicy = serde_json::from_value(body["access"].clone())?;
    policy.validate().map_err(Error::invalid)?;
    let base = app.config.organizations_url.as_deref().ok_or_else(|| {
        Error::new(
            503,
            "organizations_unavailable",
            "Organizations is not configured.",
        )
    })?;
    let response = app
        .http
        .post(format!(
            "{}/v1/integrations/{}/orgs/{org}/publishing-policy/validate",
            base.trim_end_matches('/'),
            a.app_audience
        ))
        .bearer_auth(bearer(&headers).unwrap_or_default())
        .json(&policy)
        .send()
        .await
        .map_err(|_| {
            Error::new(
                503,
                "organizations_unavailable",
                "Organizations could not validate these grants.",
            )
        })?;
    if !response.status().is_success() {
        return Err(Error::invalid(
            "Choose current members and teams in the organization.",
        ));
    }
    i.organization_access = policy;
    i.revision += 1;
    Ok(Json(
        mutate(
            &app,
            &a,
            &headers,
            &id,
            "organization_access",
            &body,
            i,
            false,
            false,
        )
        .await?,
    ))
}
pub fn routes() -> Router<App> {
    Router::new()
        .route("/v1/me", get(me))
        .route("/v1/organizations", get(organizations))
        .route("/v1/interfaces", get(list).post(create))
        .route("/v1/interfaces/availability/{id}", get(available))
        .route(
            "/v1/interfaces/{id}",
            get(show).patch(update).delete(delete_interface),
        )
        .route("/v1/interfaces/{id}/restore", post(restore_interface))
        .route(
            "/v1/interfaces/{id}/organization-authors/{org}",
            axum::routing::delete(remove_organization),
        )
        .route(
            "/v1/interfaces/{id}/organization-access",
            axum::routing::put(organization_access),
        )
        .route("/v1/interfaces/{id}/readiness", get(readiness))
        .route("/v1/interfaces/{id}/publish", post(publish))
        .route("/v1/interfaces/{id}/unpublish", post(unpublish))
        .route("/v1/interfaces/{id}/rotate-secret", post(rotate))
        .route("/v1/interfaces/{id}/history", get(history))
        .route(
            "/v1/interfaces/{id}/requests",
            get(requests).post(request_status),
        )
        .route("/v1/interfaces/{id}/releases", post(release))
        .route("/v1/interfaces/{id}/cells-link", post(cells_link))
        .route(
            "/v1/internal/cells/interfaces/{id}/unlink",
            post(cells_unlink),
        )
        .route("/v1/interfaces/{id}/resume", post(resume))
}
async fn organizations(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Json<silicon_publishing_policy::Context>> {
    let a = actor(&app, &headers).await?;
    if let Some(error) = a.publishing_error {
        return Err(Error::new(503, "organizations_unavailable", error));
    }
    Ok(Json(a.publishing))
}
async fn me(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let eligibility = internal(
        &app,
        reqwest::Method::GET,
        &format!("/eligibility/{}", a.uuid),
        None,
        None,
    )
    .await?;
    let rows=sqlx::query("SELECT inv.id,inv.interface_id,i.state->>'name' AS interface_name,inv.inviter_uuid,inv.target_uuid,inv.status,inv.created_at::text FROM invitations inv JOIN interfaces i USING(interface_id) WHERE (inv.target_uuid=$1 OR inv.target_uuid=ANY($2)) AND i.state->>'deleted_at' IS NULL AND inv.status='pending' ORDER BY inv.created_at DESC").bind(&a.uuid).bind(a.publishing.invitation_targets(ResourceKind::Interfaces)).fetch_all(&app.db).await?;
    let invites=rows.iter().map(|r|json!({"id":r.get::<Uuid,_>("id"),"interface_id":r.get::<String,_>("interface_id"),"interface_name":r.get::<String,_>("interface_name"),"inviter_uuid":r.get::<String,_>("inviter_uuid"),"target_uuid":r.get::<String,_>("target_uuid"),"status":r.get::<String,_>("status"),"created_at":r.get::<String,_>("created_at")})).collect::<Vec<_>>();
    Ok(Json(
        json!({"account":a,"eligibility":eligibility,"invites":invites}),
    ))
}
pub(crate) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(q): Query<BTreeMap<String, String>>,
) -> Result<Json<Value>> {
    let mine = q.get("mine").is_some_and(|v| v == "true");
    if mine {
        let a = actor(&app, &headers).await?;
        let deleted = q.get("deleted").is_some_and(|v| v == "true");
        let interfaces = managed(&app, &a, deleted).await?;
        return Ok(Json(json!({"interfaces":interfaces})));
    }
    let limit = parse_page(&q, "limit", 50, 1, 100)?;
    let offset = parse_page(&q, "offset", 0, 0, 100_000)?;
    let search = q.get("q").map(|q| q.to_lowercase()).unwrap_or_default();
    if headers.contains_key("authorization") {
        let viewer = actor(&app, &headers).await?;
        let rows:Vec<Value>=sqlx::query_scalar("SELECT state FROM interfaces WHERE state->>'deleted_at' IS NULL AND state->>'published'='true' AND strpos(lower(concat_ws(' ',interface_id,state->>'name',state->>'description')),$1)>0 ORDER BY updated_at DESC,interface_id ASC").bind(&search).fetch_all(&app.db).await?;
        let mut visible = Vec::new();
        for state in rows {
            let i = app.config.interface(state)?;
            if i.visible(Some(&viewer))
                && q.get("organization_id")
                    .is_none_or(|org| i.organization_id.as_ref() == Some(org))
            {
                visible.push(i.public_view_filtered(app.config.allow_local_urls));
            }
        }
        let has_more = visible.len() > (offset + limit) as usize;
        return Ok(Json(
            json!({"interfaces":visible.into_iter().skip(offset as usize).take(limit as usize).collect::<Vec<_>>(),"pagination":{"limit":limit,"offset":offset,"has_more":has_more}}),
        ));
    }
    // strpos treats % and _ as literal characters, as the former substring
    // implementation did. Limit+1 lets clients know there is another page
    // without an unbounded count query or exposing any draft state.
    let rows: Vec<Value> = sqlx::query_scalar("SELECT state FROM interfaces WHERE state->>'deleted_at' IS NULL AND state->>'published'='true' AND COALESCE(state->>'visibility','public')='public' AND strpos(lower(concat_ws(' ', interface_id, state->>'name', state->>'description')), $1) > 0 ORDER BY updated_at DESC, interface_id ASC LIMIT $2 OFFSET $3")
        .bind(search).bind(limit + 1).bind(offset).fetch_all(&app.db).await?;
    let has_more = rows.len() > limit as usize;
    let mut interfaces = Vec::with_capacity(rows.len().min(limit as usize));
    for state in rows.into_iter().take(limit as usize) {
        let i = app.config.interface(state)?;
        interfaces.push(i.public_view_filtered(app.config.allow_local_urls));
    }
    Ok(Json(
        json!({"interfaces":interfaces,"pagination":{"limit":limit,"offset":offset,"has_more":has_more}}),
    ))
}

fn parse_page(
    q: &BTreeMap<String, String>,
    key: &str,
    default: i64,
    min: i64,
    max: i64,
) -> Result<i64> {
    match q.get(key) {
        None => Ok(default),
        Some(value) => value
            .parse::<i64>()
            .ok()
            .filter(|v| (min..=max).contains(v))
            .ok_or_else(|| Error::invalid(format!("{key} must be between {min} and {max}."))),
    }
}
async fn available(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Value>> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM interfaces WHERE interface_id=$1)")
            .bind(&id)
            .fetch_one(&app.db)
            .await?;
    Ok(Json(json!({"available":valid_id(&id)&&!exists})))
}
async fn show(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let i = load(&app, &id).await?;
    let viewer = if bearer(&headers).is_some() {
        Some(actor(&app, &headers).await?)
    } else {
        None
    };
    if let Some(a) = &viewer {
        if i.permits(a, Permission::Read) {
            let pending: Option<(String, String)> = sqlx::query_as("SELECT o.action,o.actor_uuid FROM interfaces i JOIN operations o ON i.pending_operation=o.id WHERE i.interface_id=$1")
                .bind(&id).fetch_optional(&app.db).await?;
            return Ok(Json(json!({"interface":management_view(&i,a,pending)?})));
        }
    }
    if !i.visible(viewer.as_ref()) {
        return Err(Error::missing());
    }
    Ok(Json(
        json!({"interface":i.public_view_filtered(app.config.allow_local_urls)}),
    ))
}
async fn create(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let mut input = body.clone();
    if input.get("organization_id").is_none()
        && let Some(org) = a
            .publishing
            .default_publisher(&a.id)
            .map_err(Error::invalid)?
    {
        input["organization_id"] = json!(org);
    }
    let object = input
        .as_object_mut()
        .ok_or_else(|| Error::invalid("Expected an interface object."))?;
    for k in object.keys() {
        if ![
            "interface_id",
            "name",
            "logo_url",
            "kind",
            "app_ids",
            "organization_id",
        ]
        .contains(&k.as_str())
        {
            return Err(Error::invalid(format!("{k} is not a creation field.")));
        }
    }
    object.insert("created_by".into(), json!(a.uuid));
    object.insert("creators".into(), json!([a.clone()]));
    object.insert("revision".into(), json!(1));
    if let Some(org) = object
        .get("organization_id")
        .filter(|v| !v.is_null())
        .and_then(Value::as_str)
        .map(str::to_owned)
    {
        if let Some(error) = &a.publishing_error {
            return Err(Error::new(503, "organizations_unavailable", error));
        }
        if !a.publishing.allows(
            &org,
            ResourceKind::Interfaces,
            &ResourcePolicy::default(),
            Permission::Create,
        ) {
            return Err(Error::forbidden());
        }
        object.insert(
            "organization_access".into(),
            json!(ResourcePolicy::for_creator(&a.uuid)),
        );
        object.insert(
            "organization_name".into(),
            json!(a.publishing.organization(&org).map(|o| &o.name)),
        );
        object.insert("visibility".into(), json!("private"));
    }
    let i: Interface = serde_json::from_value(input)?;
    i.validate().map_err(Error::invalid)?;
    i.validate_public_urls(app.config.allow_local_urls)
        .map_err(Error::invalid)?;
    let id = i.interface_id.clone();
    Ok(Json(
        mutate(&app, &a, &headers, &id, "create", &body, i, true, false).await?,
    ))
}
async fn update(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let old = owned(&app, &id, &a).await?;
    if let Some(v) = replay(&app, &a, &headers, &id, "update", &body).await? {
        return Ok(Json(v));
    }
    check_revision(&old, &body)?;
    let mut v = serde_json::to_value(&old)?;
    for (k, value) in body
        .as_object()
        .ok_or_else(|| Error::invalid("Expected settings."))?
    {
        if k == "revision" {
            continue;
        }
        if ![
            "name",
            "logo_url",
            "kind",
            "app_ids",
            "app_descriptions",
            "redirect_uris",
            "allowed_origins",
            "branding",
            "signin_config",
            "description",
            "website_url",
            "cover_url",
            "images",
            "platforms",
            "links",
            "visibility",
        ]
        .contains(&k.as_str())
        {
            return Err(Error::invalid(format!(
                "{k} cannot be changed in settings."
            )));
        }
        v[k] = value.clone();
    }
    let mut i: Interface = serde_json::from_value(v)?;
    if !["public", "private"].contains(&i.visibility.as_str()) {
        return Err(Error::invalid("Use public or private visibility."));
    }
    if i.visibility != old.visibility && !old.permits(&a, Permission::Manage) {
        return Err(Error::forbidden());
    }
    i.revision += 1;
    i.validate().map_err(Error::invalid)?;
    i.validate_public_urls(app.config.allow_local_urls)
        .map_err(Error::invalid)?;
    if i.published && !i.readiness().is_empty() {
        return Err(Error::invalid(i.readiness().join(" ")));
    }
    Ok(Json(
        mutate(&app, &a, &headers, &id, "update", &body, i, false, false).await?,
    ))
}
pub fn check_revision(i: &Interface, b: &Value) -> Result<()> {
    if b["revision"].as_i64() != Some(i.revision) {
        return Err(Error::conflict(
            "This interface changed. Reload it before saving your changes.",
        ));
    }
    Ok(())
}
async fn readiness(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let i = owned(&app, &id, &a).await?;
    let missing = i.readiness();
    Ok(Json(json!({"ready":missing.is_empty(),"missing":missing})))
}
pub(crate) const RECOVERY_SECONDS: i64 = 30 * 24 * 60 * 60;

async fn delete_interface(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    if body["interface_id"].as_str() != Some(&id) {
        return Err(Error::invalid(
            "Type the exact interface ID to confirm deletion.",
        ));
    }
    lifecycle(&app, &id, &headers, &body, "delete").await
}

async fn restore_interface(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    lifecycle(&app, &id, &headers, &body, "restore").await
}

async fn lifecycle(
    app: &App,
    id: &str,
    headers: &HeaderMap,
    body: &Value,
    action: &str,
) -> Result<Json<Value>> {
    let actor = actor(app, headers).await?;
    let mut interface = load(app, id).await?;
    require_operation(&interface, &actor, action)?;
    if let Some(result) = replay(app, &actor, headers, id, action, body).await? {
        return Ok(Json(result));
    }
    check_revision(&interface, body)?;
    let now = chrono::Utc::now().timestamp();
    interface.deleted_at = match (action, interface.deleted_at) {
        ("delete", None) => Some(now),
        ("restore", Some(at)) if now < at + RECOVERY_SECONDS => None,
        ("restore", Some(_)) => {
            return Err(Error::conflict("The 30-day recovery period has ended."));
        }
        _ => {
            return Err(Error::conflict(
                "This interface has already changed. Refresh its status.",
            ));
        }
    };
    interface.revision += 1;
    Ok(Json(
        mutate(
            app, &actor, headers, id, action, body, interface, false, false,
        )
        .await?,
    ))
}

async fn remove_organization(
    State(app): State<App>,
    Path((id, org)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    let actor = actor(&app, &headers).await?;
    let mut i = owned(&app, &id, &actor).await?;
    let request = json!({"revision":body["revision"],"organization_id":org});
    if let Some(response) =
        replay(&app, &actor, &headers, &id, "remove_organization", &request).await?
    {
        return Ok(Json(response));
    }
    check_revision(&i, &request)?;
    let index = i
        .author_organizations
        .iter()
        .position(|o| o == &org)
        .ok_or_else(Error::missing)?;
    i.author_organizations.remove(index);
    i.revision += 1;
    Ok(Json(
        mutate(
            &app,
            &actor,
            &headers,
            &id,
            "remove_organization",
            &request,
            i,
            false,
            false,
        )
        .await?,
    ))
}

async fn publish(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> Result<Json<Value>> {
    set_published(app, id, headers, b, true).await
}
async fn unpublish(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> Result<Json<Value>> {
    set_published(app, id, headers, b, false).await
}
async fn set_published(
    app: App,
    id: String,
    headers: HeaderMap,
    b: Value,
    published: bool,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let mut i = owned(&app, &id, &a).await?;
    if let Some(v) = replay(
        &app,
        &a,
        &headers,
        &id,
        if published { "publish" } else { "unpublish" },
        &b,
    )
    .await?
    {
        return Ok(Json(v));
    }
    check_revision(&i, &b)?;
    if published {
        i.validate_public_urls(app.config.allow_local_urls)
            .map_err(Error::invalid)?;
        let missing = i.readiness();
        if !missing.is_empty() {
            return Err(Error::invalid(missing.join(" ")));
        }
    }
    i.published = published;
    i.revision += 1;
    Ok(Json(
        mutate(
            &app,
            &a,
            &headers,
            &id,
            if published { "publish" } else { "unpublish" },
            &b,
            i,
            false,
            false,
        )
        .await?,
    ))
}
async fn rotate(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let mut i = owned(&app, &id, &a).await?;
    if let Some(v) = replay(&app, &a, &headers, &id, "rotate_secret", &b).await? {
        return Ok(Json(v));
    }
    check_revision(&i, &b)?;
    i.revision += 1;
    Ok(Json(
        mutate(&app, &a, &headers, &id, "rotate_secret", &b, i, false, true).await?,
    ))
}
async fn history(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    owned(&app, &id, &a).await?;
    let rows=sqlx::query("SELECT id,actor_uuid,action,detail,created_at::text FROM events WHERE interface_id=$1 ORDER BY id DESC LIMIT 200").bind(id).fetch_all(&app.db).await?;
    Ok(Json(
        json!({"events":rows.iter().map(|r|json!({"id":r.get::<i64,_>("id"),"actor_uuid":r.get::<String,_>("actor_uuid"),"action":r.get::<String,_>("action"),"detail":r.get::<Value,_>("detail"),"created_at":r.get::<String,_>("created_at")})).collect::<Vec<_>>()}),
    ))
}
async fn requests(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    owned(&app, &id, &a).await?;
    Ok(Json(
        internal(
            &app,
            reqwest::Method::GET,
            &format!("/{id}/requests?actor_uuid={}", a.uuid),
            None,
            None,
        )
        .await?,
    ))
}
async fn request_status(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(mut b): Json<Value>,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    require_operation(&owned(&app, &id, &a).await?, &a, "organization_access")?;
    b.as_object_mut()
        .ok_or_else(|| Error::invalid("Expected a request object."))?
        .insert("actor_uuid".into(), json!(a.uuid));
    Ok(Json(
        internal(
            &app,
            reqwest::Method::POST,
            &format!("/{id}/requests"),
            Some(&b),
            Some(&request_key(&headers)?),
        )
        .await?,
    ))
}
async fn release(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    let mut i = owned(&app, &id, &a).await?;
    if let Some(v) = replay(&app, &a, &headers, &id, "release", &b).await? {
        return Ok(Json(v));
    }
    check_revision(&i, &b)?;
    let version = field(&b, "version")?;
    if version.len() > 60
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b))
    {
        return Err(Error::invalid(
            "Use a version containing letters, digits, dots, hyphens, underscores or plus signs.",
        ));
    }
    if i.releases.iter().any(|r| r.version == version) {
        return Err(Error::conflict("That version has already been released."));
    }
    let items = b["assets"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 20)
        .ok_or_else(|| Error::invalid("Upload at least one release file (at most 20)."))?;
    let mut assets = Vec::new();
    for item in items {
        let platform = field(item, "platform")?;
        if platform == "web" || !PLATFORMS.contains(&platform) {
            return Err(Error::invalid("Choose a downloadable platform."));
        }
        let upload_id = Uuid::parse_str(field(item, "upload_id")?)
            .map_err(|_| Error::invalid("Invalid upload ID."))?;
        let row=sqlx::query("SELECT filename,size,sha256 FROM uploads WHERE id=$1 AND interface_id=$2 AND category='release'").bind(upload_id).bind(&id).fetch_optional(&app.db).await?.ok_or_else(||Error::invalid("Release file does not belong to this interface."))?;
        assets.push(ReleaseAsset {
            platform: platform.into(),
            upload_id: upload_id.to_string(),
            url: uploads::url(&app, &id, upload_id),
            filename: row.get("filename"),
            size: row.get::<i64, _>("size") as u64,
            sha256: row.get("sha256"),
        });
    }
    let notes = b["notes"].as_str().unwrap_or("");
    if notes.len() > 20000 {
        return Err(Error::invalid(
            "Release notes cannot exceed 20,000 characters.",
        ));
    }
    i.releases.insert(
        0,
        Release {
            id: Uuid::new_v4().to_string(),
            version: version.into(),
            notes: notes.into(),
            created_at: chrono::Utc::now().to_rfc3339(),
            assets,
        },
    );
    i.revision += 1;
    Ok(Json(
        mutate(&app, &a, &headers, &id, "release", &b, i, false, false).await?,
    ))
}
fn sync_payload(i: &Interface, actor: &str, action: &str, rotate: bool) -> Value {
    let mut sync = json!({"interface_id":i.interface_id,"actor_uuid":actor,"revision":i.revision,"name":i.name,"logo_url":i.logo_url,"kind":i.kind,"app_ids":i.app_ids,"redirect_uris":i.redirect_uris,"allowed_origins":i.allowed_origins,"cell_broker":i.cell_broker,"branding":i.branding,"signin_config":i.signin_config,"app_descriptions":i.app_descriptions,"active":i.deleted_at.is_none(),"rotate_secret":rotate});
    if action == "cells_unlink" {
        sync["cell_broker_cleanup"] = json!(true);
    }
    sync
}

fn operation_response(app: &App, saved: &str) -> Result<Value> {
    let response = app.unseal(saved)?;
    if response == json!({"cell_link_cancelled":true}) {
        return Err(Error::conflict(
            "This Cell-link operation was safely cancelled. Start a new selection.",
        ));
    }
    Ok(app.config.current_links(response))
}

/// Persist the intent before remote synchronization. Retries resume the same remote
/// idempotency key, so a crash never duplicates a secret rotation or loses its result.
#[allow(clippy::too_many_arguments)]
pub async fn mutate(
    app: &App,
    a: &Account,
    headers: &HeaderMap,
    id: &str,
    action: &str,
    body: &Value,
    proposed: Interface,
    create: bool,
    rotate: bool,
) -> Result<Value> {
    if create {
        require_operation(&proposed, a, action)?;
    } else {
        require_operation(&load(app, id).await?, a, action)?;
    }
    let key = request_key(headers)?;
    let hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(
            &json!({"id":id,"action":action,"body":body})
        )?)
    );
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("{}:{key}", a.uuid))
        .execute(&mut *tx)
        .await?;
    let old=sqlx::query("SELECT id,request_hash,proposed_state,response_cipher FROM operations WHERE actor_uuid=$1 AND key=$2").bind(&a.uuid).bind(&key).fetch_optional(&mut *tx).await?;
    let (op_id, i) = if let Some(old) = old {
        if old.get::<String, _>("request_hash") != hash {
            return Err(Error::conflict(
                "This Idempotency-Key was used for a different operation.",
            ));
        }
        if let Some(saved) = old.get::<Option<String>, _>("response_cipher") {
            require_operation(&lock_owned(app, &mut tx, id, a).await?, a, action)?;
            let response = operation_response(app, &saved)?;
            tx.commit().await?;
            return Ok(response);
        }
        (
            old.get::<Uuid, _>("id"),
            // Accounts compares a retry with the first try, so its links stay as they were saved.
            serde_json::from_value::<Interface>(old.get::<Value, _>("proposed_state"))?,
        )
    } else {
        let op_id = Uuid::new_v4();
        let value = serde_json::to_value(&proposed)?;
        if create {
            sqlx::query("INSERT INTO interfaces(interface_id,state,revision,pending_operation) VALUES($1,$2,0,$3)").bind(id).bind(&value).bind(op_id).execute(&mut *tx).await?;
        } else {
            let row=sqlx::query("SELECT state,revision,pending_operation FROM interfaces WHERE interface_id=$1 FOR UPDATE").bind(id).fetch_one(&mut *tx).await?;
            let current = app.config.interface(row.get("state"))?;
            require_operation(&current, a, action)?;
            if row.get::<i64, _>("revision") != proposed.revision - 1 {
                return Err(Error::conflict(
                    "This interface changed. Reload before saving.",
                ));
            }
            if row.get::<Option<Uuid>, _>("pending_operation").is_some() {
                return Err(Error::conflict(
                    "An earlier save is waiting for Accounts. Retry that save before making another change.",
                ));
            }
            sqlx::query("UPDATE interfaces SET pending_operation=$2 WHERE interface_id=$1")
                .bind(id)
                .bind(op_id)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("INSERT INTO operations(id,actor_uuid,key,request_hash,target_id,proposed_state,action,is_creation,rotates_secret) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)").bind(op_id).bind(&a.uuid).bind(&key).bind(hash).bind(id).bind(value).bind(action).bind(create).bind(rotate).execute(&mut *tx).await?;
        (op_id, proposed)
    };
    tx.commit().await?;
    complete_operation(app, a, id, action, op_id, i, create, rotate).await
}
#[allow(clippy::too_many_arguments)]
async fn complete_operation(
    app: &App,
    a: &Account,
    id: &str,
    action: &str,
    op_id: Uuid,
    i: Interface,
    create: bool,
    rotate: bool,
) -> Result<Value> {
    require_operation(&load(app, id).await?, a, action)?;
    let sync = sync_payload(&i, &a.uuid, action, rotate);
    let remote = match internal(
        app,
        reqwest::Method::POST,
        "/sync",
        Some(&sync),
        Some(&op_id.to_string()),
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            if !matches!(action, "cells_link" | "cells_unlink")
                && matches!(e.status.as_u16(), 400 | 401 | 403 | 404 | 422)
                && !e.code.starts_with("idempotency_")
            {
                let mut tx = app.db.begin().await?;
                if create {
                    sqlx::query("DELETE FROM interfaces WHERE interface_id=$1 AND pending_operation=$2 AND revision=0").bind(id).bind(op_id).execute(&mut *tx).await?;
                } else {
                    sqlx::query("UPDATE interfaces SET pending_operation=NULL WHERE interface_id=$1 AND pending_operation=$2").bind(id).bind(op_id).execute(&mut *tx).await?;
                }
                sqlx::query("DELETE FROM operations WHERE id=$1 AND response_cipher IS NULL")
                    .bind(op_id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            }
            return Err(e);
        }
    };
    let mut response = json!({"interface":i});
    if let Some(secret) = remote.get("interface_secret")
        && !(create && i.organization_id.is_some())
    {
        response["interface_secret"] = secret.clone();
    }
    let mut tx = app.db.begin().await?;
    require_operation(&lock_owned(app, &mut tx, id, a).await?, a, action)?;
    sqlx::query("SELECT id FROM operations WHERE id=$1 FOR UPDATE")
        .bind(op_id)
        .fetch_one(&mut *tx)
        .await?;
    let saved: Option<String> =
        sqlx::query_scalar("SELECT response_cipher FROM operations WHERE id=$1")
            .bind(op_id)
            .fetch_one(&mut *tx)
            .await?;
    if let Some(saved) = saved {
        let response = operation_response(app, &saved)?;
        tx.commit().await?;
        return Ok(response);
    }
    sqlx::query("UPDATE interfaces SET state=$2,revision=$3,pending_operation=NULL,updated_at=now() WHERE interface_id=$1 AND pending_operation=$4").bind(id).bind(serde_json::to_value(&i)?).bind(i.revision).bind(op_id).execute(&mut *tx).await?;
    if action == "delete" {
        sqlx::query(
            "UPDATE invitations SET status='cancelled' WHERE interface_id=$1 AND status='pending'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("INSERT INTO events(interface_id,actor_uuid,action,detail) VALUES($1,$2,$3,$4)")
        .bind(id)
        .bind(&a.uuid)
        .bind(action)
        .bind(json!({"revision":i.revision}))
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE operations SET response_cipher=$2 WHERE id=$1")
        .bind(op_id)
        .bind(app.seal(&response)?)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    app.receipt_saved.notify_one();
    Ok(app.config.current_links(response))
}

async fn replay(
    app: &App,
    a: &Account,
    headers: &HeaderMap,
    id: &str,
    action: &str,
    body: &Value,
) -> Result<Option<Value>> {
    let key = request_key(headers)?;
    let hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(
            &json!({"id":id,"action":action,"body":body})
        )?)
    );
    let mut tx = app.db.begin().await?;
    require_operation(&lock_owned(app, &mut tx, id, a).await?, a, action)?;
    let row = sqlx::query(
        "SELECT request_hash,response_cipher FROM operations WHERE actor_uuid=$1 AND key=$2",
    )
    .bind(&a.uuid)
    .bind(key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(row) = row {
        if row.get::<String, _>("request_hash") != hash {
            return Err(Error::conflict(
                "This Idempotency-Key was used for another request.",
            ));
        }
        if let Some(saved) = row.get::<Option<String>, _>("response_cipher") {
            let response = operation_response(app, &saved)?;
            tx.commit().await?;
            return Ok(Some(response));
        }
    }
    tx.commit().await?;
    Ok(None)
}

async fn lock_owned(
    app: &App,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: &str,
    a: &Account,
) -> Result<Interface> {
    let state: Value =
        sqlx::query_scalar("SELECT state FROM interfaces WHERE interface_id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(Error::missing)?;
    let current = app.config.interface(state)?;
    if a.app_audience != CELL_CLEANUP_AUDIENCE
        && !current.permits(a, Permission::Read)
        && !(current.deleted_at.is_some() && current.has_permission(a, Permission::Manage))
    {
        return Err(Error::forbidden());
    }
    Ok(current)
}

fn require_cells_link_service(configured: Option<&str>, headers: &HeaderMap) -> Result<()> {
    use subtle::ConstantTimeEq;
    let expected = configured.ok_or_else(Error::forbidden)?;
    let supplied = headers
        .get("x-cells-service-authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| !v.is_empty())
        .ok_or_else(Error::forbidden)?;
    let expected_hash = Sha256::digest(expected.as_bytes());
    let supplied_hash = Sha256::digest(supplied.as_bytes());
    if !bool::from(expected_hash[..].ct_eq(&supplied_hash[..])) {
        return Err(Error::forbidden());
    }
    Ok(())
}
fn require_existing_origins(requested: &[String], allowed: &[String]) -> Result<()> {
    if requested.iter().any(|origin| !allowed.contains(origin)) {
        return Err(Error::conflict(
            "The frontend origin is not currently allowed. Update Interface settings explicitly.",
        ));
    }
    Ok(())
}

/// Recover only the pending Cell link that the exact old-Cell unlink names.
/// Accounts serializes reconciliation with sync and either confirms the exact
/// committed request or durably cancels it before a delayed request can run.
async fn reconcile_pending_cell_link(
    app: &App,
    id: &str,
    cell_id: &str,
    callback: &str,
    generation: i64,
) -> Result<()> {
    let mut tx = app.db.begin().await?;
    let row = sqlx::query(
        "SELECT state,revision,pending_operation FROM interfaces WHERE interface_id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(Error::missing)?;
    let Some(op): Option<Uuid> = row.get("pending_operation") else {
        tx.commit().await?;
        return Ok(());
    };
    let current: Interface = serde_json::from_value(row.get::<Value, _>("state"))?;
    let revision: i64 = row.get("revision");
    let pending=sqlx::query("SELECT actor_uuid,target_id,action,is_creation,rotates_secret,proposed_state,response_cipher FROM operations WHERE id=$1 FOR UPDATE")
        .bind(op).fetch_optional(&mut *tx).await?.ok_or_else(||Error::conflict("The pending Interface operation requires operator reconciliation."))?;
    if pending.get::<String, _>("action") != "cells_link" {
        tx.commit().await?;
        return Ok(());
    }
    let actor: String = pending.get("actor_uuid");
    let proposed: Interface = serde_json::from_value(pending.get::<Value, _>("proposed_state"))?;
    let matches = pending.get::<String, _>("target_id") == id
        && pending.get::<String, _>("action") == "cells_link"
        && !pending.get::<bool, _>("is_creation")
        && !pending.get::<bool, _>("rotates_secret")
        && pending
            .get::<Option<String>, _>("response_cipher")
            .is_none()
        && current.is_creator(&actor)
        && proposed.interface_id == id
        && revision.checked_add(1) == Some(proposed.revision)
        && proposed.cell_broker.as_ref().is_some_and(|b| {
            b.active
                && b.cell_id == cell_id
                && b.callback_url == callback
                && b.generation == generation
        });
    if !matches {
        return Err(Error::conflict(
            "An unrelated Interface update is pending; reconcile it before unlinking.",
        ));
    }
    let sync = sync_payload(&proposed, &actor, "cells_link", false);
    tx.commit().await?;

    let result = internal(
        app,
        reqwest::Method::POST,
        "/sync/reconcile",
        Some(&sync),
        Some(&op.to_string()),
    )
    .await?;
    if !result.as_object().is_some_and(|v| v.len() == 2)
        || result["revision"].as_i64() != Some(proposed.revision)
        || !matches!(result["status"].as_str(), Some("committed" | "cancelled"))
    {
        return Err(Error::conflict(
            "Accounts did not confirm the exact pending Cell link.",
        ));
    }
    let committed = result["status"] == "committed";
    let mut tx = app.db.begin().await?;
    let row = sqlx::query(
        "SELECT state,revision,pending_operation FROM interfaces WHERE interface_id=$1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(Error::missing)?;
    let operation=sqlx::query("SELECT actor_uuid,target_id,action,is_creation,rotates_secret,proposed_state,response_cipher FROM operations WHERE id=$1 FOR UPDATE")
        .bind(op).fetch_optional(&mut *tx).await?.ok_or_else(||Error::conflict("The pending Interface operation changed."))?;
    let same = operation.get::<String, _>("actor_uuid") == actor
        && operation.get::<String, _>("target_id") == id
        && operation.get::<String, _>("action") == "cells_link"
        && !operation.get::<bool, _>("is_creation")
        && !operation.get::<bool, _>("rotates_secret")
        && operation.get::<Value, _>("proposed_state") == serde_json::to_value(&proposed)?;
    if !same {
        return Err(Error::conflict("The pending Interface operation changed."));
    }
    let saved: Option<String> = operation.get("response_cipher");
    if row.get::<Option<Uuid>, _>("pending_operation") != Some(op) {
        // A concurrent normal resume may already have completed this exact
        // operation. Never infer a cancellation from missing state.
        let Some(saved) = saved else {
            return Err(Error::conflict("The pending Interface operation changed."));
        };
        let value = app.unseal(&saved)?;
        if (committed && value != json!({"interface":proposed}))
            || (!committed && value != json!({"cell_link_cancelled":true}))
        {
            return Err(Error::conflict("The pending Interface result changed."));
        }
        tx.commit().await?;
        return Ok(());
    }
    let observed: Interface = serde_json::from_value(row.get::<Value, _>("state"))?;
    if saved.is_some()
        || row.get::<i64, _>("revision") != revision
        || serde_json::to_value(observed)? != serde_json::to_value(&current)?
    {
        return Err(Error::conflict("The pending Interface operation changed."));
    }
    let response = if committed {
        sqlx::query("UPDATE interfaces SET state=$2,revision=$3,pending_operation=NULL,updated_at=now() WHERE interface_id=$1 AND pending_operation=$4")
            .bind(id).bind(serde_json::to_value(&proposed)?).bind(proposed.revision).bind(op).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO events(interface_id,actor_uuid,action,detail) VALUES($1,$2,'cells_link',$3)")
            .bind(id).bind(&actor).bind(json!({"revision":proposed.revision})).execute(&mut *tx).await?;
        json!({"interface":proposed})
    } else {
        sqlx::query("UPDATE interfaces SET pending_operation=NULL WHERE interface_id=$1 AND pending_operation=$2")
            .bind(id).bind(op).execute(&mut *tx).await?;
        json!({"cell_link_cancelled":true})
    };
    sqlx::query("UPDATE operations SET response_cipher=$2 WHERE id=$1 AND response_cipher IS NULL")
        .bind(op)
        .bind(app.seal(&response)?)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    app.receipt_saved.notify_one();
    Ok(())
}

/// A new selection may advance past a lost older Cell-link operation. Only the
/// service-authenticated link path calls this; unrelated updates stay pending.
pub(crate) async fn reconcile_older_pending_cell_link(
    app: &App,
    id: &str,
    new_generation: i64,
) -> Result<()> {
    let pending:Option<(String,Value)>=sqlx::query_as("SELECT o.action,o.proposed_state FROM interfaces i JOIN operations o ON o.id=i.pending_operation WHERE i.interface_id=$1")
        .bind(id).fetch_optional(&app.db).await?;
    let Some((action, value)) = pending else {
        return Ok(());
    };
    if action != "cells_link" {
        return Ok(());
    }
    let proposed: Interface = serde_json::from_value(value)?;
    let Some(binding) = proposed.cell_broker else {
        return Err(Error::conflict(
            "The pending Cell link requires operator reconciliation.",
        ));
    };
    if new_generation <= binding.generation {
        return Ok(());
    }
    reconcile_pending_cell_link(
        app,
        id,
        &binding.cell_id,
        &binding.callback_url,
        binding.generation,
    )
    .await
}

#[cfg(test)]
mod cell_broker_security_tests {
    use super::*;
    #[test]
    fn linking_requires_the_dedicated_service_credential() {
        let mut headers = HeaderMap::new();
        assert!(require_cells_link_service(None, &headers).is_err());
        assert!(require_cells_link_service(Some("expected-test-secret"), &headers).is_err());
        headers.insert(
            "x-cells-service-authorization",
            "Bearer wrong".parse().unwrap(),
        );
        assert!(require_cells_link_service(Some("expected-test-secret"), &headers).is_err());
        headers.insert(
            "x-cells-service-authorization",
            "Bearer expected-test-secret".parse().unwrap(),
        );
        assert!(require_cells_link_service(Some("expected-test-secret"), &headers).is_ok());
        assert!(require_cells_link_service(None, &headers).is_err());
    }
    #[test]
    fn relinking_cannot_restore_a_removed_origin() {
        let requested = vec!["https://app.example".to_owned()];
        assert!(require_existing_origins(&requested, &requested).is_ok());
        assert!(require_existing_origins(&requested, &[]).is_err());
    }
}

async fn cells_link(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> Result<Json<Value>> {
    require_cells_link_service(app.config.cells_link_token.as_deref(), &headers)?;
    let a = actor(&app, &headers).await?;
    owned(&app, &id, &a).await?;
    if let Some(mut v) = replay(&app, &a, &headers, &id, "cells_link", &b).await? {
        v["cell_id"] = b["cell_id"].clone();
        v["callback_url"] = b["callback_url"].clone();
        return Ok(Json(v));
    }
    let cell_id = field(&b, "cell_id")?;
    let callback = field(&b, "callback_url")?;
    let generation = b["generation"]
        .as_i64()
        .filter(|v| *v > 0)
        .ok_or_else(|| Error::invalid("A positive Cell selection generation is required."))?;
    if cell_id.len() > 100
        || !cell_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(Error::invalid("Invalid Cell ID."));
    }
    http_url(callback, true).map_err(Error::invalid)?;
    reconcile_older_pending_cell_link(&app, &id, generation).await?;
    let mut i = owned(&app, &id, &a).await?;
    let next = silicon_interfaces_core::CellBroker {
        cell_id: cell_id.into(),
        callback_url: callback.into(),
        generation,
        active: true,
    };
    if !next.succeeds(i.cell_broker.as_ref()) {
        return Err(Error::conflict(
            "This Cell selection is stale. Reload the current selection.",
        ));
    }
    i.cell_broker = Some(next);
    let origins: Vec<String> =
        serde_json::from_value(b.get("allowed_origins").cloned().unwrap_or(json!([])))?;
    if !i.redirect_uris.iter().any(|u| u == callback) {
        i.redirect_uris.push(callback.into());
    }
    require_existing_origins(&origins, &i.allowed_origins)?;
    i.revision += 1;
    i.validate().map_err(Error::invalid)?;
    let mut response = mutate(&app, &a, &headers, &id, "cells_link", &b, i, false, false).await?;
    response["cell_id"] = json!(cell_id);
    response["callback_url"] = json!(callback);
    Ok(Json(response))
}

/// Service-only unlink. Exact binding CAS and retained generation prevent an
/// old cleanup from disabling a newer Cell, even after an uncertain response.
pub(crate) async fn cells_unlink(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(b): Json<Value>,
) -> Result<Json<Value>> {
    require_cells_link_service(app.config.cells_link_token.as_deref(), &headers)?;
    let mut i = load(&app, &id).await?;
    let actor_uuid = i
        .created_by
        .as_deref()
        .or_else(|| i.creators.first().map(|a| a.uuid.as_str()))
        .ok_or_else(Error::forbidden)?;
    let actor = Account {
        uuid: actor_uuid.to_owned(),
        id: "silicon-cells".into(),
        display_name: "Silicon Cells".into(),
        pfp_url: None,
        publishing: Default::default(),
        publishing_error: None,
        app_audience: CELL_CLEANUP_AUDIENCE.into(),
    };
    if let Some(result) = replay(&app, &actor, &headers, &id, "cells_unlink", &b).await? {
        let revision = result["interface"]["revision"]
            .as_i64()
            .filter(|r| *r > 0)
            .ok_or_else(|| Error::invalid("The unlink receipt is invalid."))?;
        return Ok(Json(json!({"status":"unlinked","revision":revision})));
    }
    if !b.as_object().is_some_and(|v| {
        v.len() == 4
            && [
                "cell_id",
                "callback_url",
                "current_generation",
                "tombstone_generation",
            ]
            .iter()
            .all(|key| v.contains_key(*key))
    }) {
        return Err(Error::invalid("Expected the exact Cell unlink binding."));
    }
    let cell_id = field(&b, "cell_id")?;
    let callback = field(&b, "callback_url")?;
    let current = b["current_generation"]
        .as_i64()
        .filter(|g| *g > 0)
        .ok_or_else(|| Error::invalid("A positive current generation is required."))?;
    let tombstone = b["tombstone_generation"]
        .as_i64()
        .filter(|g| current.checked_add(1) == Some(*g))
        .ok_or_else(|| Error::invalid("The tombstone must advance the generation by one."))?;
    reconcile_pending_cell_link(&app, &id, cell_id, callback, current).await?;
    i = load(&app, &id).await?;
    let pending: bool = sqlx::query_scalar(
        "SELECT pending_operation IS NOT NULL FROM interfaces WHERE interface_id=$1",
    )
    .bind(&id)
    .fetch_one(&app.db)
    .await?;
    if let Some(previous) = i.cell_broker.as_ref() {
        if previous.generation > tombstone
            || (!previous.active
                && previous.generation == tombstone
                && previous.cell_id == cell_id
                && previous.callback_url == callback)
        {
            if pending {
                return Err(Error::conflict("An interface update is still pending."));
            }
            let status = if previous.generation > tombstone {
                "superseded"
            } else {
                "unlinked"
            };
            return Ok(Json(json!({"status":status,"revision":i.revision})));
        }
        if previous.cell_id != cell_id
            || previous.callback_url != callback
            || previous.generation != current
            || !previous.active
        {
            return Err(Error::conflict(
                "The Cell binding changed; do not unlink a newer selection.",
            ));
        }
    }
    i.cell_broker = Some(silicon_interfaces_core::CellBroker {
        cell_id: cell_id.into(),
        callback_url: callback.into(),
        generation: tombstone,
        active: false,
    });
    // The same selected callback is reserved for the Cell broker, never a frontend destination.
    i.redirect_uris.retain(|uri| uri != callback);
    i.revision += 1;
    i.validate().map_err(Error::invalid)?;
    let result = mutate(
        &app,
        &actor,
        &headers,
        &id,
        "cells_unlink",
        &b,
        i,
        false,
        false,
    )
    .await?;
    let revision = result["interface"]["revision"]
        .as_i64()
        .filter(|r| *r > 0)
        .ok_or_else(|| Error::invalid("The unlink receipt is invalid."))?;
    Ok(Json(json!({"status":"unlinked","revision":revision})))
}

/// What `a` works on, or what `a` could restore. The query finds everything that names the person or
/// one of their organizations. What they may really see, the same rules decide as for one interface.
pub(crate) async fn managed(app: &App, a: &Account, deleted: bool) -> Result<Vec<Value>> {
    let organizations: Vec<&str> = a
        .publishing
        .organizations
        .iter()
        .map(|o| o.org_id.as_str())
        .collect();
    let rows: Vec<(Value, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT i.state,o.action,o.actor_uuid FROM interfaces i LEFT JOIN operations o ON o.id=i.pending_operation
         WHERE i.state->'creators' @> $1 OR i.state->>'organization_id'=ANY($2) OR i.state->'author_organizations' ?| $2
         ORDER BY i.updated_at DESC,i.interface_id",
    )
    .bind(json!([{"uuid":a.uuid}]))
    .bind(organizations)
    .fetch_all(&app.db)
    .await?;
    let mut interfaces = Vec::new();
    for (state, action, by) in rows {
        let i = app.config.interface(state)?;
        if deleted {
            if let Some(at) = i.deleted_at
                && i.has_permission(a, Permission::Manage)
            {
                interfaces.push(json!({"interface_id":i.interface_id,"name":i.name,"revision":i.revision,"deleted_at":at,"restore_until":at+RECOVERY_SECONDS}));
            }
        } else if i.permits(a, Permission::Read) {
            interfaces.push(management_view(&i, a, action.zip(by))?);
        }
    }
    Ok(interfaces)
}
/// `pending` is the action that waits for Accounts, and who started it.
pub(crate) fn management_view(
    i: &Interface,
    a: &Account,
    pending: Option<(String, String)>,
) -> Result<Value> {
    let mut v = serde_json::to_value(i)?;
    v["permissions"] = json!({"read":i.permits(a,Permission::Read),"edit":i.permits(a,Permission::Edit),"publish":i.permits(a,Permission::Publish),"manage":i.permits(a,Permission::Manage)});
    v["pending_operation"] = pending
        .map(|(action, by)| json!({"action":action,"can_resume":by==a.uuid}))
        .unwrap_or(Value::Null);
    Ok(v)
}
async fn resume(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let a = actor(&app, &headers).await?;
    Ok(Json(
        resume_operation(&app, &a, &id, &request_key(&headers)?).await?,
    ))
}

pub async fn resume_operation(app: &App, a: &Account, id: &str, key: &str) -> Result<Value> {
    let mut tx = app.db.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("resume:{}:{key}", a.uuid))
        .execute(&mut *tx)
        .await?;
    let current = lock_owned(app, &mut tx, id, a).await?;
    let receipt = sqlx::query(
        "SELECT target_id,operation_id FROM operation_resumes WHERE actor_uuid=$1 AND key=$2",
    )
    .bind(&a.uuid)
    .bind(key)
    .fetch_optional(&mut *tx)
    .await?;
    let op_id = if let Some(receipt) = receipt {
        if receipt.get::<String, _>("target_id") != id {
            return Err(Error::conflict(
                "This Idempotency-Key was used to resume another interface.",
            ));
        }
        receipt.get::<Uuid, _>("operation_id")
    } else {
        let op_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT pending_operation FROM interfaces WHERE interface_id=$1 FOR UPDATE",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let Some(op_id) = op_id else {
            tx.commit().await?;
            return Ok(json!({"interface":load(app,id).await?}));
        };
        sqlx::query("INSERT INTO operation_resumes(actor_uuid,key,target_id,operation_id) VALUES($1,$2,$3,$4)")
            .bind(&a.uuid).bind(key).bind(id).bind(op_id).execute(&mut *tx).await?;
        op_id
    };
    let row=sqlx::query("SELECT id,actor_uuid,proposed_state,action,is_creation,rotates_secret,response_cipher FROM operations WHERE id=$1")
        .bind(op_id).fetch_one(&mut *tx).await?;
    if row.get::<String, _>("actor_uuid") != a.uuid {
        return Err(Error::new(
            403,
            "pending_author_required",
            "The creator who started this save must resume it.",
        ));
    }
    require_operation(&current, a, &row.get::<String, _>("action"))?;
    if let Some(saved) = row.get::<Option<String>, _>("response_cipher") {
        let response = operation_response(app, &saved)?;
        tx.commit().await?;
        return Ok(response);
    }
    tx.commit().await?;
    // Its links stay as they were saved, see `mutate`.
    let i: Interface = serde_json::from_value(row.get("proposed_state"))?;
    complete_operation(
        app,
        a,
        id,
        &row.get::<String, _>("action"),
        row.get("id"),
        i,
        row.get("is_creation"),
        row.get("rotates_secret"),
    )
    .await
}
