//! "My interfaces" and "people" became one query each. The old way is kept here, to compare every
//! answer with it.
use super::*;
use crate::{
    collaborators::known,
    registry::{RECOVERY_SECONDS, managed, management_view},
    tests::*,
};
use silicon_publishing_policy::{Context, OrganizationContext, ResourceKind};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicUsize, Ordering},
};
use tracing_subscriber::prelude::*;

/// Counts the database queries that this thread makes.
#[derive(Clone, Default)]
struct Queries(Arc<AtomicUsize>);
impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Queries {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}
impl Queries {
    fn take(&self) -> usize {
        self.0.swap(0, Ordering::Relaxed)
    }
}

async fn old_managed(app: &App, a: &Account, deleted: bool) -> Vec<Value> {
    let rows: Vec<Value> =
        sqlx::query_scalar("SELECT state FROM interfaces ORDER BY updated_at DESC, interface_id")
            .fetch_all(&app.db)
            .await
            .unwrap();
    let mut interfaces = Vec::new();
    for state in rows {
        let i = app.config.interface(state).unwrap();
        if deleted {
            if let Some(at) = i.deleted_at
                && i.has_permission(a, Permission::Manage)
            {
                interfaces.push(json!({"interface_id":i.interface_id,"name":i.name,"revision":i.revision,"deleted_at":at,"restore_until":at+RECOVERY_SECONDS}));
            }
        } else if i.permits(a, Permission::Read) {
            let pending: Option<(String, String)> = sqlx::query_as("SELECT o.action,o.actor_uuid FROM interfaces i JOIN operations o ON i.pending_operation=o.id WHERE i.interface_id=$1")
                .bind(&i.interface_id).fetch_optional(&app.db).await.unwrap();
            interfaces.push(management_view(&i, a, pending).unwrap());
        }
    }
    interfaces
}
async fn old_known(app: &App, uuid: &str) -> Vec<Value> {
    let rows=sqlx::query("SELECT CASE WHEN actor_uuid=$1 THEN detail->>'target_uuid' ELSE actor_uuid END peer,count(*) FILTER(WHERE actor_uuid=$1)::bigint sent,count(*) FILTER(WHERE detail->>'target_uuid'=$1)::bigint received,max(created_at)::text last_invited_at FROM events WHERE action='creator_invited' AND (actor_uuid=$1 OR detail->>'target_uuid'=$1) AND detail->>'target_uuid' IS NOT NULL AND detail->>'target_uuid' NOT LIKE 'org:%' GROUP BY peer ORDER BY 2*count(*) FILTER(WHERE actor_uuid=$1)+count(*) FILTER(WHERE detail->>'target_uuid'=$1) DESC,max(created_at) DESC LIMIT 1000").bind(uuid).fetch_all(&app.db).await.unwrap();
    let mut items = Vec::new();
    for row in rows {
        let peer: String = row.get("peer");
        if peer == uuid {
            continue;
        }
        let profile: Option<Value> = sqlx::query_scalar(
            "SELECT target FROM invitations WHERE target_uuid=$1 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&peer)
        .fetch_optional(&app.db)
        .await
        .unwrap();
        let profile=match profile {Some(p)=>p,None=>sqlx::query_scalar::<_,Value>("SELECT c FROM interfaces i CROSS JOIN LATERAL jsonb_array_elements(i.state->'creators') c WHERE c->>'uuid'=$1 LIMIT 1").bind(&peer).fetch_optional(&app.db).await.unwrap().unwrap_or(json!({}))};
        let profile = app.config.current_links(profile);
        items.push(json!({"uuid":peer,"id":profile["id"],"display_name":profile["display_name"],"pfp_url":profile["pfp_url"],"sent":row.get::<i64,_>("sent"),"received":row.get::<i64,_>("received"),"last_invited_at":row.get::<String,_>("last_invited_at")}));
    }
    items
}

fn person(name: &str) -> Account {
    Account {
        uuid: name.into(),
        id: format!("c:{name}"),
        display_name: format!("{name} 🥔"),
        ..actor_fixture()
    }
}
/// `permissions` are for interfaces; without any, the organization does not use them at all.
fn member(org: &str, admin: bool, permissions: Option<&[Permission]>) -> OrganizationContext {
    OrganizationContext {
        org_id: org.into(),
        admin,
        teams: BTreeSet::from(["team".into()]),
        permissions: permissions
            .map(|p| (ResourceKind::Interfaces, p.iter().copied().collect()))
            .into_iter()
            .collect(),
        ..Default::default()
    }
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn my_interfaces_are_the_same_as_before_with_one_query() {
    let (app, _, task, admin, name) = setup(0).await;
    let queries = Queries::default();
    let _guard = tracing_subscriber::registry()
        .with(queries.clone())
        .set_default();
    let (ada, ben, cleo) = (person("ada"), person("ben"), person("cleo"));
    // Every mix of creators, owner, co-authors, and deleted or not. The rest takes turns.
    let mut n = 0;
    for creators in [vec![&ada], vec![&ben], vec![&ben, &ada], vec![]] {
        for owner in [
            None,
            Some("alpha"),
            Some("beta"),
            Some("gamma"),
            Some("delta"),
        ] {
            for authors in [vec![], vec!["alpha"], vec!["gamma", "beta"], vec!["delta"]] {
                for deleted in [false, true] {
                    n += 1;
                    let id = format!("interface-{n}");
                    let grants = [
                        json!([]),
                        json!([{"subject":{"type":"account","id":"ada"},"permissions":["manage"]}]),
                        json!([{"subject":{"type":"team","id":"team"},"permissions":["edit"]}]),
                    ];
                    let visibility = ["public", "organization"][n % 2];
                    let mut state = json!({"interface_id":id,"name":format!("Interface {n}"),"creators":creators,
                        "organization_id":owner,"author_organizations":authors,"organization_access":{"grants":grants[n % 3]},
                        "visibility":visibility,"published":n % 5 < 2,"revision":n});
                    if deleted {
                        state["deleted_at"] = json!(1_790_000_000 + n);
                    }
                    if n % 7 != 0 {
                        // As this server saves it. The others are as old servers saved them.
                        let i: Interface = serde_json::from_value(state).unwrap();
                        state = serde_json::to_value(i).unwrap();
                    } else if owner.is_none() && authors.is_empty() {
                        let state = state.as_object_mut().unwrap();
                        state.remove("organization_id");
                        state.remove("author_organizations");
                    }
                    let pending = (n % 5 == 3).then(Uuid::new_v4);
                    // Three at a time have the same date.
                    sqlx::query("INSERT INTO interfaces(interface_id,state,revision,pending_operation,updated_at) VALUES($1,$2,1,$3,'2026-12-01'::timestamptz+$4*interval '1 hour')")
                        .bind(&id).bind(&state).bind(pending).bind((n * 37 % 160 / 3) as i32).execute(&app.db).await.unwrap();
                    if let Some(operation) = pending {
                        sqlx::query("INSERT INTO operations(id,actor_uuid,key,request_hash,target_id,proposed_state,action) VALUES($1,$2,$3,'',$4,$5,'update')")
                            .bind(operation).bind(["ada","ben"][n / 4 % 2]).bind(&id).bind(&id).bind(&state).execute(&app.db).await.unwrap();
                    }
                }
            }
        }
    }
    let with = |person: &Account, organizations: Vec<OrganizationContext>| Account {
        publishing: Context {
            account_uuid: person.uuid.clone(),
            organizations,
        },
        ..person.clone()
    };
    let reader = with(
        &ada,
        vec![
            member("alpha", false, Some(&[Permission::Read])),
            member("beta", true, Some(&[])),
            member("gamma", false, None),
        ],
    );
    for (who, person, some) in [
        ("creator, reader and admin", &reader, true),
        ("creator while Organizations is away", &ada, true),
        ("another creator", &ben, true),
        (
            "no creator, but a member with rights by team",
            &with(&cleo, vec![member("alpha", false, Some(&[]))]),
            true,
        ),
        (
            "no creator, but an admin",
            &with(&cleo, vec![member("delta", true, Some(&[]))]),
            true,
        ),
        (
            "a member of an organization without interfaces",
            &with(&cleo, vec![member("gamma", true, None)]),
            false,
        ),
        ("nobody", &cleo, false),
    ] {
        for deleted in [false, true] {
            queries.take();
            let old = old_managed(&app, person, deleted).await;
            let before = queries.take();
            let new = managed(&app, person, deleted).await.unwrap();
            let after = queries.take();
            println!(
                "{who}, deleted {deleted}: {} interfaces, {before} queries before, {after} now",
                new.len()
            );
            assert_eq!(new, old, "{who}, deleted {deleted}");
            // Nobody may restore something with less than the right to manage it.
            assert!(deleted || new.is_empty() != some, "{who}");
            assert_eq!(after, 1);
            assert_eq!(before, if deleted { 1 } else { 1 + old.len() });
        }
    }
    cleanup(app, task, admin, name).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; run with deploy/pods/with-services.sh and --ignored"]
async fn people_are_the_same_as_before_with_one_query() {
    let (app, _, task, admin, name) = setup(0).await;
    let queries = Queries::default();
    let _guard = tracing_subscriber::registry()
        .with(queries.clone())
        .set_default();
    let people: Vec<Account> = (0..12)
        .map(|n| Account {
            pfp_url: Some(format!(
                "https://accounts.teamofsilicons.com/v1/files/{n}.png"
            )),
            ..person(&format!("person-{n}"))
        })
        .collect();
    // Person 11 has no interface and no invitation: only an event is left.
    for n in 0..11 {
        let creators = [&people[n], &people[(n + 1) % 11]];
        sqlx::query("INSERT INTO interfaces(interface_id,state,revision) VALUES($1,$2,1)")
            .bind(format!("interface-{n}"))
            .bind(json!({"interface_id":format!("interface-{n}"),"name":"","creators":creators}))
            .execute(&app.db)
            .await
            .unwrap();
    }
    for n in 0..200_usize {
        let (from, to) = (n * n % 12, n * 7 % 12);
        let target = match n % 9 {
            0 => json!("org:alpha"),
            1 => Value::Null,
            _ => json!(people[to].uuid),
        };
        let action = ["creator_invited", "creator_left"][usize::from(n % 11 == 0)];
        sqlx::query("INSERT INTO events(interface_id,actor_uuid,action,detail,created_at) VALUES($1,$2,$3,$4,'2026-12-01'::timestamptz+$5*interval '1 minute')")
            .bind(format!("interface-{}", n % 11)).bind(&people[from].uuid).bind(action).bind(json!({"target_uuid":target})).bind(n as i32)
            .execute(&app.db).await.unwrap();
        // Some people are known from invitations, the latest one counts, and others only as creators.
        if to % 3 == 0 && to < 11 {
            let mut profile = people[to].clone();
            profile.display_name = format!("Name {n}");
            sqlx::query("INSERT INTO invitations(id,interface_id,inviter_uuid,target_uuid,target,created_at) VALUES($1,$2,$3,$4,$5,'2026-12-01'::timestamptz+$6*interval '1 minute') ON CONFLICT DO NOTHING")
                .bind(Uuid::new_v4()).bind(format!("interface-{}", n % 11)).bind(&people[from].uuid).bind(&people[to].uuid)
                .bind(serde_json::to_value(profile).unwrap()).bind((n * 31 % 200) as i32).execute(&app.db).await.unwrap();
        }
    }
    let mut most = 0;
    for uuid in people.iter().map(|p| p.uuid.as_str()).chain(["nobody"]) {
        queries.take();
        let old = old_known(&app, uuid).await;
        let before = queries.take();
        let new = known(&app, uuid).await.unwrap();
        let after = queries.take();
        println!(
            "{uuid}: {} people, {before} queries before, {after} now",
            new.len()
        );
        assert_eq!(new, old, "{uuid}");
        assert_eq!(after, 1);
        assert!(new.iter().all(|p| p["uuid"] != uuid));
        most = most.max(new.len());
    }
    assert!(most > 3, "the made-up data has too few people: {most}");
    assert!(known(&app, "nobody").await.unwrap().is_empty());
    cleanup(app, task, admin, name).await;
}
