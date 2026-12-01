//! Invariant-driven core tests. All mutations use disposable projects/remotes.
use super::*;
use serde_json::json;
use std::{
    fs,
    process::Command,
    time::{Duration, Instant},
};
struct Fixture {
    base: PathBuf,
    project: PathBuf,
    storage: PathBuf,
    service: Arc<DevelopmentService>,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("clat-human-{}", uuid::Uuid::new_v4()));
        let project = base.join("project");
        let storage = base.join("private");
        fs::create_dir_all(&project).unwrap();
        let service = Arc::new(DevelopmentService::new(Project::new(&project), &storage));
        Self {
            base,
            project,
            storage,
            service,
        }
    }
    fn call(&self, method: &str, value: Value) -> Result<Value, String> {
        self.service.request(method, value, None)
    }
    fn git(&self, args: &[&str]) -> String {
        let mut command = Command::new("git");
        command
            .current_dir(&self.project)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1");
        let out =
            crate::process::capture_command(command, 16 * 1024 * 1024, crate::test_support::HANG)
                .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().into()
    }
    fn repository(&self) {
        self.git(&["init", "-q", "--template="]);
        self.git(&["config", "core.autocrlf", "false"]);
        self.git(&["config", "commit.gpgSign", "false"]);
        self.git(&["config", "core.hooksPath", ".git/hooks"]);
        self.git(&["config", "user.name", "Core Test"]);
        self.git(&["config", "user.email", "test@invalid"]);
        fs::write(self.project.join("file.txt"), "before\n").unwrap();
        self.git(&["add", "--", "file.txt"]);
        self.git(&["-c", "commit.gpgSign=false", "commit", "-qm", "Initial"]);
    }
    fn snapshot(&self) -> Value {
        self.call("git.snapshot", json!({})).unwrap()
    }
    fn operation(&self, action: &str, extra: Value) -> Value {
        let mut req = json!({"operationId":uuid::Uuid::new_v4().to_string(),"action":action,"expected":self.snapshot()});
        for (k, v) in extra.as_object().unwrap() {
            req[k] = v.clone();
        }
        self.run(req, None)
    }
    fn run(&self, req: Value, model: Option<GitModel>) -> Value {
        let mut row = self
            .service
            .request("git.start", req.clone(), model)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while matches!(
            row["phase"].as_str(),
            Some("pending" | "running" | "generating" | "committing")
        ) {
            assert!(Instant::now() < deadline, "{row}");
            std::thread::sleep(Duration::from_millis(10));
            row = self
                .call("git.operation", json!({"operationId":req["operationId"]}))
                .unwrap();
        }
        row
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.service.close().unwrap();
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn git_read_client_queries_both_diff_sides_without_mutating_repository() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("file.txt"), "staged\n").unwrap();
    f.git(&["add", "--", "file.txt"]);
    fs::write(f.project.join("file.txt"), "unstaged\n").unwrap();
    let head = f.git(&["rev-parse", "HEAD"]);
    let index = fs::read(f.project.join(".git/index")).unwrap();
    let client = GitReadClient::new(f.service.clone());
    let repos = client.query(GitReadQuery::Repositories, json!({})).unwrap();
    assert!(
        repos["repositories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "project")
    );
    let snapshot = client
        .query(GitReadQuery::Snapshot, json!({"repositoryId":"project"}))
        .unwrap();
    let file = snapshot["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "file.txt")
        .unwrap();
    assert_eq!(file["staged"], true);
    assert_eq!(file["unstaged"], true);
    let staged = client
        .query(
            GitReadQuery::Diff,
            json!({"repositoryId":"project", "path":"file.txt", "staged":true}),
        )
        .unwrap();
    let unstaged = client
        .query(
            GitReadQuery::Diff,
            json!({"repositoryId":"project", "path":"file.txt", "staged":false}),
        )
        .unwrap();
    assert_eq!(staged["left"], "before\n");
    assert_eq!(staged["right"], "staged\n");
    assert!(staged["patch"].as_str().unwrap().contains("+staged"));
    assert_eq!(unstaged["left"], "staged\n");
    assert_eq!(unstaged["right"], "unstaged\n");
    assert!(unstaged["patch"].as_str().unwrap().contains("+unstaged"));
    let history = client
        .query(GitReadQuery::History, json!({"repositoryId":"project"}))
        .unwrap();
    assert_eq!(history["commits"][0]["id"], head);
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(fs::read(f.project.join(".git/index")).unwrap(), index);
    assert_eq!(
        fs::read_to_string(f.project.join("file.txt")).unwrap(),
        "unstaged\n"
    );
}
#[test]
fn development_editor_preserves_bom_crlf_and_fences_external_writer() {
    let f = Fixture::new();
    fs::write(f.project.join("file.txt"), b"\xef\xbb\xbfone\r\ntwo\r\n").unwrap();
    let doc = f.call("editor.open", json!({"path":"file.txt"})).unwrap();
    let req = json!({"operationId":"save-one","path":"file.txt","version":doc["version"],"text":"changed\nline\n"});
    let saved = f.call("editor.save", req.clone()).unwrap();
    assert_eq!(
        fs::read(f.project.join("file.txt")).unwrap(),
        b"\xef\xbb\xbfchanged\r\nline\r\n"
    );
    fs::write(f.project.join("file.txt"), "external").unwrap();
    assert_eq!(f.call("editor.save", req).unwrap(), saved);
    let stale = json!({"operationId":"save-two","path":"file.txt","version":saved["version"],"text":"lost"});
    assert_eq!(f.call("editor.save", stale).unwrap_err(), "file_conflict");
    assert_eq!(
        fs::read_to_string(f.project.join("file.txt")).unwrap(),
        "external"
    );
}
#[test]
fn development_editor_encoding_and_size_are_readonly() {
    let f = Fixture::new();
    for (name, bytes, reason) in [
        ("mixed", b"a\r\nb\n".to_vec(), "file_newlines"),
        ("binary", vec![0, 255], "file_encoding"),
        ("large", vec![b'a'; 2 * 1024 * 1024 + 1], "file_large"),
    ] {
        fs::write(f.project.join(name), bytes).unwrap();
        let doc = f.call("editor.open", json!({"path":name})).unwrap();
        assert_eq!(doc["editable"], false);
        assert_eq!(doc["reason"], reason);
    }
}
#[test]
fn development_drafts_cold_restore_and_client_project_isolation() {
    let f = Fixture::new();
    let req = json!({"clientId":"first","expectedVersion":0,"path":"a.rs","version":"old","text":"unsaved","bom":false,"newline":"lf"});
    f.call("editor.draft.save", req.clone()).unwrap();
    assert_eq!(
        f.call("editor.draft.save", req).unwrap_err(),
        "draft_conflict"
    );
    assert_eq!(
        f.call("editor.drafts", json!({"clientId":"second"}))
            .unwrap()["documents"],
        json!([])
    );
    let reopened = Arc::new(DevelopmentService::new(
        Project::new(&f.project),
        &f.storage,
    ));
    let docs = reopened
        .request("editor.drafts", json!({"clientId":"first"}), None)
        .unwrap();
    assert_eq!(docs["documents"][0]["text"], "unsaved");
    assert!(!f.project.join("a.rs").exists());
    let other = Fixture::new();
    assert_eq!(
        other
            .call("editor.drafts", json!({"clientId":"first"}))
            .unwrap()["documents"],
        json!([])
    );
}
#[test]
fn development_file_rename_trash_restore_are_no_clobber() {
    let f = Fixture::new();
    fs::create_dir(f.project.join("folder")).unwrap();
    fs::write(f.project.join("folder/a"), "kept").unwrap();
    fs::write(f.project.join("exists"), "foreign").unwrap();
    let stat = f.call("editor.inspect", json!({"path":"folder"})).unwrap();
    assert!(f.call("editor.rename", json!({"operationId":"rename-conflict","path":"folder","target":"exists","version":stat["version"]})).is_err());
    assert_eq!(
        fs::read_to_string(f.project.join("exists")).unwrap(),
        "foreign"
    );
    assert_eq!(
        fs::read_to_string(f.project.join("folder/a")).unwrap(),
        "kept"
    );
    let moved=f.call("editor.rename",json!({"operationId":"rename","path":"folder","target":"renamed","version":stat["version"]})).unwrap();
    assert_eq!(moved["path"], "renamed");
    let stat = f.call("editor.inspect", json!({"path":"renamed"})).unwrap();
    f.call(
        "editor.delete",
        json!({"operationId":"trash","path":"renamed","version":stat["version"],"confirmed":true}),
    )
    .unwrap();
    assert!(!f.project.join("renamed").exists());
    fs::write(f.project.join("renamed"), "new").unwrap();
    assert!(
        f.call(
            "editor.restore",
            json!({"operationId":"restore-conflict","path":"renamed","backupId":"trash"})
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(f.project.join("renamed")).unwrap(),
        "new"
    );
    fs::remove_file(f.project.join("renamed")).unwrap();
    f.call(
        "editor.restore",
        json!({"operationId":"restore","path":"renamed","backupId":"trash"}),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(f.project.join("renamed/a")).unwrap(),
        "kept"
    );
}
#[cfg(unix)]
#[test]
fn development_editor_rejects_escape_private_and_symlink_targets() {
    let f = Fixture::new();
    let outside = f.base.join("outside");
    fs::write(&outside, "secret").unwrap();
    std::os::unix::fs::symlink(&outside, f.project.join("escape")).unwrap();
    for path in ["../outside", "escape", ".git/config"] {
        assert!(f.call("editor.open", json!({"path":path})).is_err());
    }
    fs::create_dir_all(&f.storage).unwrap();
    std::os::unix::fs::symlink(&f.storage, f.project.join("private")).unwrap();
    assert!(
        f.call(
            "editor.create",
            json!({"operationId":"private","path":"private/secret","directory":false})
        )
        .is_err()
    );
    assert!(!f.storage.join("secret").exists());
}

#[test]
fn development_editor_preview_image_is_bounded_and_project_relative() {
    let f = Fixture::new();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"/>"#;
    fs::write(f.project.join("logo.svg"), svg).unwrap();
    let image = |path| f.call("editor.previewImage", json!({"path":path}));
    let result = image("logo.svg").unwrap();
    assert_eq!(result["media_type"], "image/svg+xml");
    use base64::Engine as _;
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(result["base64"].as_str().unwrap())
            .unwrap(),
        svg.as_bytes()
    );
    fs::write(f.base.join("outside.svg"), svg).unwrap();
    assert_eq!(image("../outside.svg").unwrap_err(), "path_denied");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(f.base.join("outside.svg"), f.project.join("escape.svg"))
            .unwrap();
        assert!(image("escape.svg").is_err());
    }
    fs::write(f.project.join("fake.png"), svg).unwrap();
    assert_eq!(image("fake.png").unwrap_err(), "file_encoding");
    fs::File::create(f.project.join("large.svg"))
        .unwrap()
        .set_len(2 * 1024 * 1024 + 1)
        .unwrap();
    assert_eq!(image("large.svg").unwrap_err(), "file_large");
}

