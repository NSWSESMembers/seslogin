//! Invariants of the committed local-stack fixtures in `local/seed/`.
//!
//! These files are hand-edited, and several of their values are *paired* — a token's
//! plaintext with its sha256, a kiosk's private key with the public half on its session,
//! an id in a fixture with the same id documented in DEVELOPMENT.md. Nothing enforced any
//! of that, so any half could be changed on its own and the break would only surface as a
//! confusing 401 the next time somebody ran the stack.
//!
//! Needs no AWS and no network: it reads the JSON and checks it against itself.

use std::collections::HashSet;
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The plaintext tokens DEVELOPMENT.md tells people to use. The fixtures store only their
/// hashes, exactly as production does, so this is the only place the two can be compared.
const USER_TOKENS: &[(&str, &str)] = &[
    ("TestSuperUsr", "slu_TokenSuperUsr.localdev-super"),
    ("TestUnitUser", "slu_TokenUnitUser.localdev-testunit"),
    ("TestReadOnlyU", "slu_TokenReadOnly.localdev-readonly"),
];

/// Identifiers the docs hand out as things to type or navigate to. Rename one and the docs
/// must be renamed with it. Deliberately not every id in the fixture: the docs identify
/// members by SES number rather than record id, so Bob's and the cross-unit member's ids
/// are theirs to change freely.
const DOCUMENTED: &[&str] = &[
    "TestAUnit001",
    "TestBUnit001",
    "TestAMember1",
    "TestAKiosk02",
    "10000001",
    "10000002",
    "20000001",
    "20000002",
];

fn repo_root() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
}

fn read_json(rel: &str) -> Value {
    let path = repo_root().join(rel);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parsing {}: {e}", path.display()))
}

fn rows<'a>(doc: &'a Value, table: &str) -> &'a [Value] {
    doc["tables"][table]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// The `{"S": "..."}` wire shape the fixtures are written in.
fn s(row: &Value, attr: &str) -> Option<String> {
    row[attr]["S"].as_str().map(str::to_owned)
}

fn id(row: &Value) -> String {
    s(row, "id").expect("every fixture row needs an id")
}

/// A row's key: its `id`, or for `kiosk_key`, which is keyed by it, its `fingerprint`.
fn row_key(row: &Value) -> String {
    s(row, "id")
        .or_else(|| s(row, "fingerprint"))
        .expect("every fixture row needs an id or a fingerprint")
}

fn synthetic() -> Value {
    read_json("local/seed/synthetic.json")
}

#[test]
fn from_prod_holds_reference_data_only() {
    let doc = read_json("local/seed/from-prod.json");
    let tables: HashSet<&str> = doc["tables"]
        .as_object()
        .expect("tables object")
        .keys()
        .map(String::as_str)
        .collect();

    // Locations and members are invented in synthetic.json. If they reappear here, someone
    // has pointed the extract back at production rows.
    assert_eq!(
        tables,
        HashSet::from(["category", "nitc_group"]),
        "from-prod.json should carry reference data only"
    );

    // The extract refuses to write these; this is the belt to that pair of braces, and it
    // catches a fixture edited by hand as well as one that was generated.
    let text = serde_json::to_string(&doc).unwrap();
    for attr in ["email", "ses_api_person_id"] {
        assert!(
            !text.contains(attr),
            "from-prod.json contains {attr} — this repo is public"
        );
    }
}

#[test]
fn synthetic_references_resolve() {
    let doc = synthetic();
    let locations: HashSet<String> = rows(&doc, "location").iter().map(id).collect();
    let users: HashSet<String> = rows(&doc, "user").iter().map(id).collect();

    for person in rows(&doc, "person") {
        let loc = s(person, "location_id").expect("person.location_id");
        assert!(
            locations.contains(&loc),
            "person {} points at missing location {loc}",
            id(person)
        );
    }

    for session in rows(&doc, "session") {
        let loc = s(session, "location_id").expect("session.location_id");
        assert!(
            locations.contains(&loc),
            "session {} points at missing location {loc}",
            id(session)
        );
    }

    for token in rows(&doc, "user_token") {
        let user = s(token, "user_id").expect("user_token.user_id");
        assert!(
            users.contains(&user),
            "user_token {} points at missing user {user}",
            id(token)
        );
    }

    for user in rows(&doc, "user") {
        for attr in ["location_grants", "location_read_only_grants"] {
            for grant in user[attr]["SS"].as_array().unwrap_or(&vec![]) {
                let loc = grant.as_str().expect("grant entries are strings");
                assert!(
                    locations.contains(loc),
                    "user {} is granted missing location {loc} in {attr}",
                    id(user)
                );
            }
        }
    }
}

