use super::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

struct Fixture {
    root: std::path::PathBuf,
    backend: PackagedBackend,
    busy: Arc<AtomicBool>,
    calls: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
}

#[test]
fn browser_project_scope_cannot_escape_the_verified_host_or_mutate_it() {
    let root = std::env::temp_dir();
    let host = HostClient::fixture_for_frontend_tests(&root);
    let id = "11111111-1111-1111-1111-111111111111";
    let scoped = host
        .for_browser_url(&format!("{}?workspace={id}", host.browser_url()))
        .unwrap();
    assert_eq!(scoped.prefix, format!("/workspace/{id}"));
    assert!(
        scoped
            .for_browser_url(&host.browser_url())
            .unwrap()
            .prefix
            .is_empty()
    );
    assert_eq!(scoped.instance, host.instance);
    assert_eq!(scoped.root, host.root);
    assert!(host.prefix.is_empty());
    for url in [
        "http://example.com/",
        "http://127.0.0.1:2/",
        "https://127.0.0.1:1/",
        "http://user@127.0.0.1:1/",
        "http://127.0.0.1:1/api/host.stop",
        "http://127.0.0.1:1/?workspace=../escape",
        "http://127.0.0.1:1/?workspace=default&workspace=default",
    ] {
        assert!(host.for_browser_url(url).is_err(), "{url}");
    }
}

#[test]
fn host_reconcile_preserves_build_error_presentation_without_takeover() {
    let description = json!({"build_kind":"development", "build_fingerprint":"other",
        "product_version":super::super::build_identity::product_version()});
    let mut fixture = Fixture::new(description, None);
    fixture.backend.policy = BuildMatchPolicy::Backend {
        fingerprint: "client".into(),
        official: false,
    };
    let activations = std::cell::Cell::new(0);
    let error = fixture.observe(true, &activations).err().unwrap();
    assert_eq!(error.message().key, "host.same_version_different_build");
    for locale in [
        crate::i18n::Locale::Simplified,
        crate::i18n::Locale::Traditional,
    ] {
        assert_ne!(
            error.render(crate::i18n::LocaleContext::new(locale)),
            error.raw
        );
    }
    assert_eq!(activations.get(), 0);
    assert_eq!(*fixture.calls.lock().unwrap(), vec!["host.describe"]);
}

#[test]
fn cargo_dev_restart_uses_instance_fenced_idle_shutdown() {
    use super::super::startup::{cargo_build_conflict, request_cargo_dev_restart};

    let mismatch: PresentedText = UiMessage::new("host.same_version_different_build").into();
    assert!(cargo_build_conflict(
        &BuildMatchPolicy::CargoDevelopment,
        &mismatch
    ));
    assert!(!cargo_build_conflict(
        &BuildMatchPolicy::RequireIfAdvertised,
        &mismatch
    ));
    assert!(!cargo_build_conflict(
        &BuildMatchPolicy::CargoDevelopment,
        &UiMessage::new("host.incompatible_protocol").into(),
    ));
    let fixture = Fixture::new(
        json!({"build_kind":"development", "build_fingerprint":"previous",
            "product_version":build_identity::product_version()}),
        None,
    );
    let locale = crate::i18n::LocaleContext::default();
    let busy = request_cargo_dev_restart(&fixture.root, mismatch.clone(), locale).unwrap_err();
    assert_eq!(busy.message().key, "host.dev_restart_busy");
    fixture.busy.store(false, Ordering::SeqCst);
    assert!(request_cargo_dev_restart(&fixture.root, mismatch, locale).unwrap());
    assert_eq!(
        *fixture.calls.lock().unwrap(),
        ["host.describe", "host.describe", "host.restart_idle"].repeat(2)
    );
}