#[test]
fn development_git_stage_commit_exact_index_and_duplicate_reopen() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("file.txt"), "staged\n").unwrap();
    assert_eq!(
        f.operation("stage", json!({"paths":["file.txt"]}))["phase"],
        "completed"
    );
    fs::write(f.project.join("file.txt"), "unstaged\n").unwrap();
    let req = json!({"operationId":"commit-once","action":"commit","expected":f.snapshot(),"message":"Keep staged content"});
    let row = f.run(req.clone(), None);
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(f.git(&["show", "HEAD:file.txt"]), "staged");
    assert_eq!(
        fs::read_to_string(f.project.join("file.txt")).unwrap(),
        "unstaged\n"
    );
    let head = f.git(&["rev-parse", "HEAD"]);
    assert_eq!(f.run(req.clone(), None)["phase"], "completed");
    let reopened = Arc::new(DevelopmentService::new(
        Project::new(&f.project),
        &f.storage,
    ));
    assert_eq!(
        reopened.request("git.start", req, None).unwrap()["phase"],
        "completed"
    );
    assert_eq!(head, f.git(&["rev-parse", "HEAD"]));
}
#[test]
fn development_git_workflow_preferences_are_project_scoped_and_patchable() {
    let f = Fixture::new();
    assert_eq!(
        f.call("git.settings", json!({})).unwrap(),
        json!({"language":"system","autoStage":false,"autoPush":false,"commitInstructions":""})
    );
    f.service
        .store
        .save(
            "git-settings.json",
            &json!({"language":"zh-Hans","pushInstructions":"Legacy text"}),
        )
        .unwrap();
    f.call(
        "git.settings.set",
        json!({"autoStage":true,"autoPush":true}),
    )
    .unwrap();
    assert_eq!(
        f.call("git.settings", json!({})).unwrap()["commitInstructions"],
        "Legacy text"
    );
    let expected = json!({
        "language":"zh-Hans","autoStage":true,"autoPush":true,
        "commitInstructions":"Use a Conventional Commits subject."
    });
    f.call(
        "git.settings.set",
        json!({"commitInstructions":expected["commitInstructions"]}),
    )
    .unwrap();
    assert!(
        f.call(
            "git.settings.set",
            json!({"autoStage":false,"commitInstructions":"x".repeat(4097)})
        )
        .is_err()
    );
    let reopened = Arc::new(DevelopmentService::new(
        Project::new(&f.project),
        &f.storage,
    ));
    assert_eq!(
        reopened.request("git.settings", json!({}), None).unwrap(),
        expected
    );
    let sibling = Arc::new(DevelopmentService::new(Project::new(&f.base), &f.storage));
    let other = sibling.request("git.settings", json!({}), None).unwrap();
    assert_eq!(other["autoStage"], false);
    assert_eq!(other["commitInstructions"], "");
}

#[test]
fn development_git_auto_stage_respects_snapshot_and_existing_selection() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("file.txt"), "edited").unwrap();
    fs::write(f.project.join("new.txt"), "new file").unwrap();
    let row = f.operation("commit", json!({"message":"Should require staging"}));
    assert_eq!(row["phase"], "failed");
    assert_eq!(row["error"], "nothing_staged");
    f.call("git.settings.set", json!({"autoStage":true}))
        .unwrap();
    let snapshot = f.snapshot();
    fs::write(f.project.join("new.txt"), "later").unwrap();
    let stale = f.run(json!({"operationId":"stale-commit","action":"commit","expected":snapshot,"message":"Stale"}),None);
    assert_eq!(stale["error"], "git_changed", "{stale}");
    assert_eq!(f.git(&["diff", "--cached"]), "");
    let row = f.operation("commit", json!({"message":"Commit the visible changes"}));
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(f.git(&["show", "HEAD:new.txt"]), "later");
    assert_eq!(f.git(&["show", "HEAD:file.txt"]), "edited");

    fs::write(f.project.join("file.txt"), "selected").unwrap();
    f.git(&["add", "--", "file.txt"]);
    fs::write(f.project.join("new.txt"), "excluded").unwrap();
    let row = f.operation("commit", json!({"message":"Commit only the selection"}));
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(f.git(&["show", "HEAD:file.txt"]), "selected");
    assert_eq!(f.git(&["show", "HEAD:new.txt"]), "later");
}

#[test]
fn development_git_auto_push_preserves_commit_and_never_replays() {
    let f = Fixture::new();
    f.repository();
    let remote = f.base.join("remote.git");
    f.git(&["init", "--bare", "-q", remote.to_str().unwrap()]);
    f.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    f.git(&["config", "push.default", "current"]);
    f.call(
        "git.settings.set",
        json!({"autoStage":true,"autoPush":true}),
    )
    .unwrap();
    fs::write(f.project.join("file.txt"), "push me").unwrap();
    let row = f.operation("commit", json!({"message":"Push the first change"}));
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(row["result"]["push"]["status"], "completed", "{row}");
    let branch = f.git(&["branch", "--show-current"]);
    let remote_ref = format!("refs/heads/{branch}");
    let remote_head = || {
        f.git(&[
            "--git-dir",
            remote.to_str().unwrap(),
            "rev-parse",
            &remote_ref,
        ])
    };
    let pushed = f.git(&["rev-parse", "HEAD"]);
    assert_eq!(remote_head(), pushed);

    let invalid = f.base.join("missing.git");
    f.git(&["remote", "set-url", "origin", invalid.to_str().unwrap()]);
    fs::write(f.project.join("file.txt"), "keep me locally").unwrap();
    let request = json!({"operationId":"push-failed","action":"commit","expected":f.snapshot(),"message":"Keep the second change"});
    let failed = f.run(request.clone(), None);
    assert_eq!(failed["phase"], "completed", "{failed}");
    assert_eq!(failed["result"]["push"]["status"], "failed", "{failed}");
    let local = f.git(&["rev-parse", "HEAD"]);
    assert_ne!(local, pushed);
    f.git(&["remote", "set-url", "origin", remote.to_str().unwrap()]);
    let reopened = Arc::new(DevelopmentService::new(
        Project::new(&f.project),
        &f.storage,
    ));
    assert_eq!(
        reopened.request("git.start", request, None).unwrap(),
        failed
    );
    assert_eq!(f.git(&["rev-parse", "HEAD"]), local);
    assert_eq!(remote_head(), pushed);
}