/// `demo.json` sits on top of synthetic.json and from-prod.json: everything it points at must exist in the three,
/// every relative time must parse, and nothing in it may look like a real person's address.
#[test]
fn demo_references_resolve_and_times_parse() {
    let demo = read_json("local/seed/demo.json");
    let base = synthetic();
    let prod = read_json("local/seed/from-prod.json");
    let ids = |table: &str| -> HashSet<String> {
        rows(&base, table)
            .iter()
            .chain(rows(&demo, table))
            .map(id)
            .collect()
    };
    let (locations, people, sessions) = (ids("location"), ids("person"), ids("session"));
    let categories: HashSet<String> = rows(&prod, "category").iter().map(id).collect();

    let mut seen = HashSet::new();
    for table in demo["tables"].as_object().expect("tables").keys() {
        for row in rows(&demo, table) {
            assert!(
                seen.insert(row_key(row)),
                "{} appears twice in demo.json",
                row_key(row)
            );
            assert!(
                !rows(&base, table)
                    .iter()
                    .any(|b| row_key(b) == row_key(row)),
                "demo.json's {} would overwrite synthetic.json's",
                row_key(row)
            );
            for (attr, value) in row.as_object().expect("row") {
                if let Some(n) = value["N"]
                    .as_str()
                    .filter(|n| n.starts_with(char::is_alphabetic))
                {
                    let now = chrono::Utc::now();
                    seslogin::local_dev::resolve_relative_time(n, now)
                        .unwrap_or_else(|e| panic!("{}.{attr}: {e}", row_key(row)));
                }
            }
        }
    }

    for person in rows(&demo, "person") {
        assert!(locations.contains(&s(person, "location_id").expect("person.location_id")));
    }
    for session in rows(&demo, "session") {
        assert!(locations.contains(&s(session, "location_id").expect("session.location_id")));
    }
    // A key's fingerprint is the SHA-256 of its public key, as enrolment computes it.
    for key in rows(&demo, "kiosk_key") {
        let spki = s(key, "public_key").expect("kiosk_key.public_key");
        let der = BASE64.decode(spki).expect("public_key is base64");
        assert_eq!(
            Some(hex::encode(Sha256::digest(der))),
            s(key, "fingerprint"),
            "kiosk_key row's fingerprint does not match its public_key"
        );
    }
    for user in rows(&demo, "user") {
        let email = s(user, "email").expect("user.email");
        assert!(
            email.ends_with("@seslogin.test"),
            "{email} is not an invented address"
        );
        for attr in ["location_grants", "location_read_only_grants"] {
            for grant in user[attr]["SS"].as_array().unwrap_or(&vec![]) {
                assert!(
                    locations.contains(grant.as_str().expect("grant")),
                    "user {} grant {grant}",
                    id(user)
                );
            }
        }
    }
    for period in rows(&demo, "period") {
        let pid = id(period);
        assert!(
            locations.contains(&s(period, "location_id").expect("period.location_id")),
            "{pid}"
        );
        match s(period, "person_id") {
            Some(person) => assert!(
                people.contains(&person),
                "{pid} points at missing person {person}"
            ),
            None => assert!(
                s(period, "guest_name").is_some(),
                "{pid} has neither person_id nor guest_name"
            ),
        }
        if let Some(category) = s(period, "category_id") {
            assert!(
                categories.contains(&category),
                "{pid} points at missing category {category}"
            );
        }
        for attr in ["signed_in_session_id", "signed_out_session_id"] {
            if let Some(session) = s(period, attr) {
                assert!(
                    sessions.contains(&session),
                    "{pid}.{attr} points at missing session {session}"
                );
            }
        }
        // The sparse indexes, as the app writes them: open periods in location_open, live ones in location_live.
        let deleted = period.get("deleted").is_some();
        assert_eq!(
            period.get("location_open").is_some(),
            period.get("end_time").is_none() && !deleted,
            "{pid}: location_open must mark exactly the open, undeleted periods"
        );
        assert_eq!(
            period.get("location_live").is_some(),
            !deleted,
            "{pid}: location_live must mark undeleted periods"
        );
    }
}

