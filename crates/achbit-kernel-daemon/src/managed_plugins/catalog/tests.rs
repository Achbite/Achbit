use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::json;

struct Fixture {
    market: Ed25519KeyPair,
    publisher: Ed25519KeyPair,
    trust: Trust,
}

fn keypair() -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let bytes = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    Ed25519KeyPair::from_pkcs8(bytes.as_ref()).unwrap()
}

fn sign(data: &Value, key: &Ed25519KeyPair) -> Vec<u8> {
    let bytes = serde_json::to_vec(data).unwrap();
    serde_json::to_vec(&json!({
        "payload":data, "signature":STANDARD.encode(key.sign(&bytes)),
    }))
    .unwrap()
}

impl Fixture {
    fn new() -> Self {
        let market = keypair();
        let publisher = keypair();
        let trust = Trust {
            market: market.public_key().as_ref().try_into().unwrap(),
            publisher: publisher.public_key().as_ref().try_into().unwrap(),
            url: reqwest::Url::parse("http://127.0.0.1:8135/v2/plugins.json").unwrap(),
        };
        Self {
            market,
            publisher,
            trust,
        }
    }

    fn release(&self, target: &str, version: &str) -> Release {
        let manifest = json!({
            "id":"achbit-pdf","schemaVersion":1,"publisherId":"achbite","manifestId":"pdf",
            "entry": if target.starts_with("windows-") {"achbit-plugin-pdf.exe"} else {"achbit-plugin-pdf"},
            "uri":"plugin://pdf@first-party","effect":"workspaceRead","hostApi":2,"runtime":"achbit.pdf-reader.process.v1",
            "target":target,"version":version,"sourceCommit":"a".repeat(40),"license":"MIT",
            "minGlibc": if target.starts_with("linux-") {json!([2,28])} else {Value::Null},
            "executableSha256":"b".repeat(64),"executableSize":100,"expiresAt":400
        });
        Release {
            version: version.into(),
            target: target.into(),
            executable_size: 100,
            executable_sha256: "b".repeat(64),
            manifest: String::from_utf8(sign(&manifest, &self.publisher)).unwrap(),
            sha256: format!("{:x}", Sha256::digest(format!("{target}:{version}"))),
            size: 75,
            download_url: Some(format!(
                "http://127.0.0.1:8135/achbit-pdf-{version}-{target}.zip"
            )),
        }
    }

    fn index(&self, releases: &[Release], revision: u64, revoked: &[String]) -> Vec<u8> {
        sign(
            &json!({"schemaVersion":2,"issuedAt":100,"expiresAt":300,
            "revision":revision,"revoked":revoked,"plugins":[{"id":"text-echo","kind":"guidance"},
             {"id":"achbit-pdf","kind":"cli","publisherId":"achbite","versions":releases}]}),
            &self.market,
        )
    }
}

#[test]
fn signed_index_filters_target_orders_numeric_versions_and_rejects_duplicate_releases() {
    let f = Fixture::new();
    let other = if target().starts_with("windows-") {
        "linux-arm64"
    } else {
        "windows-x64"
    };
    let releases = [
        f.release(&target(), "1.2.0"),
        f.release(other, "2.0.0"),
        f.release(&target(), "1.10.0"),
    ];
    let bytes = f.index(&releases, 1, &[]);
    let (_, catalog) = parse_index(&bytes, &f.trust, Some(200)).unwrap();
    assert_eq!(
        catalog.releases(NativePlugin::Pdf),
        [releases[2].clone(), releases[0].clone()]
    );
    let duplicate = f.index(&[releases[0].clone(), releases[0].clone()], 1, &[]);
    assert!(parse_index(&duplicate, &f.trust, Some(200)).is_err());
    for malformed in ["01.2.0", "1.2", "1..0", "v1.2.3", "1.2.3.0", "-1.0.1"] {
        assert!(version(malformed).is_err());
    }
}

#[test]
fn index_and_publisher_have_different_authority_and_fixed_effect() {
    let f = Fixture::new();
    let mut release = f.release(&target(), "1.0.0");
    let index = f.index(&[release.clone()], 1, &[]);
    assert!(parse_index(&index, &f.trust, Some(301)).is_err());
    let mut tampered: Value = serde_json::from_slice(&index).unwrap();
    tampered["payload"]["revision"] = json!(2);
    assert!(parse_index(&serde_json::to_vec(&tampered).unwrap(), &f.trust, Some(200)).is_err());
    let original: Manifest = signed(release.manifest.as_bytes(), &f.trust.publisher).unwrap();
    assert_eq!(original.id, "achbit-pdf");
    assert!(signed::<Manifest>(release.manifest.as_bytes(), &f.trust.market).is_err());
    let body: Value = serde_json::from_str(&release.manifest).unwrap();
    for (field, change) in [
        ("effect", json!("external")),
        ("uri", json!("plugin://github@first-party")),
        ("hostApi", json!(3)),
        ("entry", json!("../achbit-plugin-pdf")),
        ("executableSize", json!(99)),
    ] {
        let mut changed = body["payload"].clone();
        changed[field] = change;
        release.manifest = String::from_utf8(sign(&changed, &f.publisher)).unwrap();
        assert!(
            release.verify(NativePlugin::Pdf, &f.trust).is_err(),
            "{field}"
        );
    }
}