#[test]
fn development_git_restart_preserves_completed_commit_with_uncertain_push() {
    let f = Fixture::new();
    f.repository();
    f.call(
        "git.settings.set",
        json!({"autoStage":true,"autoPush":true}),
    )
    .unwrap();
    fs::write(f.project.join("file.txt"), "clat commit").unwrap();
    let request = json!({"operationId":"push-in-flight","action":"commit","expected":f.snapshot(),"message":"Local CLAT commit"});
    let done = f.run(request, None);
    assert_eq!(done["phase"], "completed", "{done}");
    f.service.close().unwrap();

    // Simulate reopening from the durable pre-push checkpoint after an external commit.
    let mut saved: Value = f.service.store.load("git-operations.json").unwrap();
    let view = &mut saved["rows"]["push-in-flight"]["view"];
    view["phase"] = json!("committing");
    view["result"]["push"] = json!({"status":"unknown"});
    f.service.store.save("git-operations.json", &saved).unwrap();
    fs::write(f.project.join("file.txt"), "external commit").unwrap();
    f.git(&["commit", "-qam", "External commit"]);
    let reopened = Arc::new(DevelopmentService::new(
        Project::new(&f.project),
        &f.storage,
    ));
    let recovered = reopened
        .request(
            "git.operation",
            json!({"operationId":"push-in-flight"}),
            None,
        )
        .unwrap();
    assert_eq!(recovered["phase"], "completed", "{recovered}");
    assert_eq!(recovered["result"]["push"]["status"], "unknown");
    assert_eq!(f.git(&["log", "-1", "--format=%s"]), "External commit");
}

#[test]
fn development_git_rejects_changed_worktree_even_if_porcelain_status_same() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("file.txt"), "first edit\n").unwrap();
    let expected = f.snapshot();
    fs::write(f.project.join("file.txt"), "other edit\n").unwrap();
    let row=f.run(json!({"operationId":"stale-stage","action":"stage","expected":expected,"paths":["file.txt"]}),None);
    assert_eq!(row["phase"], "failed", "{row}");
    assert_eq!(f.git(&["diff", "--cached"]), "");
}
#[test]
fn development_git_discard_restores_binary_and_preserves_later_edits() {
    for autocrlf in [false, true] {
        let f = Fixture::new();
        f.repository();
        f.git(&[
            "config",
            "core.autocrlf",
            if autocrlf { "true" } else { "false" },
        ]);
        fs::write(f.project.join("file.txt"), b"binary\0bytes").unwrap();
        let row = f.operation("discard", json!({"paths":["file.txt"],"confirmed":true}));
        assert_eq!(row["phase"], "completed", "{row}");
        let id = row["id"].clone();
        let restored = fs::read(f.project.join("file.txt")).unwrap();
        fs::write(f.project.join("file.txt"), "later").unwrap();
        let failed = f.operation("restore", json!({"backupId":id,"confirmed":true}));
        assert_eq!(failed["phase"], "failed");
        assert_eq!(
            fs::read_to_string(f.project.join("file.txt")).unwrap(),
            "later"
        );
        fs::write(f.project.join("file.txt"), restored).unwrap();
        let row = f.operation("restore", json!({"backupId":id,"confirmed":true}));
        assert_eq!(row["phase"], "completed", "{row}");
        assert_eq!(
            fs::read(f.project.join("file.txt")).unwrap(),
            b"binary\0bytes"
        );
    }
}
#[test]
fn development_git_branch_history_and_local_remote_roundtrip() {
    let f = Fixture::new();
    f.repository();
    assert_eq!(
        f.operation("branch.create", json!({"branch":"feature"}))["phase"],
        "completed"
    );
    assert_eq!(
        f.operation("branch.switch", json!({"branch":"feature"}))["phase"],
        "completed"
    );
    assert_eq!(f.snapshot()["branch"], "feature");
    assert_eq!(
        f.call("git.history", json!({})).unwrap()["commits"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let remote = f.base.join("remote.git");
    let status = Command::new("git")
        .args(["init", "--bare", "-q"])
        .arg(&remote)
        .status()
        .unwrap();
    assert!(status.success());
    f.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    f.git(&["config", "push.default", "current"]);
    assert_eq!(f.operation("push", json!({}))["phase"], "completed");
    assert_eq!(f.operation("fetch", json!({}))["phase"], "completed");
}
type Script = Arc<dyn Fn(crate::ModelRequest<'_>) -> String + Send + Sync>;
struct Factory(Script);
struct Scripted(Script);
impl crate::ModelFactory for Factory {
    fn protocol(&self) -> crate::ModelProtocol {
        crate::ModelProtocol::OpenAiCompatible
    }
    fn describe(&self, _: &crate::ProviderCredentials) -> crate::ProviderDescriptor {
        crate::ProviderDescriptor {
            protocol: self.protocol(),
            display_name: "test".into(),
            fields: vec![],
        }
    }
    fn build(
        &self,
        _: &crate::ModelConfig,
        _: &crate::ProviderCredentials,
    ) -> Result<Box<dyn crate::Model>, crate::ModelError> {
        Ok(Box::new(Scripted(self.0.clone())))
    }
}
impl crate::Model for Scripted {
    fn provider(&self) -> &str {
        "test"
    }
    fn model_id(&self) -> &str {
        "test"
    }
    fn stream(
        &mut self,
        request: crate::ModelRequest<'_>,
        _: &mut dyn crate::ModelEventSink,
    ) -> Result<crate::ModelResponse, crate::ModelError> {
        assert!(request.tools.is_empty());
        Ok(crate::test_support::response(
            &(self.0)(request),
            crate::FinishReason::Completed,
        ))
    }
}
fn model(script: Script) -> (GitModel, Box<dyn Send>) {
    let providers = Arc::new(crate::plugins::services::ProviderRegistry::new());
    let lease = providers
        .register(
            crate::plugin::PluginOwner::for_test(crate::plugin::PluginId::new("test.human-git")),
            Arc::new(Factory(script)),
        )
        .unwrap();
    (
        GitModel {
            providers,
            config: crate::ModelConfig::default(),
            credentials: crate::ProviderCredentials::default(),
            on_allowance_refresh: Arc::new(|_, _| {}),
        },
        Box::new(lease),
    )
}
#[test]
fn development_git_refreshes_allowance_once_even_when_generation_fails() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for (message, answer, phase, calls) in [
        ("Use a handwritten message", "", "completed", 0),
        ("", "Generated message", "completed", 1),
        ("", "", "failed", 1),
    ] {
        let f = Fixture::new();
        f.repository();
        fs::write(f.project.join("file.txt"), "staged change\n").unwrap();
        f.git(&["add", "--", "file.txt"]);
        let model_calls = Arc::new(AtomicUsize::new(0));
        let seen = model_calls.clone();
        let (mut model, _lease) = model(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
            answer.into()
        }));
        let refreshes = Arc::new(AtomicUsize::new(0));
        let seen = refreshes.clone();
        model.on_allowance_refresh = Arc::new(move |_, _| {
            seen.fetch_add(1, Ordering::SeqCst);
        });
        let request = json!({
            "operationId":dev_id(), "action":"commit", "message":message, "expected":f.snapshot()
        });
        for _ in 0..2 {
            let row = f.run(request.clone(), Some(model.clone()));
            assert_eq!(row["phase"], phase, "{row}");
            assert_eq!(model_calls.load(Ordering::SeqCst), calls);
            assert_eq!(refreshes.load(Ordering::SeqCst), 1);
        }
    }
}

#[test]
fn development_git_keeps_middle_of_staged_patch_that_fits_model() {
    let f = Fixture::new();
    f.repository();
    let half = "ordinary source line\n".repeat(1800);
    fs::write(
        f.project.join("file.txt"),
        format!("{half}MIDDLE_CHANGE\n{half}"),
    )
    .unwrap();
    f.git(&["add", "--", "file.txt"]);
    let (mut provider, _lease) = model(Arc::new(|request| {
        if format!("{:?}", request.items).contains("MIDDLE_CHANGE") {
            "Complete evidence".into()
        } else {
            "Missing middle".into()
        }
    }));
    provider.config.max_context_tokens = Some(32_768);
    let row = f.run(
        json!({"operationId":dev_id(),"action":"generate","expected":f.snapshot()}),
        Some(provider),
    );
    assert_eq!(row["message"], "Complete evidence", "{row}");
}