#[test]
fn cargo_dev_restart_preserves_a_newer_official_host() {
    let fixture = Fixture::new(
        json!({"build_kind":"official", "build_fingerprint":"other",
            "product_version":"999.0.0", "native_client_compatibility":1,
            "capabilities":["desktop-workbench-v1", "host.runtime_status"]}),
        None,
    );
    fixture.busy.store(false, Ordering::SeqCst);
    let newer: PresentedText = UiMessage::new("host.newer_host")
        .arg("version", "999.0.0")
        .into();
    let result = super::super::startup::request_cargo_dev_restart(
        &fixture.root,
        newer.clone(),
        crate::i18n::LocaleContext::default(),
    );
    assert_eq!(result.unwrap_err(), newer);
    assert_eq!(
        *fixture.calls.lock().unwrap(),
        ["host.describe", "host.describe"]
    );
}

#[test]
fn cargo_dev_restart_rechecks_a_matching_successor_without_stopping_it() {
    let fixture = Fixture::new(
        json!({"build_kind":"development", "build_fingerprint":build_identity::current().unwrap(),
            "product_version":build_identity::product_version()}),
        None,
    );
    let mismatch = UiMessage::new("host.same_version_different_build").into();
    assert!(
        !super::super::startup::request_cargo_dev_restart(
            &fixture.root,
            mismatch,
            crate::i18n::LocaleContext::default(),
        )
        .unwrap()
    );
    assert_eq!(
        *fixture.calls.lock().unwrap(),
        ["host.describe", "host.describe"]
    );
}

impl Fixture {
    fn new(description: Value, error: Option<&'static str>) -> Self {
        let (root, _) = crate::test_support::roots("host-reconcile");
        std::fs::create_dir_all(root.join("project/scoped")).unwrap();
        let root = root.canonicalize().unwrap();
        let dir = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority()).unwrap();
        crate::private_fs::write_text_atomic(&dir, &root, "web-token", "test-token").unwrap();
        let instance = uuid::Uuid::new_v4().to_string();
        let mut description = description;
        description["instance_id"] = json!(instance);
        description["storage_root"] = json!(root);
        if description.get("protocol_version").is_none() {
            description["protocol_version"] = json!(super::super::HOST_PROTOCOL_VERSION);
        }
        description["wire_version"] = json!(crate::wire::WIRE_VERSION);
        description["journal_version"] = json!(crate::session::compat::SESSION_FORMAT_VERSION);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        super::super::discovery::publish(&root, listener.local_addr().unwrap().port(), &instance)
            .unwrap();
        let busy = Arc::new(AtomicBool::new(true));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, done) = mpsc::channel();
        let (active, captured, stopping, project) = (
            busy.clone(),
            calls.clone(),
            stop.clone(),
            root.join("project"),
        );
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !stopping.load(Ordering::SeqCst) {
                assert!(Instant::now() < deadline, "fixture exceeded 30 seconds");
                match listener.accept() {
                    Ok((stream, _)) => {
                        reply(stream, &description, &project, &active, &captured, error)
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::yield_now()
                    }
                    Err(e) => panic!("{e}"),
                }
            }
            tx.send(()).unwrap();
        });
        let backend = PackagedBackend::fixture_for_reconcile(&root);
        Self {
            root,
            backend,
            busy,
            calls,
            stop,
            done,
        }
    }
    fn observe(
        &self,
        trusted: bool,
        activated: &std::cell::Cell<usize>,
    ) -> Result<BackendConnection, crate::i18n::PresentedText> {
        self.backend.reconcile_at(
            &self.root,
            None,
            &|_| {
                if trusted {
                    Ok(())
                } else {
                    Err("project needs trust".into())
                }
            },
            &|path| {
                assert_eq!(path, self.root.join("project"));
                activated.set(activated.get() + 1);
                Ok(HostClient::fixture_for_frontend_tests(&self.root))
            },
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let stopped = self.done.recv_timeout(Duration::from_secs(5));
        if !std::thread::panicking() {
            stopped.expect("fixture stopped");
        }
        crate::test_support::cleanup_tree(&self.root);
    }
}
fn reply(
    stream: std::net::TcpStream,
    description: &Value,
    project: &Path,
    busy: &AtomicBool,
    calls: &Mutex<Vec<String>>,
    error: Option<&str>,
) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let path = line.split_whitespace().nth(1).unwrap().to_owned();
    let method = path.split("/api/").last().unwrap().to_owned();
    let mut size = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length: ") {
            size = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; size];
    reader.read_exact(&mut body).unwrap();
    calls.lock().unwrap().push(method.clone());
    let value = match method.as_str() {
        "host.describe" => description.clone(),
        "workbench.info" => {
            json!({"project":{"root":if path.starts_with("/workspace/") { project.join("scoped") } else { project.to_path_buf() }}})
        }
        "host.runtime_status" => json!({"ready":!busy.load(Ordering::SeqCst)}),
        "host.stop" => json!({"stopping":true}),
        "host.restart_idle" => {
            let params: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(params["expected_instance_id"], description["instance_id"]);
            assert!(params.get("for_exit").is_none());
            json!({"stopping":true})
        }
        "host.takeover" => {
            let params: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(params["expected_instance_id"], description["instance_id"]);
            assert_eq!(
                params["replacement_product_version"],
                super::super::build_identity::product_version()
            );
            json!({"stopping":true})
        }
        _ => panic!("unexpected RPC {method}"),
    };
    let shutdown_request = matches!(method.as_str(), "host.takeover" | "host.restart_idle");
    let code =
        error.or_else(|| (shutdown_request && busy.load(Ordering::SeqCst)).then_some("busy"));
    let result = if shutdown_request && code.is_some() {
        json!({"ok":false,"error":{"code":code,"message":"arbitrary diagnostic, not a classification key"}})
    } else { json!({"ok":true,"value":value}) }.to_string();
    write!(
        reader.get_mut(),
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{result}",
        result.len()
    )
    .unwrap();
}
#[test]
fn failed_activation_is_reported_without_retry_or_missing() {
    let fixture = Fixture::new(official("0.0.0"), None);
    fixture.busy.store(false, Ordering::SeqCst);
    let activated = std::cell::Cell::new(0);
    let result = fixture
        .backend
        .reconcile_at(&fixture.root, None, &|_| Ok(()), &|_| {
            activated.set(activated.get() + 1);
            Err("activation failed".into())
        });
    assert!(matches!(result, Err(error) if error == "activation failed"));
    assert_eq!(activated.get(), 1);
    assert_eq!(
        fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|m| *m == "host.takeover")
            .count(),
        1
    );
}