#[test]
fn remembered_revocation_blocks_rewrap_and_catalog_rollback_but_not_unrelated_updates() {
    let f = Fixture::new();
    let old = f.release(&target(), "1.2.3");
    let new = f.release(&target(), "1.2.4");
    let releases = [old.clone(), new.clone()];
    let (initial, _) = parse_index(&f.index(&releases, 1, &[]), &f.trust, Some(200)).unwrap();
    let (latest, catalog) = parse_index(
        &f.index(&releases, 2, &[old.sha256.clone()]),
        &f.trust,
        None,
    )
    .unwrap();
    assert!(latest.supersedes(&initial).is_ok());
    assert!(initial.supersedes(&latest).is_err());
    assert_eq!(catalog.releases(NativePlugin::Pdf), [new.clone()]);
    assert!(latest.check(NativePlugin::Pdf, &old).is_err());
    assert!(latest.check(NativePlugin::Pdf, &new).is_ok());
    let mut repacked = old;
    repacked.sha256 = "1".repeat(64);
    assert!(latest.check(NativePlugin::Pdf, &repacked).is_err());
    let (replacement, _) = parse_index(&f.index(&[repacked], 3, &[]), &f.trust, Some(200)).unwrap();
    assert!(replacement.supersedes(&initial).is_err());
    let (unrevoke, _) = parse_index(&f.index(&releases, 4, &[]), &f.trust, Some(200)).unwrap();
    assert!(unrevoke.supersedes(&latest).is_err());
}

#[test]
fn a_version_cannot_disappear_then_return_with_different_bytes() {
    let f = Fixture::new();
    let old = f.release("linux-arm64", "1.0.0");
    let next = f.release("linux-arm64", "1.0.1");
    let snapshot = |releases: &[Release], revision: u64| {
        parse_index(&f.index(releases, revision, &[]), &f.trust, Some(200))
            .unwrap()
            .0
    };
    let original = snapshot(std::slice::from_ref(&old), 1);
    let missing = snapshot(std::slice::from_ref(&next), 2);
    assert!(missing.supersedes(&original).is_err());
    assert!(snapshot(&[], 2).supersedes(&original).is_err());
    let retained = snapshot(&[old.clone(), next.clone()], 2);
    assert!(retained.supersedes(&original).is_ok());
    let mut changed = old;
    changed.sha256 = "f".repeat(64);
    let reused = snapshot(&[changed, next], 3);
    assert!(reused.supersedes(&original).is_err());
    assert!(reused.supersedes(&retained).is_err());
}

#[test]
fn publisher_url_cannot_switch_origins_or_redirect_a_local_install() {
    let f = Fixture::new();
    let mut release = f.release(&target(), "1.0.0");
    let url = release.download_url.clone().unwrap();
    assert!(f.trust.download_url(NativePlugin::Pdf, &release).is_ok());
    for invalid in [
        url.replace("8135", "8136"),
        url.replace("127.0.0.1", "user@127.0.0.1"),
        url.replace("-1.0.0-", "-2.0.0-"),
        url.clone() + "?token=secret",
    ] {
        release.download_url = Some(invalid);
        assert!(f.trust.download_url(NativePlugin::Pdf, &release).is_err());
    }
}

