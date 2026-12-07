use crate::dsh::{client::DshClient, plugins as api};
use serde_json::json;
use std::path::Path;

const BUNDLE: &str = "clat-local-plugin-fixture";
const VERSION: &str = "0.1.0";

pub(super) fn exercise(client: &DshClient, home: &Path) {
    verify_cancel_for_missing_request(client);
    let catalog = api::Catalog::read(client).expect("native plugin catalog");
    assert!(!catalog.bundles.is_empty());
    let protected = catalog
        .entries
        .iter()
        .find(|row| row.read_only_reason.as_deref() == Some("management-required"))
        .expect("management plugin must be protected");
    let result = api::Action::ToggleEntry {
        id: protected.entry_id.clone(),
        patch: protected.patch_id.clone().unwrap_or_default(),
        enabled: !protected.enabled,
    }
    .execute(client)
    .unwrap_err();
    assert_eq!(result.code, "plugin-stale");

    let bundle = catalog
        .bundles
        .iter()
        .find(|row| row.usable())
        .expect("installed bundle");
    let detail = api::Action::Details {
        name: bundle.name.clone(),
        language: "en".into(),
    }
    .execute(client)
    .expect("native detail response");
    assert!(matches!(detail, api::Reply::Details(name, _) if name == bundle.name));

    let fixture = home.join("plugin-fixture");
    std::fs::create_dir_all(&fixture).unwrap();
    let manifest = fixture.join("package.json");
    let spec = format!("file:{}", fixture.display());
    std::fs::write(
        &manifest,
        r#"{"name":"clat-local-plugin-fixture","version":"0.1.0"}"#,
    )
    .unwrap();
    let inspection = || {
        api::Action::Inspect {
            spec: spec.clone(),
            known: None,
        }
        .execute(client)
    };
    assert_eq!(
        inspection().unwrap_err().code,
        "plugin-inspect-not-a-bundle"
    );

    let package = json!({
        "name": BUNDLE,
        "version": VERSION,
        "dsh": { "bundle": { "patch": "./cordis.patch.yml" } },
    });
    std::fs::write(&manifest, package.to_string()).unwrap();
    std::fs::write(fixture.join("cordis.patch.yml"), "[]\n").unwrap();
    let api::Reply::Reviewed(reviewed) = inspection().expect("inspect local bundle through host")
    else {
        panic!("expected a reviewed bundle");
    };
    assert_eq!(reviewed.name.as_deref(), Some(BUNDLE));
    assert_eq!(reviewed.version.as_deref(), Some(VERSION));
    assert_eq!(reviewed.kind, "path");
    let mut changed_package = package.clone();
    changed_package["version"] = json!("0.2.0");
    std::fs::write(&manifest, changed_package.to_string()).unwrap();
    verify_install_refuses_changed_version(client, reviewed);
    std::fs::write(&manifest, package.to_string()).unwrap();
    let api::Reply::Reviewed(reviewed) = inspection().expect("review fixture again") else {
        panic!("expected a reviewed bundle");
    };
    exercise_lifecycle(client, reviewed);
    exercise_active_cancellation(client);
}

fn verify_cancel_for_missing_request(client: &DshClient) {
    let cancelled = api::Action::CancelInstall(uuid::Uuid::new_v4().to_string())
        .execute(client)
        .expect("native cancel endpoint answers for a missing request");
    assert!(matches!(
        cancelled,
        api::Reply::Cancellation(api::Cancellation::NotRunning)
    ));
}

fn exercise_active_cancellation(client: &DshClient) {
    use std::{
        net::TcpListener,
        time::{Duration, Instant},
    };
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let url = format!("http://{}/held-plugin.tgz", server.local_addr().unwrap());
    let request = uuid::Uuid::new_v4().to_string();
    let installer = client.with_timeout(Duration::from_secs(18));
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            installer.call(
                "pluginManager/installBundle",
                json!({
                    "spec": url, "options": {"enabled": false, "requestId": request}
                }),
            )
        });
        // Do not respond to the package fetch. The accepted connection proves
        // the installation is active before we send the cancellation.
        let deadline = Instant::now() + Duration::from_secs(10);
        let connection = loop {
            match server.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "DSH never requested the local tarball"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("local package listener: {error}"),
            }
        };
        let cancellation = api::Action::CancelInstall(request.clone())
            .execute(client)
            .unwrap();
        assert!(matches!(
            cancellation,
            api::Reply::Cancellation(api::Cancellation::Cancelled)
        ));
        drop(connection);
        let receipt = worker.join().unwrap().unwrap();
        assert_eq!(receipt["application"], "cancelled");
        assert_eq!(receipt["changed"], false);
    });
}

fn verify_install_refuses_changed_version(client: &DshClient, reviewed: api::Reviewed) {
    let api::Reply::Changed(receipt, _, catalog) = (api::Action::Install {
        reviewed,
        request: uuid::Uuid::new_v4().to_string(),
    })
    .execute(client)
    .expect("native package identity check") else {
        panic!("expected a rejected install receipt");
    };
    assert_eq!(
        receipt.error.as_ref().map(|error| error.code.as_str()),
        Some("unexpected-package"),
        "{receipt:?}"
    );
    assert!(
        !catalog
            .unwrap()
            .bundles
            .iter()
            .any(|row| row.name == BUNDLE)
    );
}

fn exercise_lifecycle(client: &DshClient, reviewed: api::Reviewed) {
    let catalog = changed(
        client,
        api::Action::Install {
            reviewed,
            request: uuid::Uuid::new_v4().to_string(),
        },
    );
    verify_bundle(&catalog, false);
    for enabled in [true, false] {
        let catalog = changed(
            client,
            api::Action::ToggleBundle {
                name: BUNDLE.into(),
                version: Some(VERSION.into()),
                enabled,
            },
        );
        verify_bundle(&catalog, enabled);
    }
    let removed = changed(
        client,
        api::Action::Remove {
            name: BUNDLE.into(),
            version: Some(VERSION.into()),
            installed: true,
        },
    );
    assert!(!removed.bundles.iter().any(|row| row.name == BUNDLE));
}

fn changed(client: &DshClient, action: api::Action) -> api::Catalog {
    let api::Reply::Changed(receipt, restore, catalog) = action.execute(client).unwrap() else {
        panic!("expected a native plugin mutation receipt");
    };
    assert!(receipt.changed && receipt.error.is_none(), "{receipt:?}");
    assert!(restore.is_none());
    catalog.unwrap()
}

fn verify_bundle(catalog: &api::Catalog, enabled: bool) {
    let bundle = catalog
        .bundles
        .iter()
        .find(|row| row.name == BUNDLE)
        .expect("installed fixture");
    assert_eq!(bundle.version.as_deref(), Some(VERSION));
    assert!(bundle.installed && bundle.removable && bundle.usable());
    assert_eq!(bundle.enabled, enabled);
}