fn official(version: &str) -> Value {
    json!({"build_kind":"official", "product_version":version, "native_client_compatibility":1,
        "capabilities":["desktop-workbench-v1","host.runtime_status"],"build_fingerprint":"different"})
}
#[test]
fn compatible_same_or_newer_official_host_connects_without_takeover() {
    for version in [super::super::build_identity::product_version(), "999.0.0"] {
        let fixture = Fixture::new(official(version), None);
        let activated = std::cell::Cell::new(0);
        fixture.busy.store(false, Ordering::SeqCst);
        assert!(matches!(
            fixture.observe(true, &activated).unwrap(),
            BackendConnection::Connected(_)
        ));
        assert_eq!(activated.get(), 0);
        assert!(
            !fixture
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|m| m == "host.takeover")
        );
    }
}
#[test]
fn compatible_busy_host_remains_usable_and_idle_host_upgrades() {
    let fixture = Fixture::new(official("0.0.0"), None);
    let activated = std::cell::Cell::new(0);
    assert!(matches!(
        fixture.observe(true, &activated).unwrap(),
        BackendConnection::Connected(_)
    ));
    assert_eq!(activated.get(), 0);
    assert!(
        !fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "host.takeover")
    );
    fixture.busy.store(false, Ordering::SeqCst);
    assert!(matches!(
        fixture.observe(true, &activated).unwrap(),
        BackendConnection::Connected(_)
    ));
    assert_eq!(activated.get(), 1);
}
#[test]
fn atomic_busy_after_ready_observation_keeps_compatible_connection() {
    let fixture = Fixture::new(official("0.0.0"), Some("busy"));
    fixture.busy.store(false, Ordering::SeqCst);
    let activated = std::cell::Cell::new(0);
    assert!(matches!(
        fixture.observe(true, &activated).unwrap(),
        BackendConnection::Connected(_)
    ));
    assert_eq!(activated.get(), 0);
    assert!(
        fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "host.takeover")
    );
}
#[test]
fn untrusted_project_and_non_busy_failure_never_activate_a_replacement() {
    for (trusted, code) in [(false, None), (true, Some("internal"))] {
        let fixture = Fixture::new(official("0.0.0"), code);
        fixture.busy.store(false, Ordering::SeqCst);
        let activated = std::cell::Cell::new(0);
        assert!(fixture.observe(trusted, &activated).is_err());
        assert_eq!(activated.get(), 0);
        if !trusted {
            assert!(
                !fixture
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|m| m == "host.takeover")
            );
        }
    }
}
#[test]
fn missing_or_wrong_protocol_never_starts_or_takes_over_a_host() {
    let fixture = Fixture::new(json!({"protocol_version":0}), None);
    assert!(fixture.observe(true, &std::cell::Cell::new(0)).is_err());
    assert_eq!(*fixture.calls.lock().unwrap(), ["host.describe"]);
    let (root, _) = crate::test_support::roots("reconcile-missing");
    std::fs::create_dir_all(&root).unwrap();
    let backend = PackagedBackend::fixture_for_reconcile(&root);
    let result = backend.reconcile_at(
        &root,
        None,
        &|_| panic!("must not check a project"),
        &|_| panic!("must not restart after disconnect"),
    );
    assert!(matches!(result.unwrap(), BackendConnection::Missing));
    drop(backend);
    crate::test_support::cleanup_tree(&root);
}
#[test]
fn development_candidate_rejects_a_different_official_build() {
    let mut fixture = Fixture::new(
        official(super::super::build_identity::product_version()),
        None,
    );
    fixture.backend.policy = super::super::BuildMatchPolicy::Backend {
        fingerprint: "development".into(),
        official: false,
    };
    assert!(fixture.observe(true, &std::cell::Cell::new(0)).is_err());
    assert_eq!(*fixture.calls.lock().unwrap(), ["host.describe"]);
}
#[test]
fn incompatible_native_generation_is_reported_without_takeover() {
    let mut description = official(super::super::build_identity::product_version());
    description["native_client_compatibility"] = json!(2);
    let fixture = Fixture::new(description, None);
    assert!(fixture.observe(true, &std::cell::Cell::new(0)).is_err());
    assert_eq!(*fixture.calls.lock().unwrap(), ["host.describe"]);
}