#[test]
fn person_emails_carry_their_email_key() {
    // Tally sign-in finds members through `email_key-index`, which only `update_person`
    // writes; a fixture row is written raw, so it must carry the key itself.
    for person in rows(&synthetic(), "person") {
        assert_eq!(
            s(person, "email_key"),
            s(person, "email").map(|e| seslogin::db::email_key(&e)),
            "person {}",
            id(person)
        );
    }
}

#[test]
fn every_session_holds_a_key() {
    for session in rows(&synthetic(), "session") {
        // Kiosks authenticate only by signing with an enrolled key, so a keyless seeded
        // session could never be used.
        assert!(
            s(session, "key_fingerprint").is_some(),
            "session {} has no key_fingerprint",
            id(session)
        );

        let config = s(session, "config").expect("session.config");
        serde_json::from_str::<Value>(&config)
            .unwrap_or_else(|e| panic!("session {} has an unparseable config: {e}", id(session)));
    }
}

#[test]
fn user_token_hashes_match_their_documented_plaintexts() {
    let doc = synthetic();
    for (user_id, plaintext) in USER_TOKENS {
        let token = rows(&doc, "user_token")
            .iter()
            .find(|t| s(t, "user_id").as_deref() == Some(*user_id))
            .unwrap_or_else(|| panic!("no user_token seeded for {user_id}"));

        // `slu_<id>.<secret>`: verification looks the row up by the embedded id.
        let embedded_id = plaintext
            .strip_prefix("slu_")
            .and_then(|rest| rest.split_once('.'))
            .map(|(id, _)| id);
        assert_eq!(
            embedded_id,
            Some(id(token).as_str()),
            "user_token for {user_id} is not stored under the id its plaintext embeds"
        );

        let want = hex::encode(Sha256::digest(plaintext.as_bytes()));
        assert_eq!(
            s(token, "token_hash").expect("token_hash"),
            want,
            "user_token for {user_id} does not hash the plaintext DEVELOPMENT.md documents"
        );
    }
}

#[test]
fn kiosk_signing_key_matches_its_session() {
    let key = read_json("local/seed/kiosk-signing-key.json");
    let doc = synthetic();

    let session_id = key["session_id"].as_str().expect("session_id");
    let session = rows(&doc, "session")
        .iter()
        .find(|s_| id(s_) == session_id)
        .unwrap_or_else(|| panic!("kiosk-signing-key.json names missing session {session_id}"));

    let spki_b64 = key["public_key_spki_b64"]
        .as_str()
        .expect("public_key_spki_b64");
    let spki = BASE64.decode(spki_b64).expect("public key is base64 DER");

    assert_eq!(
        hex::encode(Sha256::digest(&spki)),
        key["fingerprint"].as_str().expect("fingerprint"),
        "fingerprint is not sha256 of the SPKI"
    );
    let key_row = rows(&doc, "kiosk_key")
        .iter()
        .find(|k| s(k, "session_id").as_deref() == Some(session_id))
        .unwrap_or_else(|| panic!("session {session_id} has no kiosk_key row"));
    assert_eq!(
        s(key_row, "public_key").as_deref(),
        Some(spki_b64),
        "session {session_id}'s kiosk_key row carries a different public key than the key file"
    );
    assert_eq!(
        s(session, "key_fingerprint").as_deref(),
        key["fingerprint"].as_str(),
        "session {session_id} carries a different fingerprint than the key file"
    );

    // The strings agreeing is not the same as the halves being a pair: derive the public
    // key from the private one and compare. This is what actually fails if the key is
    // regenerated and only one of the two files is updated.
    use p256::ecdsa::{SigningKey, VerifyingKey};
    use p256::pkcs8::{DecodePrivateKey, EncodePublicKey};

    let pkcs8 = BASE64
        .decode(key["private_key_pkcs8_b64"].as_str().expect("private key"))
        .expect("private key is base64 DER");
    let signing = SigningKey::from_pkcs8_der(&pkcs8).expect("private key is a P-256 PKCS8 key");
    let derived = VerifyingKey::from(&signing)
        .to_public_key_der()
        .expect("encoding the derived public key");

    assert_eq!(
        derived.as_bytes(),
        spki.as_slice(),
        "the committed private key does not derive the committed public key"
    );
}

