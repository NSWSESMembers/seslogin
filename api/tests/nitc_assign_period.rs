//! Phase 1 of the NITC export, when it is interrupted: whichever step fails, a retry must
//! still sync every event the period was on, or its member stays on the old one in SES.

mod common;

use std::sync::{Arc, Mutex};

use aws_sdk_sqs::config::retry::RetryConfig;
use aws_sdk_sqs::config::{BehaviorVersion, Credentials, Region};
use poem::http::StatusCode;
use poem::listener::TcpAcceptor;
use poem::web::Data;
use poem::{EndpointExt, Response, Route, Server, handler, post};
use serde_json::{Value, json};

use common::{FakeDb, fake_app, seed_category, seed_location, seed_period};
use seslogin::db;
use seslogin::nitc_export::{
    NitcClients, NitcConfig, PeriodAssignOutcome, SqsClients, assign_period,
};
use seslogin::ses_api::SesClient;

const START: u64 = 1_760_000_000;

/// The events whose sync was queued, in order, and which sends to refuse.
#[derive(Default)]
struct FakeSqs {
    queued: Vec<String>,
    sends: usize,
    fail_send: Option<usize>,
}

type SharedSqs = Arc<Mutex<FakeSqs>>;

#[handler]
fn send_message(request: String, Data(sqs): Data<&SharedSqs>) -> Response {
    let request: Value = serde_json::from_str(&request).unwrap();
    let mut sqs = sqs.lock().unwrap();
    sqs.sends += 1;
    if sqs.fail_send == Some(sqs.sends) {
        return StatusCode::BAD_REQUEST.into();
    }
    let body: Value = serde_json::from_str(request["MessageBody"].as_str().unwrap()).unwrap();
    let event_id = body["nitc_event_id"].as_str().unwrap();
    sqs.queued.push(event_id.to_string());
    Response::builder()
        .content_type("application/x-amz-json-1.0")
        .body(json!({ "MessageId": "m" }).to_string())
}

/// A member's finished period on the "old" group's event, whose category has since been
/// changed to one in the "new" group (or, with `new_group` `None`, in no group).
async fn moving_period(new_group: Option<&str>) -> (NitcClients<FakeDb>, NitcConfig, SharedSqs) {
    let app = fake_app();
    seed_location(&app, "loc", "Unit");
    {
        let mut locations = app.db.locations.lock().unwrap();
        let location = locations.get_mut("loc").unwrap();
        location.nitc_enabled = Some(0);
        location.ses_api_headquarters_id = Some("1".to_string());
    }
    seed_category(&app, "cat", "Training", true);
    app.db
        .categories
        .lock()
        .unwrap()
        .get_mut("cat")
        .unwrap()
        .nitc_group_id = new_group.map(str::to_string);
    let day = chrono::DateTime::from_timestamp(START as i64, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Australia::Sydney)
        .date_naive();
    let old = db::NitcEventStore::get_or_create_nitc_event_for_day(&app.db, "loc", "old", day)
        .await
        .unwrap();
    seed_period(
        &app,
        db::Period {
            id: "p".to_string(),
            person_id: Some("alice".to_string()),
            guest_name: None,
            location_id: "loc".to_string(),
            category_id: Some("cat".to_string()),
            start_time: START,
            end_time: Some(START + 3600),
            comment: None,
            signed_in_session_id: None,
            signed_out_session_id: None,
            version: 2,
            nitc_event_id: Some(old.id),
            nitc_participant_id: Some(9),
            nitc_exported_version: Some(1),
            deleted: None,
            created_at: Some(START),
            updated_at: Some(START),
        },
    );

    let sqs = SharedSqs::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = Route::new().at("/", post(send_message)).data(sqs.clone());
    let acceptor = TcpAcceptor::from_tokio(listener).unwrap();
    tokio::spawn(Server::new_with_acceptor(acceptor).run(server));

    let config = NitcConfig {
        dry_run: false,
        force: false,
        skip_queue: false,
        ses_api_base_url: "http://127.0.0.1:9".to_string(),
        ses_api_key: "unused".to_string(),
        nitc_queue_url: format!("{url}/queue"),
        max_retries: 0,
    };
    let client = aws_sdk_sqs::Client::from_conf(
        aws_sdk_sqs::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("ap-southeast-2"))
            .credentials_provider(Credentials::new("test", "test", None, None, "test"))
            .retry_config(RetryConfig::disabled())
            .endpoint_url(url)
            .build(),
    );
    let clients = NitcClients {
        db: app.db,
        ses: SesClient::new(config.ses_api_base_url.clone(), String::new(), 1, 0).unwrap(),
        sqs: SqsClients {
            client,
            queue_url: config.nitc_queue_url.clone(),
        },
    };
    (clients, config, sqs)
}

fn queued(sqs: &SharedSqs, group: &str) -> usize {
    let sqs = sqs.lock().unwrap();
    let marker = format!("/{group}/");
    sqs.queued.iter().filter(|id| id.contains(&marker)).count()
}

fn period(clients: &NitcClients<FakeDb>) -> db::Period {
    clients.db.periods.lock().unwrap()["p"].clone()
}

#[tokio::test]
async fn a_move_syncs_both_events_once() {
    let (clients, config, sqs) = moving_period(Some("new")).await;
    let outcome = assign_period("p", &config, &clients).await.unwrap();
    assert!(matches!(outcome, PeriodAssignOutcome::Assigned(id) if id.contains("/new/")));
    assert_eq!((queued(&sqs, "old"), queued(&sqs, "new")), (1, 1));

    let period = period(&clients);
    assert!(period.nitc_event_id.unwrap().contains("/new/"));
    assert_eq!(period.nitc_participant_id, None);
    assert_eq!(period.nitc_exported_version, Some(2));
}

#[tokio::test]
async fn a_move_interrupted_at_either_send_still_syncs_both_events_on_retry() {
    for fail_send in [1, 2] {
        let (clients, config, sqs) = moving_period(Some("new")).await;
        sqs.lock().unwrap().fail_send = Some(fail_send);
        assign_period("p", &config, &clients).await.unwrap_err();
        assert_eq!(period(&clients).nitc_exported_version, Some(1));

        assign_period("p", &config, &clients).await.unwrap();
        assert_eq!(queued(&sqs, "old"), 1, "send {fail_send} failed");
        assert_eq!(queued(&sqs, "new"), 1, "send {fail_send} failed");
        assert_eq!(period(&clients).nitc_exported_version, Some(2));
    }
}

#[tokio::test]
async fn a_detach_interrupted_at_the_send_still_syncs_the_event_on_retry() {
    let (clients, config, sqs) = moving_period(None).await;
    sqs.lock().unwrap().fail_send = Some(1);
    assign_period("p", &config, &clients).await.unwrap_err();
    assert!(period(&clients).nitc_event_id.is_some());

    let outcome = assign_period("p", &config, &clients).await.unwrap();
    assert!(matches!(outcome, PeriodAssignOutcome::Detached(_)));
    assert_eq!(queued(&sqs, "old"), 1);
    assert_eq!(period(&clients).nitc_event_id, None);
}