#[test]
fn explicit_stop_suspends_discovery_even_if_the_same_endpoint_is_still_live() {
    let fixture = Fixture::new(
        official(super::super::build_identity::product_version()),
        None,
    );
    fixture.backend.stop_at(&fixture.root).unwrap();
    assert_eq!(
        *fixture.calls.lock().unwrap(),
        ["host.describe", "host.stop"]
    );
    let activated = std::cell::Cell::new(0);
    assert!(matches!(
        fixture.observe(true, &activated).unwrap(),
        BackendConnection::Missing
    ));
    assert_eq!(activated.get(), 0);
    assert_eq!(
        *fixture.calls.lock().unwrap(),
        ["host.describe", "host.stop"]
    );
}

#[test]
fn replacement_identity_requires_a_new_instance_and_exact_staged_official_build() {
    let good = json!({
        "build_kind":"official",
        "product_version":super::super::build_identity::product_version(),
        "build_fingerprint":"staged-identity"
    });
    assert!(verify_successor(&good, "old", "new", "staged-identity").is_ok());
    assert!(verify_successor(&good, "old", "old", "staged-identity").is_err());
    assert!(verify_successor(&good, "old", "new", "another-build").is_err());
    let mut older = good.clone();
    older["product_version"] = json!("0.0.0");
    assert!(verify_successor(&older, "old", "new", "staged-identity").is_err());
    let mut development = good;
    development["build_kind"] = json!("development");
    assert!(verify_successor(&development, "old", "new", "staged-identity").is_err());
}