#[test]
fn signed_reader_contracts_cannot_swap_identities_or_share_withdrawals() {
    let f = Fixture::new();
    let pdf = f.release(&target(), "1.0.0");
    let mut arxiv = pdf.clone();
    let original: Value = serde_json::from_str(&pdf.manifest).unwrap();
    let mut body = original["payload"].clone();
    body["id"] = json!("achbit-arxiv");
    body["manifestId"] = json!("arxiv");
    body["uri"] = json!("plugin://arxiv@first-party");
    body["entry"] = json!(format!("achbit-arxiv{}", std::env::consts::EXE_SUFFIX));
    body["effect"] = json!("networkRead");
    body["runtime"] = json!("achbit.arxiv.process.v1");
    arxiv.manifest = String::from_utf8(sign(&body, &f.publisher)).unwrap();
    arxiv.sha256 = "a".repeat(64);
    arxiv.download_url = Some(
        pdf.download_url
            .as_ref()
            .unwrap()
            .replace("achbit-pdf-", "achbit-arxiv-"),
    );

    let index = |version: u64, release: &Release, revoke: Vec<String>| {
        let legacy: Value =
            serde_json::from_slice(&f.index(std::slice::from_ref(&pdf), version, &[])).unwrap();
        let mut payload = legacy["payload"].clone();
        payload["plugins"].as_array_mut().unwrap().push(json!({
            "id":"achbit-arxiv","publisherId":"achbite","kind":"cli","versions":[release],
            "revoked":revoke
        }));
        sign(&payload, &f.market)
    };
    let parse = |bytes: &[u8]| parse_index(bytes, &f.trust, Some(200));
    assert!(parse(&index(1, &pdf, vec![])).is_err());
    assert!(arxiv.verify(NativePlugin::Pdf, &f.trust).is_err());
    assert!(pdf.verify(NativePlugin::Arxiv, &f.trust).is_err());
    assert!(f.trust.download_url(NativePlugin::Arxiv, &pdf).is_err());
    assert!(parse(&index(1, &arxiv, vec![pdf.sha256.clone()])).is_err());

    let (both, catalog) = parse(&index(1, &arxiv, vec![])).unwrap();
    assert_eq!(
        catalog.releases(NativePlugin::Pdf),
        std::slice::from_ref(&pdf)
    );
    assert_eq!(
        catalog.releases(NativePlugin::Arxiv),
        std::slice::from_ref(&arxiv)
    );
    let (revoked, catalog) = parse(&index(2, &arxiv, vec![arxiv.sha256.clone()])).unwrap();
    assert!(revoked.supersedes(&both).is_ok());
    assert!(revoked.check(NativePlugin::Pdf, &pdf).is_ok());
    assert!(revoked.check(NativePlugin::Arxiv, &arxiv).is_err());
    assert!(catalog.releases(NativePlugin::Arxiv).is_empty());
    assert_eq!(
        catalog.releases(NativePlugin::Pdf),
        std::slice::from_ref(&pdf)
    );
    assert!(parse(&index(3, &arxiv, vec![]))
        .unwrap()
        .0
        .supersedes(&revoked)
        .is_err());
    body["effect"] = json!("workspaceRead");
    arxiv.manifest = String::from_utf8(sign(&body, &f.publisher)).unwrap();
    assert!(parse(&index(3, &arxiv, vec![])).is_err());
}

#[test]
fn synchronous_tool_worker_observes_cancellation_before_sending_index_request() {
    let fixture = Fixture::new();
    let (signal, mut cancelled) = tokio::sync::watch::channel(());
    signal.send_replace(());
    assert_eq!(
        fixture.trust.index(&mut cancelled).unwrap_err(),
        "Operation cancelled"
    );
}

#[test]
fn discovery_uses_only_fresh_signed_availability_and_keeps_offline_withdrawals() {
    let f = Fixture::new();
    let r = f.release(&target(), "1.0.0");
    for fresh_at in [Some(200), None] {
        let (snapshot, _) =
            parse_index(&f.index(&[r.clone()], 1, &[]), &f.trust, fresh_at).unwrap();
        assert_eq!(snapshot.availability(NativePlugin::Pdf, 200), Some(true));
        assert_eq!(
            snapshot.availability(NativePlugin::Github, 200),
            Some(false)
        );
        assert_eq!(snapshot.availability(NativePlugin::Github, 300), None);
        let (withdrawn, _) = parse_index(
            &f.index(&[r.clone()], 2, &[r.sha256.clone()]),
            &f.trust,
            fresh_at,
        )
        .unwrap();
        assert_eq!(withdrawn.availability(NativePlugin::Pdf, 200), Some(false));
        assert_eq!(withdrawn.availability(NativePlugin::Pdf, 300), None);
        assert!(withdrawn.check(NativePlugin::Pdf, &r).is_err());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn baseline_identity_is_distinct_from_the_machine_abi() {
    let f = Fixture::new();
    let mut item = f.release(&target(), "1.0.0");
    let mut descriptor = serde_json::from_str::<Value>(&item.manifest).unwrap()["payload"].clone();
    descriptor["minGlibc"] = json!([999, 0]);
    item.manifest = String::from_utf8(sign(&descriptor, &f.publisher)).unwrap();
    let bytes = f.index(&[item.clone()], 1, &[]);
    let (snapshot, catalog) = parse_index(&bytes, &f.trust, None).unwrap();
    assert!(catalog.releases(NativePlugin::Pdf).is_empty());
    verify_identity(NativePlugin::Pdf, &item, &snapshot, &catalog).unwrap();
    item.executable_size += 1;
    assert!(verify_identity(NativePlugin::Pdf, &item, &snapshot, &catalog).is_err());
}

#[cfg(unix)]
#[test]
fn redirected_cache_and_registry_cannot_be_treated_as_a_new_user() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("plugins/managed");
    fs::create_dir_all(&store).unwrap();
    let cache = store.join("marketplace-v2.json");
    assert!(open_snapshot(&cache).unwrap().is_none());
    symlink("missing", &cache).unwrap();
    assert!(open_snapshot(&cache).is_err());
    symlink("missing", store.join("registry-v2.sqlite3")).unwrap();
    assert!(super::super::store::registry(&store).is_err());
    let directory = store.join("bad");
    fs::create_dir(&directory).unwrap();
    assert!(open_snapshot(&directory).is_err());
}