#[test]
fn development_git_manual_message_skips_oversized_patch() {
    let f = Fixture::new();
    f.repository();
    // A textual diff exceeds the local capture limit. A hand-written
    // commit needs an index check, regardless of patch size.
    fs::write(
        f.project.join("large.txt"),
        "ordinary text\n".repeat(1_350_000),
    )
    .unwrap();
    f.git(&["add", "--", "large.txt"]);
    let (provider, _lease) = model(Arc::new(|_| panic!("manual commit must not use a model")));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"commit","expected":f.snapshot(),"message":"Add large text file"}),
        Some(provider),
    );
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(row["message"], "Add large text file");
}

#[test]
fn development_git_large_staged_patch_uses_one_model_request() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("bundle.min.js"), "MINIFIED".repeat(440_000)).unwrap();
    fs::write(f.project.join("file.txt"), "SOURCE_DETAIL").unwrap();
    f.git(&["add", "--", "bundle.min.js", "file.txt"]);
    fs::write(f.project.join("package-lock.json"), "LOCKFILE_CONTENT\n").unwrap();
    f.git(&["add", "--", "package-lock.json"]);
    let head = f.git(&["rev-parse", "HEAD"]);
    let expected = f.snapshot();
    let start = Instant::now();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let (provider, _lease) = model(Arc::new(move |request| {
        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let crate::model::ModelItem::User { content } = &request.items[0] else {
            panic!("expected staged evidence");
        };
        let crate::model::ContentPart::Text(input) = &content[0] else {
            panic!("expected text");
        };
        eprintln!(
            "large bundle sample: {} evidence bytes, one request, {:?} local preparation",
            input.len(),
            start.elapsed(),
        );
        if input.contains("SOURCE_DETAIL")
            && input.contains("bundle.min.js")
            && input.contains("package-lock.json")
            && !input.contains("LOCKFILE_CONTENT")
            && !input.contains("MINIFIED")
        {
            "Update source and bundle".into()
        } else {
            "Partial evidence".into()
        }
    }));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"generate","expected":expected}),
        Some(provider),
    );
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(row["message"], "Update source and bundle");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
}

#[test]
fn development_git_patch_over_32kib_is_statistics_only() {
    let f = Fixture::new();
    f.repository();
    let blob = "A".repeat(33 * 1024);
    fs::write(f.project.join("entry.js"), &blob).unwrap();
    fs::write(f.project.join("note.txt"), "SMALL_SOURCE_CHANGE\n").unwrap();
    f.git(&["add", "--", "entry.js", "note.txt"]);
    let (provider, _lease) = model(Arc::new(|request| {
        let crate::model::ModelItem::User { content } = &request.items[0] else {
            panic!("expected staged evidence");
        };
        let crate::model::ContentPart::Text(input) = &content[0] else {
            panic!("expected text");
        };
        if input.contains("entry.js")
            && input.contains("patch omitted")
            && input.contains("SMALL_SOURCE_CHANGE")
            && !input.contains(&"A".repeat(64))
        {
            "Update source beside a generated bundle".into()
        } else {
            "Partial evidence".into()
        }
    }));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"generate","expected":f.snapshot()}),
        Some(provider),
    );
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(row["message"], "Update source beside a generated bundle");
}

#[test]
fn development_git_excerpt_keeps_unique_middle_changes_and_samples_multiple_files() {
    let f = Fixture::new();
    f.repository();
    let padding = "unchanged context\n".repeat(20);
    for file in ["first.txt", "second.txt"] {
        let before = format!(
            "FIRST_OLD\n{padding}{}CENTER_OLD\n{}{padding}LAST_OLD\n",
            "repeat old\n".repeat(400),
            "repeat old\n".repeat(400)
        );
        fs::write(f.project.join(file), before).unwrap();
    }
    f.git(&["add", "--", "first.txt", "second.txt"]);
    f.git(&["commit", "-qm", "Baseline"]);
    for file in ["first.txt", "second.txt"] {
        let after = format!(
            "FIRST_NEW\n{padding}{}CENTER_{file}\n{}{padding}LAST_NEW\n",
            "repeat new\n".repeat(400),
            "repeat new\n".repeat(400)
        );
        fs::write(f.project.join(file), after).unwrap();
    }
    fs::write(f.project.join("tiny.md"), "DOCUMENTED_BEHAVIOR\n").unwrap();
    fs::write(
        f.project.join("line.txt"),
        format!("START{}END\n", "é".repeat(2000)),
    )
    .unwrap();
    f.git(&[
        "add",
        "--",
        "first.txt",
        "second.txt",
        "tiny.md",
        "line.txt",
    ]);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let observed = seen.clone();
    let (mut provider, _lease) = model(Arc::new(move |request| {
        let crate::model::ModelItem::User { content } = &request.items[0] else {
            panic!("expected user evidence")
        };
        let crate::model::ContentPart::Text(text) = &content[0] else {
            panic!("expected textual evidence")
        };
        observed.lock().unwrap().push(text.clone());
        "Describe behavior changes".into()
    }));
    provider.config.max_context_tokens = Some(3000);
    for _ in 0..2 {
        let row = f.run(
            json!({"operationId":dev_id(),"action":"generate","expected":f.snapshot()}),
            Some(provider.clone()),
        );
        assert_eq!(row["phase"], "completed", "{row}");
    }
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "one request per generation");
    assert_eq!(
        seen[0], seen[1],
        "same staged input must yield the same evidence"
    );
    let input = &seen[0];
    for evidence in [
        "CENTER_first.txt",
        "CENTER_second.txt",
        "FIRST_NEW",
        "LAST_NEW",
        "occurs 800 times",
        "DOCUMENTED_BEHAVIOR",
        "bytes total",
    ] {
        assert!(input.contains(evidence), "missing {evidence} from {input}");
    }
    assert!(!input.contains("\n unchanged context"));
}

#[test]
fn development_git_manifest_keeps_renames_binary_modes_and_literal_paths() {
    let f = Fixture::new();
    f.repository();
    let unusual = "- 中 文.md";
    fs::write(f.project.join(unusual), "STAGED_DOC_DETAIL\n").unwrap();
    fs::write(f.project.join("opaque.bin"), b"\0BINARY_DETAIL").unwrap();
    fs::write(f.project.join("yarn.lock"), "DO_NOT_SEND_LOCK_BODY\n").unwrap();
    fs::write(
        f.project.join("package.json"),
        r#"{"dependencies":{"a":"12.3.4"}}"#,
    )
    .unwrap();
    f.git(&["mv", "--", "file.txt", "renamed.txt"]);
    f.git(&[
        "add",
        "--",
        unusual,
        "opaque.bin",
        "yarn.lock",
        "package.json",
    ]);
    f.git(&["update-index", "--chmod=+x", "renamed.txt"]);
    fs::write(f.project.join(unusual), "UNSTAGED_DOC_DETAIL\n").unwrap();
    let (provider, _lease) = model(Arc::new(move |request| {
        let crate::model::ModelItem::User { content } = &request.items[0] else {
            panic!("expected user evidence")
        };
        let crate::model::ContentPart::Text(text) = &content[0] else {
            panic!("expected textual evidence")
        };
        for value in [
            unusual,
            "STAGED_DOC_DETAIL",
            "renamed",
            "file.txt",
            "renamed.txt",
            "opaque.bin",
            " binary",
            "100644 -> 100755",
            "yarn.lock",
            "12.3.4",
        ] {
            assert!(text.contains(value), "missing {value} from {text}");
        }
        for value in [
            "BINARY_DETAIL",
            "DO_NOT_SEND_LOCK_BODY",
            "UNSTAGED_DOC_DETAIL",
        ] {
            assert!(!text.contains(value), "unexpected {value} from {text}");
        }
        "Describe staged changes".into()
    }));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"generate","expected":f.snapshot()}),
        Some(provider),
    );
    assert_eq!(row["phase"], "completed", "{row}");
}

#[test]
fn development_git_cancel_before_collection_skips_model() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("file.txt"), "staged content\n").unwrap();
    f.git(&["add", "--", "file.txt"]);
    let expected = f.snapshot();
    let request = json!({"operationId":dev_id(),"action":"generate","expected":expected});
    let lock = super::git::test_repository_lock(&Project::new(&f.project)).unwrap();
    let guard = lock.lock().unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let (provider, _lease) = model(Arc::new(move |_| {
        observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        "Unexpected request".into()
    }));
    f.service
        .request("git.start", request.clone(), Some(provider))
        .unwrap();
    f.call("git.cancel", json!({"operationId":request["operationId"]}))
        .unwrap();
    drop(guard);
    let row = f.run(request, None);
    assert_eq!(row["phase"], "cancelled", "{row}");
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn development_git_generates_with_an_unborn_head() {
    let f = Fixture::new();
    f.git(&["init", "-q", "--template="]);
    fs::write(f.project.join("README.md"), "INITIAL_DOCUMENTATION\n").unwrap();
    f.git(&["add", "--", "README.md"]);
    let (provider, _lease) = model(Arc::new(|request| {
        assert!(format!("{:?}", request.items).contains("INITIAL_DOCUMENTATION"));
        "Add initial documentation".into()
    }));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"generate","expected":f.snapshot()}),
        Some(provider),
    );
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(f.snapshot()["head"], "");
}