#[test]
fn pending_host_upgrade_is_visible_without_changing_a_live_host() {
    let fixture = Fixture::new(official("0.0.0"), None);
    let BackendConnection::Connected(client) =
        fixture.observe(true, &std::cell::Cell::new(0)).unwrap()
    else {
        panic!("busy compatible Host should be connectable");
    };
    assert_eq!(
        client.pending_upgrade_version().unwrap(),
        Some("0.0.0".into())
    );
    assert!(
        !fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|v| v == "host.takeover")
    );
}

#[test]
fn pending_host_upgrade_retries_when_busy_without_losing_the_existing_host() {
    let fixture = Fixture::new(official("0.0.0"), None);
    let BackendConnection::Connected(current) =
        fixture.observe(true, &std::cell::Cell::new(0)).unwrap()
    else {
        panic!("busy old Host is compatible");
    };
    let activated = std::cell::Cell::new(0);
    let action = || {
        fixture.backend.activate_pending_at(
            &current,
            &fixture.root.join("project"),
            &|_| Ok(()),
            &|_| {
                activated.set(activated.get() + 1);
                Ok(current.clone())
            },
        )
    };
    assert!(action().is_err(), "busy Host must refuse takeover");
    assert_eq!(activated.get(), 0);
    assert!(
        !fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|v| v == "host.takeover")
    );
    fixture.busy.store(false, Ordering::SeqCst);
    assert!(action().is_ok(), "old Host can yield when finally idle");
    assert_eq!(activated.get(), 1);
    assert_eq!(
        fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|v| *v == "host.takeover")
            .count(),
        1
    );
}

#[test]
fn pending_host_upgrade_rejects_same_version_and_failed_trust_preflight() {
    let fixture = Fixture::new(
        official(super::super::build_identity::product_version()),
        None,
    );
    fixture.busy.store(false, Ordering::SeqCst);
    let BackendConnection::Connected(current) =
        fixture.observe(true, &std::cell::Cell::new(0)).unwrap()
    else {
        panic!("same-version Host is compatible");
    };
    let result = fixture.backend.activate_pending_at(
        &current,
        &fixture.root.join("project"),
        &|_| Ok(()),
        &|_| panic!("same version must never restart"),
    );
    assert!(result.is_err());
    assert!(
        !fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|v| v == "host.takeover")
    );

    let old = Fixture::new(official("0.0.0"), None);
    let BackendConnection::Connected(client) = old.observe(true, &std::cell::Cell::new(0)).unwrap()
    else {
        panic!("old Host initially busy");
    };
    old.busy.store(false, Ordering::SeqCst);
    let denial = old.backend.activate_pending_at(
        &client,
        &old.root.join("project"),
        &|_| Err("project trust revoked".into()),
        &|_| panic!("untrusted projects cannot activate a replacement"),
    );
    assert!(denial.is_err(), "trust preflight must be authoritative");
    assert!(
        !old.calls
            .lock()
            .unwrap()
            .iter()
            .any(|v| v == "host.takeover")
    );
}

#[test]
fn connected_frontend_keeps_its_project_without_hot_replacing_an_idle_host() {
    let fixture = Fixture::new(official("0.0.0"), None);
    let BackendConnection::Connected(mut current) =
        fixture.observe(true, &std::cell::Cell::new(0)).unwrap()
    else {
        panic!("compatible connection");
    };
    current.prefix = "/workspace/11111111-1111-1111-1111-111111111111".into();
    fixture.busy.store(false, Ordering::SeqCst);
    let result = fixture
        .backend
        .reconcile_at(
            &fixture.root,
            Some(&current),
            &|_| panic!("do not interrupt an attached frontend"),
            &|_| panic!("do not reload a page-local draft"),
        )
        .unwrap();
    let BackendConnection::Connected(client) = result else {
        panic!("keep connected");
    };
    assert_eq!(client.prefix, current.prefix);
    assert!(
        !fixture
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "host.takeover")
    );
}
