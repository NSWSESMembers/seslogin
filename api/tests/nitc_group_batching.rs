//! The admin category and NITC group lists ask for every row's group and tags at once.
//! Those lookups must be batched, not one database read per row.

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_graphql::Request;

use common::{FakeDb, fake_app, seed_category};
use seslogin::app::MyApp;
use seslogin::auth::AuthInfo;
use seslogin::db;
use seslogin::graphql;
use seslogin::mockmail;
use seslogin::mockqueue;
use seslogin::mockrealtime;

type TestApp = MyApp<FakeDb, mockqueue::Handler, mockmail::Handler, mockrealtime::Handler>;

const ROWS: i32 = 30;
/// The expected number of reads is one; a little slack in case the DataLoader splits a batch.
const MAX_READS: usize = 3;
/// How long a batch waits for more rows. The usual 1ms can run out on a busy machine before
/// every row has asked, which splits the batch.
const BATCH_WAIT: Duration = Duration::from_millis(100);

/// `ROWS` categories, each in its own group with its own tag plus the shared tag 1000. Also
/// a category with no group, one whose group is gone, and a group with no tags.
fn app() -> Arc<TestApp> {
    let app = fake_app();
    {
        let mut groups = app.db.nitc_groups.lock().unwrap();
        let mut tags = app.db.nitc_tags.lock().unwrap();
        let mut add_group = |id: String, nitc_tag_ids: Vec<i32>| {
            groups.insert(
                id.clone(),
                db::NitcGroup {
                    id,
                    nitc_type: "Training".to_string(),
                    nitc_tag_ids,
                    created_at: None,
                    updated_at: None,
                },
            );
        };
        let tag = |id: i32| db::NitcTag {
            id,
            name: format!("Tag {id}"),
            primary_activity_name: "Training".to_string(),
        };
        tags.push(tag(1000));
        for i in 0..ROWS {
            // Out of order, and with a tag that no longer exists.
            add_group(format!("g{i}"), vec![1000, i, 9999]);
            tags.push(tag(i));
        }
        add_group("g-untagged".to_string(), vec![]);
    }
    let seed = |id: &str, group: Option<String>| {
        seed_category(&app, id, id, true);
        app.db
            .categories
            .lock()
            .unwrap()
            .get_mut(id)
            .unwrap()
            .nitc_group_id = group;
    };
    for i in 0..ROWS {
        seed(&format!("c{i}"), Some(format!("g{i}")));
    }
    seed("c-none", None);
    seed("c-gone", Some("g-gone".to_string()));
    Arc::new(app)
}

async fn run(app: &Arc<TestApp>, query: &str) -> serde_json::Value {
    let webauthn = webauthn_rs::prelude::WebauthnBuilder::new(
        "localhost",
        &url::Url::parse("http://localhost:5173").unwrap(),
    )
    .unwrap()
    .build()
    .unwrap();
    let schema = graphql::build_schema(app.clone(), Arc::new(webauthn));
    let response = schema
        .execute(
            Request::new(query)
                .data(AuthInfo::User {
                    id: "super".to_string(),
                    is_super: true,
                    location_grants: vec![],
                    location_read_only_grants: vec![],
                    token_id: None,
                    grant_id: None,
                })
                .data(app.clone())
                .data(graphql::get_dataloader(app.clone()).delay(BATCH_WAIT)),
        )
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    response.data.into_json().unwrap()
}

fn row<'a>(rows: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    rows.as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap()
}

#[tokio::test]
async fn listing_categories_batches_their_groups_and_tags() {
    let app = app();
    let data = run(
        &app,
        "{ categories { id nitcGroup { id sesTags { id name } } } }",
    )
    .await;

    for i in 0..ROWS {
        let group = &row(&data["categories"], &format!("c{i}"))["nitcGroup"];
        assert_eq!(group["id"], format!("g{i}"));
        assert_eq!(
            group["sesTags"],
            serde_json::json!([
                { "id": i.to_string(), "name": format!("Tag {i}") },
                { "id": "1000", "name": "Tag 1000" },
            ])
        );
    }
    assert!(row(&data["categories"], "c-none")["nitcGroup"].is_null());
    assert!(row(&data["categories"], "c-gone")["nitcGroup"].is_null());

    let group_reads = app.db.get_nitc_group_calls.load(Ordering::Relaxed);
    assert!(group_reads <= MAX_READS, "{group_reads} group reads");
    let tag_reads = app.db.list_nitc_tags_calls.load(Ordering::Relaxed);
    assert!(tag_reads <= MAX_READS, "{tag_reads} tag table reads");
}

#[tokio::test]
async fn listing_nitc_groups_batches_their_tags() {
    let app = app();
    let data = run(&app, "{ nitcGroups { id sesTags { id } } }").await;

    assert_eq!(
        row(&data["nitcGroups"], "g5")["sesTags"],
        serde_json::json!([{ "id": "5" }, { "id": "1000" }])
    );
    assert_eq!(
        row(&data["nitcGroups"], "g-untagged")["sesTags"],
        serde_json::json!([])
    );

    let tag_reads = app.db.list_nitc_tags_calls.load(Ordering::Relaxed);
    assert!(tag_reads <= MAX_READS, "{tag_reads} tag table reads");
}