#[test]
fn development_git_lockfile_only_uses_statistics() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("yarn.lock"), "DO_NOT_SEND_LOCK_BODY\n").unwrap();
    f.git(&["add", "--", "yarn.lock"]);
    let (provider, _lease) = model(Arc::new(|request| {
        let input = format!("{:?}", request.items);
        assert!(input.contains("yarn.lock") && input.contains("+1 -0"));
        assert!(!input.contains("DO_NOT_SEND_LOCK_BODY"));
        "Update Yarn lockfile".into()
    }));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"generate","expected":f.snapshot()}),
        Some(provider),
    );
    assert_eq!(row["phase"], "completed", "{row}");
}

#[test]
fn development_git_commit_instructions_apply_to_generation_only() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("file.txt"), "STAGED_EVIDENCE").unwrap();
    f.git(&["add", "--", "file.txt"]);
    let guidance = "Prefix the subject with feat(core):";
    f.call("git.settings.set", json!({"commitInstructions":guidance}))
        .unwrap();
    let (provider, _lease) = model(Arc::new(move |request| {
        assert!(request.instructions.unwrap().contains(guidance));
        let input = format!("{:?}", request.items);
        assert!(input.contains("STAGED_EVIDENCE"), "{input}");
        assert!(!input.contains(guidance));
        "feat(core): Describe staged changes".into()
    }));
    let initial = f.git(&["rev-parse", "HEAD"]);
    for action in ["generate", "commit"] {
        let row = f.run(
            json!({"operationId":dev_id(),"action":action,"expected":f.snapshot(),"message":""}),
            Some(provider.clone()),
        );
        assert_eq!(row["phase"], "completed", "{row}");
        assert_eq!(row["message"], "feat(core): Describe staged changes");
        if action == "generate" {
            assert_eq!(f.git(&["rev-parse", "HEAD"]), initial);
        }
    }
    assert_eq!(
        f.git(&["log", "-1", "--format=%s"]),
        "feat(core): Describe staged changes"
    );
    fs::write(f.project.join("file.txt"), "Second change").unwrap();
    f.git(&["add", "--", "file.txt"]);
    let handwritten = "Keep this handwritten subject";
    let row = f.operation("commit", json!({"message":handwritten}));
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(f.git(&["log", "-1", "--format=%s"]), handwritten);
}