#[test]
fn documented_ids_still_exist() {
    let synthetic_text = std::fs::read_to_string(repo_root().join("local/seed/synthetic.json"))
        .expect("reading synthetic.json");
    let docs = ["DEVELOPMENT.md", "CLAUDE.md"].map(|f| {
        std::fs::read_to_string(repo_root().join(f)).unwrap_or_else(|e| panic!("reading {f}: {e}"))
    });

    for name in DOCUMENTED {
        assert!(
            synthetic_text.contains(name),
            "{name} is documented but no longer in synthetic.json"
        );
        assert!(
            docs.iter().any(|d| d.contains(name)),
            "{name} is in the fixtures but named in neither DEVELOPMENT.md nor CLAUDE.md"
        );
    }

    for (_, plaintext) in USER_TOKENS {
        assert!(
            docs[0].contains(plaintext),
            "DEVELOPMENT.md no longer documents the token {plaintext}"
        );
    }
}

#[test]
fn devbar_offers_every_seeded_token() {
    let devbar = std::fs::read_to_string(repo_root().join("web/src/dev/DevBar.tsx"))
        .expect("reading DevBar.tsx");
    for (_, plaintext) in USER_TOKENS {
        assert!(
            devbar.contains(plaintext),
            "DevBar.tsx no longer offers the token {plaintext}"
        );
    }
}

#[test]
fn identifiers_hard_coded_in_the_examples_exist() {
    let synthetic_text = std::fs::read_to_string(repo_root().join("local/seed/synthetic.json"))
        .expect("reading synthetic.json");

    let dir = repo_root().join("local/examples");
    let mut checked = 0;
    let examples = std::fs::read_dir(&dir)
        .expect("reading local/examples")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("mjs"));
    // The web dev bar hard-codes the same kind of ids.
    for path in examples.chain([repo_root().join("web/src/dev/DevBar.tsx")]) {
        let text = std::fs::read_to_string(&path).expect("reading a file that names seed ids");

        // Seed ids (TestAUnit001, TestAKiosk02, ...) and SES numbers, which are what the
        // scripts print and navigate to. A fixture rename that misses them leaves a script
        // confidently telling you to scan a member who no longer exists.
        for token in text.split(|c: char| !c.is_ascii_alphanumeric()) {
            let looks_like_id = token.len() >= 10
                && token.starts_with("Test")
                && token.chars().all(|c| c.is_ascii_alphanumeric());
            let looks_like_member = token.len() == 8 && token.chars().all(|c| c.is_ascii_digit());
            if !(looks_like_id || looks_like_member) {
                continue;
            }
            assert!(
                synthetic_text.contains(token),
                "{} references {token}, which is not in synthetic.json",
                path.display()
            );
            checked += 1;
        }
    }
    assert!(
        checked > 0,
        "found no seed identifiers in local/examples — has the scan stopped matching?"
    );
}

/// Each key-enrolled kiosk has its `kiosk_key` row bound to it, as a bind leaves it, and
/// every row names a kiosk holding its key. The row decides which kiosk a key is
/// (plans/kiosk-key-binding.md): without it the set-up page doesn't recognise the
/// computer and it can't sign in.
#[test]
fn keyed_kiosks_have_their_kiosk_key_rows() {
    for doc in [synthetic(), read_json("local/seed/demo.json")] {
        let sessions = rows(&doc, "session");
        let keys = rows(&doc, "kiosk_key");
        for session in sessions {
            let Some(fingerprint) = s(session, "key_fingerprint") else {
                continue;
            };
            let row = keys
                .iter()
                .find(|k| s(k, "fingerprint").as_deref() == Some(fingerprint.as_str()))
                .unwrap_or_else(|| panic!("{} has no kiosk_key row", id(session)));
            assert_eq!(s(row, "session_id"), Some(id(session)));
            assert!(
                s(row, "public_key").is_some(),
                "{}'s kiosk_key row has no public key",
                id(session)
            );
            assert_eq!(
                s(session, "public_key"),
                None,
                "{} keeps a public_key: it belongs on the kiosk_key row",
                id(session)
            );
        }
        for key in keys {
            let holder = s(key, "session_id").expect("a seeded key row is bound");
            assert!(
                sessions.iter().any(|session| id(session) == holder
                    && s(session, "key_fingerprint") == s(key, "fingerprint")),
                "kiosk_key row for {holder} names a kiosk that doesn't hold its key"
            );
        }
    }
}