#[test]
fn development_git_canonical_private_paths_preserve_staged_index_and_commit() {
    let mut f = Fixture::new();
    f.repository();
    fs::create_dir_all(&f.storage).unwrap();
    // Windows canonicalization introduces \\?\, unlike the old plain-path fixture.
    f.service = Arc::new(DevelopmentService::new(
        Project::new(f.project.canonicalize().unwrap()),
        &f.storage.canonicalize().unwrap(),
    ));
    fs::write(f.project.join("file.txt"), "CANONICAL_STAGED\n").unwrap();
    f.git(&["add", "file.txt"]);
    fs::write(f.project.join("file.txt"), "UNSTAGED_SECRET\n").unwrap();
    let (provider, _guard) = model(Arc::new(|request| {
        let input = format!("{:?}", request.items);
        assert!(input.contains("CANONICAL_STAGED"), "{input}");
        assert!(!input.contains("UNSTAGED_SECRET"), "{input}");
        "Keep canonical staged content".into()
    }));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"commit","expected":f.snapshot(),"message":"","language":"en"}),
        Some(provider),
    );
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(f.git(&["show", "HEAD:file.txt"]), "CANONICAL_STAGED");
    assert_eq!(
        fs::read_to_string(f.project.join("file.txt")).unwrap(),
        "UNSTAGED_SECRET\n"
    );
}
#[test]
fn development_generated_commit_uses_staged_data_and_requested_languages() {
    for (language, system, expected) in [
        ("en", "zh-CN", "English"),
        ("zh-Hans", "en", "Simplified Chinese"),
        ("zh-Hant", "en", "Traditional Chinese"),
        ("system", "zh-TW", "Traditional Chinese"),
    ] {
        let f = Fixture::new();
        f.repository();
        // Force stat-cache reuse deterministically: same byte length and
        // timestamp, with ctime ignored. The model must still receive blobs
        // from the staged index rather than the live worktree optimization.
        f.git(&["config", "core.trustctime", "false"]);
        f.git(&["config", "core.checkstat", "minimal"]);
        fs::write(f.project.join("file.txt"), "STAGED_EVIDENCE\n").unwrap();
        let modified = std::time::SystemTime::now() - Duration::from_secs(60);
        let times = std::fs::FileTimes::new().set_modified(modified);
        fs::File::options()
            .write(true)
            .open(f.project.join("file.txt"))
            .unwrap()
            .set_times(times)
            .unwrap();
        f.git(&["add", "file.txt"]);
        fs::write(f.project.join("file.txt"), "UNSTAGED_SECRET\n").unwrap();
        fs::File::options()
            .write(true)
            .open(f.project.join("file.txt"))
            .unwrap()
            .set_times(times)
            .unwrap();
        let script: Script = Arc::new(move |request| {
            assert!(request.instructions.unwrap().contains(expected));
            let input = format!("{:?}", request.items);
            assert!(input.contains("STAGED_EVIDENCE"), "{input}");
            assert!(!input.contains("UNSTAGED_SECRET"));
            "Describe approved changes".into()
        });
        let (model, _lease) = model(script);
        let row=f.run(json!({"operationId":dev_id(),"action":"commit","expected":f.snapshot(),"message":"  ","language":language,"systemLanguage":system}),Some(model));
        assert_eq!(row["phase"], "completed", "{row}");
        assert_eq!(
            f.git(&["log", "-1", "--format=%s"]),
            "Describe approved changes"
        );
    }
}
fn dev_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
#[test]
fn development_generation_failure_and_index_change_cannot_commit() {
    for change in [false, true] {
        let f = Fixture::new();
        f.repository();
        fs::write(f.project.join("file.txt"), "approved\n").unwrap();
        f.git(&["add", "file.txt"]);
        let head = f.git(&["rev-parse", "HEAD"]);
        let root = f.project.clone();
        let script: Script = Arc::new(move |_| {
            if change {
                fs::write(root.join("file.txt"), "different\n").unwrap();
                assert!(
                    Command::new("git")
                        .current_dir(&root)
                        .args(["add", "file.txt"])
                        .status()
                        .unwrap()
                        .success()
                );
                "Old description".into()
            } else {
                String::new()
            }
        });
        let (model, _lease) = model(script);
        let row = f.run(
            json!({"operationId":dev_id(),"action":"commit","expected":f.snapshot(),"message":""}),
            Some(model),
        );
        assert_eq!(row["phase"], "failed", "{row}");
        assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
        assert!(!f.git(&["diff", "--cached"]).is_empty());
        if change {
            assert_eq!(row["message"], "Old description");
        }
    }
}
#[test]
fn development_generation_only_and_cancel_preserve_history() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("file.txt"), "approved\n").unwrap();
    f.git(&["add", "file.txt"]);
    let head = f.git(&["rev-parse", "HEAD"]);
    let (model, _lease) = model(Arc::new(|request| {
        request.cancel.cancel();
        "Should not commit".into()
    }));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"commit","expected":f.snapshot(),"message":""}),
        Some(model),
    );
    assert_eq!(row["phase"], "cancelled");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
    let (model, _lease) = self::model(Arc::new(|_| "Preview only".into()));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"generate","expected":f.snapshot()}),
        Some(model),
    );
    assert_eq!(row["phase"], "completed");
    assert_eq!(row["message"], "Preview only");
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
}
#[cfg(unix)]
#[test]
fn development_git_honors_hooks_and_filters_on_human_writes() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.repository();
    fs::write(
        f.project.join(".gitattributes"),
        "file.txt filter=example\n",
    )
    .unwrap();
    f.git(&["config", "filter.example.clean", "tr a-z A-Z"]);
    fs::write(f.project.join("file.txt"), "lowercase\n").unwrap();
    assert_eq!(
        f.operation("stage", json!({"paths":["file.txt"]}))["phase"],
        "completed"
    );
    assert_eq!(f.git(&["show", ":file.txt"]), "LOWERCASE");
    let hook = f.project.join(".git/hooks/pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\nprintf 'called' > hook-marker\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    let row = f.operation("commit", json!({"message":"Human configured workflow"}));
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(
        fs::read_to_string(f.project.join("hook-marker")).unwrap(),
        "called"
    );
}
#[cfg(unix)]
#[test]
fn development_pty_single_writer_resize_replay_and_close() {
    use base64::Engine;
    let f = Fixture::new();
    let row = f
        .call(
            "terminal.create",
            json!({"operationId":"terminal-one","clientId":"first","shell":"/bin/sh"}),
        )
        .unwrap();
    assert_eq!(row["id"], "terminal-one");
    assert_eq!(
        f.call(
            "terminal.create",
            json!({"operationId":"terminal-one","clientId":"first","shell":"/bin/sh"})
        )
        .unwrap()["id"],
        "terminal-one"
    );
    assert_eq!(
        f.call(
            "terminal.create",
            json!({"operationId":"terminal-one","clientId":"second","shell":"/bin/sh"})
        )
        .unwrap_err(),
        "operation_conflict"
    );
    assert_eq!(
        f.call(
            "terminal.claim",
            json!({"id":"terminal-one","clientId":"second"})
        )
        .unwrap()["controlled"],
        false
    );
    let input = json!({"id":"terminal-one","clientId":"first","lease":1,"sequence":0,"data":"printf 'ONE_MARKER\\n'\n"});
    f.call("terminal.input", input.clone()).unwrap();
    f.call("terminal.input", input).unwrap();
    f.call(
        "terminal.resize",
        json!({"id":"terminal-one","clientId":"first","lease":1,"rows":33,"cols":111}),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let captured = loop {
        let row = f.service.terminal_output("terminal-one", 0).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(row["data"].as_str().unwrap())
            .unwrap();
        if String::from_utf8_lossy(&bytes).contains("ONE_MARKER\r\n") {
            break bytes;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!captured.is_empty());
    let claim = f
        .call(
            "terminal.claim",
            json!({"id":"terminal-one","clientId":"second","takeover":true}),
        )
        .unwrap();
    assert_eq!(claim["lease"], 2);
    assert!(
        f.call(
            "terminal.input",
            json!({"id":"terminal-one","clientId":"first","lease":1,"sequence":1,"data":"bad"})
        )
        .is_err()
    );
    let other = Fixture::new();
    assert!(other.service.terminal_output("terminal-one", 0).is_err());
    f.call("terminal.close", json!({"id":"terminal-one"}))
        .unwrap();
    assert_eq!(
        f.call("terminal.list", json!({})).unwrap()["terminals"][0]["phase"],
        "ended"
    );
    let reopened = Arc::new(DevelopmentService::new(
        Project::new(&f.project),
        &f.storage,
    ));
    assert_eq!(
        reopened.request("terminal.list", json!({}), None).unwrap()["terminals"],
        json!([])
    );
    assert!(reopened.terminal_output("terminal-one", 0).is_err());
}

#[test]
fn development_unborn_index_unstage_preserves_both_disk_and_no_history() {
    let f = Fixture::new();
    f.git(&["init", "--template=", "-q"]);
    fs::write(f.project.join("first"), "staged").unwrap();
    f.git(&["add", "first"]);
    fs::write(f.project.join("first"), "newer").unwrap();
    let row = f.operation("unstage", json!({"paths":["first"]}));
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(f.git(&["ls-files"]), "");
    assert_eq!(
        fs::read_to_string(f.project.join("first")).unwrap(),
        "newer"
    );
}
#[cfg(unix)]
#[test]
fn development_terminal_close_reaps_shell_background_jobs() {
    let f = Fixture::new();
    f.call(
        "terminal.create",
        json!({"operationId":"children","clientId":"owner","shell":"/bin/sh"}),
    )
    .unwrap();
    f.call(
        "terminal.input",
        json!({"id":"children","clientId":"owner","lease":1,"sequence":0,"data": concat!(
            "sh -c 'trap \"\" TERM; echo ready > background-ready; sleep 2; touch orphan-background' & ",
            "sh -c 'trap \"\" TERM; echo ready > foreground-ready; sleep 2; touch orphan-foreground'\n"
        )}),
    ).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(f.project.join("background-ready").exists()
        && f.project.join("foreground-ready").exists())
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    f.call("terminal.close", json!({"id":"children"})).unwrap();
    f.call("terminal.close", json!({"id":"children"})).unwrap();
    std::thread::sleep(Duration::from_millis(2100));
    assert!(!f.project.join("orphan-background").exists());
    assert!(!f.project.join("orphan-foreground").exists());
}
#[test]
fn development_large_staged_diff_includes_every_segment() {
    let f = Fixture::new();
    f.repository();
    let content = (0..3000)
        .map(|i| format!("evidence_line_{i}\n"))
        .collect::<String>();
    fs::write(f.project.join("file.txt"), content).unwrap();
    f.git(&["add", "file.txt"]);
    let seen = Arc::new(Mutex::new(String::new()));
    let captured = seen.clone();
    let (model, _lease) = model(Arc::new(move |req| {
        captured
            .lock()
            .unwrap()
            .push_str(&format!("{:?}", req.items));
        "Summarize evidenced code changes".into()
    }));
    let row = f.run(
        json!({"operationId":dev_id(),"action":"generate","expected":f.snapshot(),"language":"en"}),
        Some(model),
    );
    assert_eq!(row["phase"], "completed", "{row}");
    let seen = seen.lock().unwrap();
    assert!(seen.contains("evidence_line_0"));
    assert!(seen.contains("evidence_line_2999"));
}
#[test]
fn development_draft_recovery_does_not_overwrite_another_client() {
    let f = Fixture::new();
    f.call("editor.draft.save",json!({"clientId":"old-window","expectedVersion":0,"path":"a","text":"recover me","version":"old"})).unwrap();
    let recovered = f
        .call("editor.drafts.recover", json!({"clientId":"new-window"}))
        .unwrap();
    assert_eq!(recovered["documents"][0]["text"], "recover me");
    assert_eq!(
        f.call("editor.drafts", json!({"clientId":"old-window"}))
            .unwrap()["documents"][0]["text"],
        "recover me"
    );
    f.service.close().unwrap();
    assert_eq!(
        f.call("editor.drafts", json!({"clientId":"new-window"}))
            .unwrap_err(),
        "host_closed"
    );
}

#[cfg(unix)]
#[test]
fn development_git_private_index_excludes_late_external_staging() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("file.txt"), "approved staged\n").unwrap();
    f.git(&["add", "file.txt"]);
    fs::create_dir_all(f.project.join(".git/hooks")).unwrap();
    let hook = f.project.join(".git/hooks/pre-commit");
    fs::write(&hook,"#!/bin/sh\nprintf 'late external\\n' > file.txt\nGIT_INDEX_FILE=.git/index git add -- file.txt\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    let row = f.operation("commit", json!({"message":"Approved snapshot"}));
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(f.git(&["show", "HEAD:file.txt"]), "approved staged");
    assert_eq!(f.git(&["show", ":file.txt"]), "late external");
}
#[test]
fn development_uncertain_commit_receipt_reconciles_parent_tree_message() {
    let f = Fixture::new();
    f.repository();
    fs::write(f.project.join("file.txt"), "approved staged\n").unwrap();
    f.git(&["add", "file.txt"]);
    let req = json!({"operationId":"recover-commit","action":"commit","message":"Approved snapshot","expected":f.snapshot()});
    assert_eq!(f.run(req.clone(), None)["phase"], "completed");
    f.service.close().unwrap();
    let mut saved: Value = f.service.store.load("git-operations.json").unwrap();
    saved["rows"]["recover-commit"]["view"]["phase"] = json!("committing");
    f.service.store.save("git-operations.json", &saved).unwrap();
    fs::write(f.project.join("file.txt"), "later staged\n").unwrap();
    f.git(&["add", "file.txt"]);
    let head = f.git(&["rev-parse", "HEAD"]);
    let service = Arc::new(DevelopmentService::new(
        Project::new(&f.project),
        &f.storage,
    ));
    assert_eq!(
        service.request("git.start", req, None).unwrap()["phase"],
        "completed"
    );
    assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
}
#[test]
fn development_file_identity_detects_same_size_same_mtime_replacement() {
    let f = Fixture::new();
    let path = f.project.join("file.txt");
    fs::write(&path, "old").unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let snapshot = f
        .call("editor.inspect", json!({"path":"file.txt"}))
        .unwrap();
    fs::write(&path, "new").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(f.call("editor.delete",json!({"operationId":"stale-delete","path":"file.txt","version":snapshot["version"],"confirmed":true})).unwrap_err(),"file_conflict");
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
}

#[test]
fn development_missing_draft_requires_explicit_recreate_and_never_clobbers() {
    let f = Fixture::new();
    assert!(
        f.call(
            "editor.save",
            json!({"operationId":"old-missing","path":"restored","version":"old","text":"draft"})
        )
        .is_err()
    );
    f.call("editor.save",json!({"operationId":"recreate","path":"restored","version":"missing","text":"draft\n","bom":true,"newline":"crlf"})).unwrap();
    assert_eq!(
        fs::read(f.project.join("restored")).unwrap(),
        b"\xef\xbb\xbfdraft\r\n"
    );
    assert!(f.call("editor.save",json!({"operationId":"newly-exists","path":"restored","version":"missing","text":"clobber"})).is_err());
    assert_eq!(
        fs::read(f.project.join("restored")).unwrap(),
        b"\xef\xbb\xbfdraft\r\n"
    );
}
#[cfg(windows)]
#[test]
fn development_windows_conpty_input_lease_resize_and_job_close() {
    if !windows_terminal_redirected_child() {
        return;
    }
    let f = Fixture::new();
    // Exercise the PTY transport with the system command interpreter. User
    // PowerShell profiles/PSReadLine prompts are not part of this invariant.
    let choices = f.call("terminal.shells", json!({})).unwrap();
    let shell = choices["shells"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find(|shell| {
            Path::new(shell)
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
        })
        .expect("Windows system command interpreter");
    f.call(
        "terminal.create",
        json!({"operationId":"win-native","clientId":"owner","shell":shell}),
    )
    .unwrap();
    assert!(f.service.has_live_work());
    f.call(
        "terminal.resize",
        json!({"id":"win-native","clientId":"owner","lease":1,"rows":30,"cols":100}),
    )
    .unwrap();
    windows_terminal_probe(&f);
    let lease = f
        .call(
            "terminal.claim",
            json!({"id":"win-native","clientId":"other","takeover":true}),
        )
        .unwrap();
    assert_eq!(lease["lease"], 2);
    f.call("terminal.close", json!({"id":"win-native"}))
        .unwrap();
    assert!(!f.service.has_live_work());
    assert_eq!(
        f.call("terminal.list", json!({})).unwrap()["terminals"][0]["phase"],
        "ended"
    );
}

#[cfg(windows)]
fn windows_terminal_redirected_child() -> bool {
    const CHILD: &str = "CLAT_CONPTY_REDIRECTED_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    // Re-enter only this test with all parent streams redirected. The shell
    // must use ConPTY, not duplicate the test process's EOF stdin/captured stdout.
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "development::tests::development_windows_conpty_input_lease_resize_and_job_close",
            "--nocapture",
        ])
        .env(CHILD, "1");
    let output = crate::process::capture_command(command, 256 * 1024, crate::test_support::HANG)
        .expect("redirected ConPTY child must finish within time/output limits");
    assert!(
        output.status.success(),
        "redirected ConPTY child failed: stdout={:?}, stderr={:?}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

#[cfg(windows)]
fn windows_terminal_probe(f: &Fixture) {
    use base64::Engine;
    // Queue input without guessing prompt text; keep responding to terminal
    // queries while consuming output. The caret prevents input echo from
    // containing the marker, so only executed output satisfies the assertion.
    f.call("terminal.input",json!({"id":"win-native","clientId":"owner","lease":1,"sequence":0,"data":"echo CLAT_NA^TIVE_PTY\r"})).unwrap();
    let (mut offset, mut sequence, mut answered) = (0, 1, 0);
    let mut output = String::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let row = f.service.terminal_output("win-native", offset).unwrap();
        offset = row["offset"].as_u64().unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(row["data"].as_str().unwrap())
            .unwrap();
        output.push_str(&String::from_utf8_lossy(&bytes));
        let queries = output.matches("\u{1b}[6n").count();
        while answered < queries {
            f.call("terminal.input",json!({"id":"win-native","clientId":"owner","lease":1,"sequence":sequence,"data":"\u{1b}[1;1R"})).unwrap();
            sequence += 1;
            answered += 1;
        }
        if output.contains("CLAT_NATIVE_PTY") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "ConPTY did not execute the probe: {output:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn development_unstage_rename_restores_both_index_paths() {
    let f = Fixture::new();
    f.repository();
    fs::rename(f.project.join("file.txt"), f.project.join("renamed.txt")).unwrap();
    f.git(&["add", "-A"]);
    fs::write(f.project.join("renamed.txt"), "after rename\n").unwrap();
    let diff = f
        .call("git.diff", json!({"path":"renamed.txt","staged":false}))
        .unwrap();
    assert_eq!(diff["left"], "before\n");
    assert_eq!(diff["right"], "after rename\n");
    let files = f.snapshot()["files"].as_array().unwrap().clone();
    assert!(
        files
            .iter()
            .any(|file| file["path"] == "renamed.txt" && file["previousPath"] == "file.txt")
    );
    let row = f.operation("unstage", json!({"paths":["renamed.txt"]}));
    assert_eq!(row["phase"], "completed", "{row}");
    assert_eq!(f.git(&["ls-files"]), "file.txt");
    assert!(f.project.join("renamed.txt").is_file());
    assert!(!f.project.join("file.txt").exists());
}

#[test]
fn development_failed_receipt_admission_never_leaves_a_live_operation() {
    let f = Fixture::new();
    let request = json!({"operationId":"cannot-record","action":"fetch","message":"x".repeat(64 * 1024 * 1024)});
    assert_eq!(f.call("git.start", request).unwrap_err(), "state_limit");
    assert!(!f.service.has_live_work());
    assert_eq!(
        f.call("git.operation", json!({"operationId":"cannot-record"}))
            .unwrap_err(),
        "operation_missing"
    );
    assert_eq!(fs::read_dir(&f.project).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn development_private_state_rejects_directory_aliases_between_projects() {
    let f = Fixture::new();
    f.call("git.settings", json!({})).unwrap();
    assert!(
        !f.storage.join("development").exists(),
        "reading defaults is read-only"
    );
    f.service.store.dir().unwrap();
    let developer = f.storage.join("development");
    let owner = fs::read_dir(&developer)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let other = developer.join("other-project");
    fs::rename(&owner, &other).unwrap();
    std::os::unix::fs::symlink("other-project", &owner).unwrap();
    assert!(f.call("git.settings", json!({})).is_err());
    assert!(
        f.call("git.settings.set", json!({"autoPush":true}))
            .is_err(),
        "writing must reject the same alias"
    );
    assert!(!other.join("git-settings.json").exists());
}

#[cfg(unix)]
#[test]
fn development_terminal_initial_size_remove_and_retry_never_respawns() {
    use base64::Engine;
    let f = Fixture::new();
    let request =
        json!({"operationId":"sized","clientId":"owner","shell":"/bin/sh","rows":31,"cols":123});
    f.call("terminal.create", request.clone()).unwrap();
    f.call(
        "terminal.input",
        json!({"id":"sized","clientId":"owner","lease":1,"sequence":0,"data":"stty size\n"}),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let output = f.service.terminal_output("sized", 0).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(output["data"].as_str().unwrap())
            .unwrap();
        if String::from_utf8_lossy(&bytes).contains("31 123") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "initial PTY geometry was not applied"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        f.call(
            "terminal.remove",
            json!({"operationId":"unconfirmed","id":"sized"})
        )
        .unwrap_err(),
        "confirmation_required"
    );
    let remove = json!({"operationId":"remove-sized","id":"sized","confirmed":true});
    let result = f.call("terminal.remove", remove.clone()).unwrap();
    assert_eq!(f.call("terminal.remove", remove).unwrap(), result);
    assert!(
        f.call("terminal.list", json!({})).unwrap()["terminals"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        f.call("terminal.create", request.clone()).unwrap_err(),
        "terminal_ended"
    );
    assert!(!f.service.has_live_work());
    assert!(f.service.terminal_output("sized", 0).is_err());
    let reopened = Arc::new(DevelopmentService::new(
        Project::new(&f.project),
        &f.storage,
    ));
    assert_eq!(
        reopened
            .request("terminal.create", request, None)
            .unwrap_err(),
        "terminal_ended"
    );
}
#[cfg(unix)]
#[test]
fn development_terminal_ended_cleanup_preserves_live_and_other_project() {
    let f = Fixture::new();
    let other = Fixture::new();
    for fixture in [&f, &other] {
        for id in ["live", "ended"] {
            fixture
                .call(
                    "terminal.create",
                    json!({"operationId":id,"clientId":"owner","shell":"/bin/sh"}),
                )
                .unwrap();
        }
        fixture
            .call("terminal.close", json!({"id":"ended"}))
            .unwrap();
    }
    f.call("terminal.removeEnded", json!({"operationId":"cleanup"}))
        .unwrap();
    let rows = f.call("terminal.list", json!({})).unwrap();
    assert_eq!(rows["terminals"].as_array().unwrap().len(), 1);
    assert_eq!(rows["terminals"][0]["id"], "live");
    assert!(f.service.has_live_work());
    assert!(other.service.terminal_output("ended", 0).is_ok());
}
#[cfg(unix)]
#[test]
fn development_terminal_cold_records_can_rename_remove_and_not_resurrect() {
    let f = Fixture::new();
    let create = json!({"operationId":"old","clientId":"owner","shell":"/bin/sh"});
    f.call("terminal.create", create.clone()).unwrap();
    f.service.close().unwrap();
    let reopened = Arc::new(DevelopmentService::new(
        Project::new(&f.project),
        &f.storage,
    ));
    reopened
        .request(
            "terminal.rename",
            json!({"id":"old","name":"retained"}),
            None,
        )
        .unwrap();
    assert_eq!(
        reopened
            .request("terminal.create", create.clone(), None)
            .unwrap()["name"],
        "retained"
    );
    reopened
        .request(
            "terminal.remove",
            json!({"operationId":"remove-old","id":"old"}),
            None,
        )
        .unwrap();
    assert_eq!(
        reopened
            .request("terminal.create", create, None)
            .unwrap_err(),
        "terminal_ended"
    );
}

#[cfg(unix)]
#[test]
fn development_terminal_remove_rename_compete_without_resurrection() {
    let f = Fixture::new();
    f.call(
        "terminal.create",
        json!({"operationId":"race","clientId":"owner","shell":"/bin/sh"}),
    )
    .unwrap();
    f.call("terminal.close", json!({"id":"race"})).unwrap();
    std::thread::scope(|scope| {
        let service = &f.service;
        let rename = scope.spawn(move || {
            service.request(
                "terminal.rename",
                json!({"id":"race","name":"changed"}),
                None,
            )
        });
        let service = &f.service;
        let remove = scope.spawn(move || {
            service.request(
                "terminal.remove",
                json!({"operationId":"forget","id":"race"}),
                None,
            )
        });
        let _ = rename.join().unwrap();
        remove.join().unwrap().unwrap();
    });
    f.call(
        "terminal.create",
        json!({"operationId":"new","clientId":"owner","shell":"/bin/sh"}),
    )
    .unwrap();
    let rows = f.call("terminal.list", json!({})).unwrap();
    assert_eq!(rows["terminals"].as_array().unwrap().len(), 1);
    assert_eq!(rows["terminals"][0]["id"], "new");
}

#[path = "git/workspace_tests.rs"]
mod git_workspace;

#[test]
fn development_git_snapshot_tracks_local_outgoing_and_incoming_without_network() {
    let f = Fixture::new();
    f.repository();
    assert!(f.snapshot()["tracking"].is_null());
    let branch = f.git(&["symbolic-ref", "--short", "HEAD"]);
    let initial = f.git(&["rev-parse", "HEAD"]);
    // A deliberately unreachable remote proves that snapshot does not contact it.
    f.git(&[
        "remote",
        "add",
        "origin",
        "https://invalid.invalid/no-network.git",
    ]);
    f.git(&["update-ref", "refs/remotes/origin/main", &initial]);
    f.git(&["config", &format!("branch.{branch}.remote"), "origin"]);
    f.git(&[
        "config",
        &format!("branch.{branch}.merge"),
        "refs/heads/main",
    ]);
    let tracking = f.snapshot()["tracking"].clone();
    assert_eq!(tracking["upstream"], "origin/main");
    assert_eq!(tracking["ahead"], 0);
    assert_eq!(tracking["behind"], 0);
    fs::write(f.project.join("file.txt"), "outgoing\n").unwrap();
    f.git(&["add", "file.txt"]);
    f.git(&["commit", "-qm", "local"]);
    let local = f.git(&["rev-parse", "HEAD"]);
    assert_eq!(f.snapshot()["tracking"]["ahead"], 1);
    assert_eq!(f.snapshot()["tracking"]["behind"], 0);
    // Simulate another commit on the upstream branch using a local branch only.
    f.git(&["checkout", "-qb", "upstream-side", &initial]);
    fs::write(f.project.join("file.txt"), "incoming\n").unwrap();
    f.git(&["add", "file.txt"]);
    f.git(&["commit", "-qm", "upstream"]);
    let remote = f.git(&["rev-parse", "HEAD"]);
    f.git(&["update-ref", "refs/remotes/origin/main", &remote]);
    f.git(&["checkout", "-q", &branch]);
    assert_eq!(f.snapshot()["tracking"]["ahead"], 1);
    assert_eq!(f.snapshot()["tracking"]["behind"], 1);
    // A successful push updates the tracking ref; there is nothing left to push.
    f.git(&["update-ref", "refs/remotes/origin/main", &local]);
    assert_eq!(f.snapshot()["tracking"]["ahead"], 0);
    assert_eq!(f.snapshot()["tracking"]["behind"], 0);
    f.git(&["checkout", "-q", "--detach"]);
    assert!(f.snapshot()["tracking"].is_null());
}

#[cfg(unix)]
#[test]
fn desktop_drive_writes_owner_bytes_and_rejects_an_observer() {
    use base64::Engine;
    let f = Fixture::new();
    f.call(
        "terminal.create",
        json!({"operationId":"terminal-one","clientId":"first","shell":"/bin/sh"}),
    )
    .unwrap();
    let epoch = f
        .service
        .terminal_drive_open("terminal-one", "first", 1)
        .unwrap();
    assert_eq!(
        f.service
            .terminal_drive_open("terminal-one", "second", 1)
            .unwrap_err(),
        "terminal_observer"
    );
    assert_eq!(
        f.service
            .terminal_drive_write("terminal-one", "second", 1, epoch, b"nope\n")
            .unwrap_err(),
        "terminal_observer"
    );
    f.service
        .terminal_drive_write(
            "terminal-one",
            "first",
            1,
            epoch,
            b"printf 'DRIVE_MARKER\\n'\n",
        )
        .unwrap();
    let replay = f
        .call(
            "terminal.input",
            json!({"id":"terminal-one","clientId":"first","lease":1,"sequence":0,"data":"printf 'SHOULD_NOT\\n'\n"}),
        )
        .unwrap();
    assert_eq!(replay["sequence"], 1);
    let replaced = f
        .service
        .terminal_drive_open("terminal-one", "first", 1)
        .unwrap();
    assert_ne!(replaced, epoch);
    assert!(
        !f.service
            .terminal_drive_current("terminal-one", "first", 1, epoch)
    );
    assert_eq!(
        f.service
            .terminal_drive_write("terminal-one", "first", 1, epoch, b"stale\n")
            .unwrap_err(),
        "terminal_drive_replaced"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let row = f.service.terminal_output("terminal-one", 0).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(row["data"].as_str().unwrap())
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        if text.contains("DRIVE_MARKER") {
            assert!(!text.contains("SHOULD_NOT"), "{text}");
            break;
        }
        assert!(Instant::now() < deadline, "{text}");
        std::thread::sleep(Duration::from_millis(20));
    }
    f.call(
        "terminal.remove",
        json!({"operationId":"remove-drive","id":"terminal-one","confirmed":true}),
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn shell_device_query_is_answered_before_the_prompt_returns() {
    use base64::Engine;
    let f = Fixture::new();
    f.call(
        "terminal.create",
        json!({"operationId":"terminal-query","clientId":"first","shell":"/bin/sh"}),
    )
    .unwrap();
    f.call(
        "terminal.input",
        json!({"id":"terminal-query","clientId":"first","lease":1,"sequence":0,"data":"printf '\\033[>c\\n'\n"}),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let row = f.service.terminal_output("terminal-query", 0).unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(row["data"].as_str().unwrap())
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        if text.contains("0;276;0c") {
            break;
        }
        assert!(Instant::now() < deadline, "{text}");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
    let row = f.service.terminal_output("terminal-query", 0).unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(row["data"].as_str().unwrap())
        .unwrap();
    let text = String::from_utf8_lossy(&bytes);
    let answers = text.matches("0;276;0c").count();
    assert!((1..=3).contains(&answers), "{text}");
    f.call(
        "terminal.remove",
        json!({"operationId":"remove-query","id":"terminal-query","confirmed":true}),
    )
    .unwrap();
}
