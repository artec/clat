use super::*;
use serde_json::json;

fn request(service: &Arc<GitService>, method: &str, args: Value) -> Result<Value, String> {
    service.worktree_request(&format!("git.worktree.{method}"), &args)
}

fn confirmed(service: &Arc<GitService>, id: &str, intent: Value) -> Value {
    let preview = request(service, "preview", intent.clone()).unwrap();
    json!({"operationId":id,"intent":intent,"confirmation":preview["confirmation"]})
}

fn init_repo(project: &Project) {
    git(project, ["init", "-q", "--template="]).unwrap();
    // A runner core.autocrlf=true checkout rewrites LF to CRLF. Pin the
    // disposable repository so assertions see the bytes this test wrote.
    git(project, ["config", "core.autocrlf", "false"]).unwrap();
}

fn managed_fixture() -> (TestRoot, PathBuf, Project, Arc<GitService>) {
    let root = std::env::temp_dir().join(format!("clat-worktree-{}", uuid::Uuid::new_v4()));
    let _cleanup = TestRoot(root.clone());
    let source = root.join("source");
    std::fs::create_dir_all(&source).unwrap();
    let project = Project::new(&source);
    init_repo(&project);
    std::fs::write(source.join("file.txt"), "before\n").unwrap();
    git(&project, ["add", "--", "file.txt"]).unwrap();
    git(
        &project,
        [
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@invalid",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "-qm",
            "fixture",
        ],
    )
    .unwrap();
    std::fs::write(source.join("file.txt"), "dirty\n").unwrap();

    let service = Arc::new(GitService::new(
        project.clone(),
        store::Store::new(root.join("private/development/test")),
    ));
    (_cleanup, source, project, service)
}

#[test]
fn worktree_clean_create_remove_restore_keeps_source_and_is_idempotent() {
    let (_cleanup, source, project, service) = managed_fixture();
    let create = confirmed(
        &service,
        "create",
        json!({"action":"create","name":"feature"}),
    );
    let output = request(&service, "apply", create.clone()).unwrap();
    assert_eq!(request(&service, "apply", create).unwrap(), output);
    let target = PathBuf::from(output["path"].as_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(target.join("file.txt")).unwrap(),
        "before\n"
    );

    assert_eq!(
        std::fs::read_to_string(source.join("file.txt")).unwrap(),
        "dirty\n"
    );

    let remove_intent = json!({"action":"remove","path":target});
    let remove = confirmed(&service, "remove", remove_intent.clone());
    std::fs::write(target.join("scratch"), "do not remove\n").unwrap();
    assert_eq!(
        request(&service, "apply", remove.clone()).unwrap_err(),
        "worktree_dirty"
    );
    std::fs::remove_file(target.join("scratch")).unwrap();
    request(&service, "apply", remove).unwrap();
    assert!(!target.exists());
    assert!(
        git(
            &project,
            ["show-ref", "--verify", "refs/heads/clat/feature"]
        )
        .is_ok()
    );
    let rows = request(&service, "list", json!({})).unwrap();
    assert!(
        rows["trees"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["path"] == output["path"] && r["removed"] == true)
    );

    let restore = confirmed(
        &service,
        "restore",
        json!({"action":"restore","path":target}),
    );
    request(&service, "apply", restore).unwrap();
    assert_eq!(
        std::fs::read_to_string(target.join("file.txt")).unwrap(),
        "before\n"
    );
    let remove_again = confirmed(&service, "remove-again", remove_intent);
    request(&service, "apply", remove_again).unwrap();
    let earlier = output["head"].as_str().unwrap();
    git(&project, ["add", "--", "file.txt"]).unwrap();
    git(
        &project,
        [
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@invalid",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "-qm",
            "new head",
        ],
    )
    .unwrap();
    let latest = git_text(&project, &["rev-parse", "HEAD"]).unwrap();
    git(&project, ["branch", "-f", "clat/feature", &latest]).unwrap();
    assert_eq!(
        request(
            &service,
            "preview",
            json!({"action":"restore","path":target})
        )
        .unwrap_err(),
        format!("worktree_restore_changed:{earlier}:{latest}")
    );
    // An explicitly saved HEAD survives the original branch being removed.
    git(&project, ["branch", "-D", "clat/feature"]).unwrap();
    let historical = confirmed(
        &service,
        "historical",
        json!({"action":"restore","path":target,"branch":"recovered","at_removed_head":true}),
    );
    let restored = request(&service, "apply", historical.clone()).unwrap();
    assert_eq!(restored["head"], earlier);
    assert_eq!(restored["branch"], "recovered");
    assert_eq!(request(&service, "apply", historical).unwrap(), restored);
}

struct TestRoot(PathBuf);
impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn worktree_carry_keeps_staged_unstaged_and_untracked_files_separate() {
    let root = std::env::temp_dir().join(format!("clat-worktree-{}", uuid::Uuid::new_v4()));
    let _cleanup = TestRoot(root.clone());
    let source = root.join("source");
    std::fs::create_dir_all(&source).unwrap();
    let project = Project::new(&source);
    init_repo(&project);
    std::fs::write(source.join(".gitignore"), "/private.local\n").unwrap();
    std::fs::write(source.join("file.txt"), "base\n").unwrap();
    std::fs::write(source.join("delete.txt"), "remove\n").unwrap();
    std::fs::write(source.join("data.bin"), [0, 1, 2, 255]).unwrap();
    git(
        &project,
        [
            "add",
            "--",
            ".gitignore",
            "file.txt",
            "delete.txt",
            "data.bin",
        ],
    )
    .unwrap();
    git(
        &project,
        [
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@invalid",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "-qm",
            "fixture",
        ],
    )
    .unwrap();

    std::fs::write(source.join("file.txt"), "staged\n").unwrap();
    std::fs::write(source.join("data.bin"), [0, 255, 4, 0, 191]).unwrap();
    git(&project, ["add", "--", "file.txt", "data.bin"]).unwrap();
    std::fs::write(source.join("file.txt"), "working\n").unwrap();
    std::fs::remove_file(source.join("delete.txt")).unwrap();
    std::fs::write(source.join("new file.txt"), "new\n").unwrap();
    std::fs::write(source.join("private.local"), "ignored\n").unwrap();
    let index = git(&project, ["ls-files", "--stage", "-z"]).unwrap();
    let service = Arc::new(GitService::new(
        project.clone(),
        store::Store::new(root.join("private/development/test")),
    ));
    let outside = root.canonicalize().unwrap().join("外部 工作树");
    let intent = json!({"action":"create","name":"carry","carry":true,"path":outside});
    let stale = confirmed(&service, "stale", intent.clone());
    std::fs::write(source.join("new file.txt"), "latest\n").unwrap();
    assert_eq!(
        request(&service, "apply", stale).unwrap_err(),
        "git_changed"
    );
    let request_value = confirmed(&service, "create", intent);
    let output = request(&service, "apply", request_value).unwrap();
    let target = PathBuf::from(output["path"].as_str().unwrap());
    assert_eq!(outside, target);
    let read = |name| std::fs::read_to_string(target.join(name)).unwrap();
    assert_eq!(read("file.txt"), "working\n");
    assert_eq!(read("new file.txt"), "latest\n");
    assert!(!target.join("private.local").exists());
    assert!(!target.join("delete.txt").exists());
    assert_eq!(
        std::fs::read(target.join("data.bin")).unwrap(),
        [0, 255, 4, 0, 191]
    );
    assert_eq!(
        git(&Project::new(target), ["ls-files", "--stage", "-z"]).unwrap(),
        index
    );
    assert_eq!(git(&project, ["ls-files", "--stage", "-z"]).unwrap(), index);
    assert_eq!(
        std::fs::read_to_string(source.join("file.txt")).unwrap(),
        "working\n"
    );
}

fn managed_intent(id: &str, carry: bool) -> Value {
    json!({"action":"managed","operationId":id,"clientMessageId":format!("send-{id}"),"carry":carry})
}

#[test]
fn mc_managed_detached_reopen_isolation_and_replaced_directory() {
    let (_cleanup, source, project, service) = managed_fixture();
    let id = uuid::Uuid::new_v4().to_string();
    let args = confirmed(&service, &id, managed_intent(&id, false));
    let first = request(&service, "apply", args.clone()).unwrap();
    let path = PathBuf::from(first["path"].as_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(path.join("file.txt")).unwrap(),
        "before\n"
    );
    assert!(git(&Project::new(&path), ["symbolic-ref", "-q", "HEAD"]).is_err());
    let reopened = Arc::new(GitService::new(project.clone(), service.store.clone()));
    let private = service.store.root_ancestor();
    let guard = private
        .join("worktree-targets")
        .join(digest(path.as_os_str().as_encoded_bytes()))
        .join("managed-target-v1.json");
    assert!(check_managed_target(&private, &path).unwrap());
    // Simulate a pre-upgrade book without the per-target file.
    std::fs::remove_file(&guard).unwrap();
    assert_eq!(request(&reopened, "apply", args.clone()).unwrap(), first);
    assert!(check_managed_target(&private, &path).unwrap());
    let link = path.join(".git");
    std::fs::rename(&link, path.join("old-link")).unwrap();
    std::fs::copy(path.join("old-link"), &link).unwrap();
    #[cfg(unix)]
    {
        assert!(check_managed_target(&private, &path).is_err());
        let review = json!({"operationId":id,"path":path,"action":"inspect"});
        assert!(request(&reopened, "review", review).is_err());
    }
    std::fs::remove_file(&link).unwrap();
    std::fs::rename(path.join("old-link"), &link).unwrap();
    std::fs::write(source.join(".gitignore"), "secret.key\n").unwrap();
    std::fs::write(source.join("secret.key"), "sensitive").unwrap();
    let other = uuid::Uuid::new_v4().to_string();
    let second = request(
        &service,
        "apply",
        confirmed(&service, &other, managed_intent(&other, true)),
    )
    .unwrap();
    assert!(
        !Path::new(second["path"].as_str().unwrap())
            .join("secret.key")
            .exists()
    );
    assert_eq!(second["head"], first["head"]);
    assert_ne!(second["path"], first["path"]);
    assert_ne!(second["child"], first["child"]);
    let sibling = Path::new(second["path"].as_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(sibling.join("file.txt")).unwrap(),
        "dirty\n"
    );
    std::fs::write(path.join("file.txt"), "first only").unwrap();
    assert_eq!(
        std::fs::read_to_string(source.join("file.txt")).unwrap(),
        "dirty\n"
    );
    assert!(request(&service, "preview", json!({"action":"remove","path":path})).is_err());
    let moved = path.with_extension("old");
    std::fs::rename(&path, &moved).unwrap();
    std::fs::create_dir(&path).unwrap();
    std::fs::copy(moved.join(".git"), path.join(".git")).unwrap();
    assert!(request(&service, "apply", args).is_err());
}

#[test]
fn mc_managed_preview_invalidates_on_dirty_change_without_creation() {
    let (_cleanup, source, _, service) = managed_fixture();
    let id = uuid::Uuid::new_v4().to_string();
    let intent = managed_intent(&id, false);
    let preview = request(&service, "preview", intent.clone()).unwrap();
    let target = Path::new(preview["path"].as_str().unwrap());
    assert!(!target.exists());
    std::fs::write(source.join("file.txt"), "drift").unwrap();
    let args = json!({"operationId":id,"intent":intent,"confirmation":preview["confirmation"]});
    assert_eq!(request(&service, "apply", args).unwrap_err(), "git_changed");
    assert!(!target.exists());
}

fn managed_start(service: &Arc<GitService>, carry: bool) -> (PathBuf, Value) {
    let id = uuid::Uuid::new_v4().to_string();
    let task = request(
        service,
        "apply",
        confirmed(service, &id, managed_intent(&id, carry)),
    )
    .unwrap();
    (
        PathBuf::from(task["path"].as_str().unwrap()),
        json!({"operationId":id,"path":task["path"]}),
    )
}

fn managed_confirm(service: &Arc<GitService>, mut body: Value, action: &str) -> Value {
    body["action"] = json!(action);
    let review = request(service, "review", body.clone()).unwrap();
    body["confirmation"] = review["confirmation"].clone();
    body["confirmed"] = json!(true);
    body["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    body
}

#[test]
fn mc_managed_review_respects_carried_baseline_local_drift_and_no_replace() {
    let (_cleanup, source, project, service) = managed_fixture();
    let (path, mut body) = managed_start(&service, true);
    std::fs::write(path.join("new.txt"), "result").unwrap();
    body["action"] = json!("inspect");
    let view = request(&service, "review", body.clone()).unwrap();
    assert_eq!(view["files"], json!(["new.txt"]));
    assert_eq!(view["content"], "result");
    let index = git(&project, ["ls-files", "--stage", "-z"]).unwrap();
    let target = Project::new(&path);
    git(&target, ["add", "--", "file.txt"]).unwrap();
    let staged = request(&service, "review", body.clone()).unwrap();
    assert_eq!(staged["canReturn"], false);
    assert!(staged["files"].is_null());
    git(&target, ["reset", "-q", "HEAD", "--", "file.txt"]).unwrap();
    let first = managed_confirm(&service, body.clone(), "return");
    std::fs::write(source.join("new.txt"), "external").unwrap();
    assert!(request(&service, "finish", first).is_err());
    assert_eq!(std::fs::read(source.join("new.txt")).unwrap(), b"external");
    std::fs::remove_file(source.join("new.txt")).unwrap();
    let next = managed_confirm(&service, body.clone(), "return");
    std::fs::write(path.join("new.txt"), "edited").unwrap();
    assert!(request(&service, "finish", next).is_err());
    assert!(!source.join("new.txt").exists());
    let last = managed_confirm(&service, body, "return");
    let receipt = request(&service, "finish", last.clone()).unwrap();
    assert_eq!(std::fs::read(source.join("new.txt")).unwrap(), b"edited");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(source.join("new.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            std::fs::metadata(source.join("file.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        );
    }
    std::fs::write(source.join("new.txt"), "user").unwrap();
    assert_eq!(request(&service, "finish", last).unwrap(), receipt);
    assert_eq!(std::fs::read(source.join("new.txt")).unwrap(), b"user");
    assert_eq!(git(&project, ["ls-files", "--stage", "-z"]).unwrap(), index);
}

#[test]
fn mc_managed_ignored_index_and_protected_branch_block_unsafe_results() {
    let (_cleanup, source, project, service) = managed_fixture();
    let (path, mut body) = managed_start(&service, false);
    std::fs::write(source.join(".gitignore"), "secret.txt\n").unwrap();
    std::fs::write(path.join("secret.txt"), "local").unwrap();
    body["action"] = json!("return");
    assert!(request(&service, "review", body.clone()).is_err());
    std::fs::remove_file(path.join("secret.txt")).unwrap();
    std::fs::create_dir_all(source.join(".git/info")).unwrap();
    std::fs::write(source.join(".git/info/exclude"), "ignored.txt\n").unwrap();
    std::fs::write(path.join("ignored.txt"), "keep").unwrap();
    body["action"] = json!("cleanup");
    assert!(request(&service, "review", body.clone()).is_err());
    std::fs::remove_file(path.join("ignored.txt")).unwrap();
    body["branch"] = json!("preserve");
    let create = managed_confirm(&service, body.clone(), "branch");
    request(&service, "finish", create).unwrap();
    assert_eq!(
        git_text(&project, &["rev-parse", "preserve"]).unwrap(),
        git_text(&project, &["rev-parse", "HEAD"]).unwrap()
    );
    assert!(request(&service, "review", body).is_err());
    assert!(path.exists());
}

#[test]
fn mc_managed_cleanup_rechecks_contents_and_replays_receipt() {
    let (_cleanup, _, _, service) = managed_fixture();
    let (path, body) = managed_start(&service, false);
    let finish = managed_confirm(&service, body, "cleanup");
    std::fs::write(path.join("mine"), "live").unwrap();
    assert!(request(&service, "finish", finish.clone()).is_err());
    std::fs::remove_file(path.join("mine")).unwrap();
    let admin = PathBuf::from(
        git_text(&Project::new(&path), &["rev-parse", "--absolute-git-dir"]).unwrap(),
    );
    std::fs::write(admin.join("index.lock"), "locked").unwrap();
    assert!(request(&service, "finish", finish.clone()).is_err());
    assert!(path.is_dir());
    std::fs::remove_file(admin.join("index.lock")).unwrap();
    let applied = request(&service, "finish", finish.clone()).unwrap();
    assert!(!path.exists());
    assert_eq!(request(&service, "finish", finish).unwrap(), applied);
}

#[test]
fn mc_managed_subdirectory_keeps_relative_scope_and_rejects_external_addition() {
    let (_cleanup, source, _, service) = managed_fixture();
    std::fs::create_dir(source.join("nested")).unwrap();
    std::fs::write(source.join("nested/input"), "initial").unwrap();
    let nested = Arc::new(GitService::new(
        Project::new(source.join("nested")),
        service.store.clone(),
    ));
    let id = uuid::Uuid::new_v4().to_string();
    assert!(request(&nested, "preview", managed_intent(&id, false)).is_err());
    let (path, mut body) = managed_start(&nested, true);
    let lookup = json!({"operationId":body["operationId"],"managed":true});
    let record = request(&nested, "operation", lookup.clone()).unwrap();
    assert_eq!(record["result"]["cwd"], json!(path.join("nested")));
    assert!(request(&service, "operation", lookup).is_err());
    std::fs::write(path.join("outside"), "other").unwrap();
    body["action"] = json!("return");
    assert!(request(&nested, "review", body).is_err());
    assert!(!source.join("outside").exists());
}

#[test]
fn mc_managed_prepublication_failures_retry_and_ambiguous_publish_blocks() {
    let (_cleanup, source, _, service) = managed_fixture();
    let (path, body) = managed_start(&service, false);
    std::fs::write(path.join("result"), "bytes").unwrap();
    let finish = managed_confirm(&service, body, "return");
    for stage in ["revalidate", "before_link", "after_link"] {
        managed::FAULT.with(|f| f.set(stage));
        let outcome = request(&service, "finish", finish.clone());
        managed::FAULT.with(|f| f.set(""));
        assert_eq!(outcome.unwrap_err(), "git_changed");
        assert_eq!(source.join("result").exists(), stage == "after_link");
    }
    assert_eq!(
        request(&service, "finish", finish.clone()).unwrap_err(),
        "operation_unknown"
    );
    // 半程不确定态下，变更类预览须提前阻断，仅保留只读 inspect。
    for action in ["return", "branch", "cleanup"] {
        let mut review = finish.clone();
        review["action"] = json!(action);
        if action == "branch" {
            review["branch"] = json!("after-ambiguous");
        }
        assert_eq!(
            request(&service, "review", review).unwrap_err(),
            "operation_unknown"
        );
    }
    let mut inspect = finish;
    inspect["action"] = json!("inspect");
    let view = request(&service, "review", inspect).unwrap();
    assert_eq!(view["uncertain"], json!(true));
    assert_eq!(view["canReturn"], json!(false));
    assert_eq!(view["canClean"], json!(false));
}

#[test]
fn mc_managed_deleted_subdirectory_cannot_be_carried() {
    let (_cleanup, source, project, service) = managed_fixture();
    let dir = source.join("empty");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("last"), "file").unwrap();
    git(&project, ["add", "--", "empty/last"]).unwrap();
    git(
        &project,
        [
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@invalid",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "-qm",
            "nested",
        ],
    )
    .unwrap();
    std::fs::remove_file(dir.join("last")).unwrap();
    let nested = Arc::new(GitService::new(Project::new(&dir), service.store.clone()));
    let id = uuid::Uuid::new_v4().to_string();
    assert!(request(&nested, "preview", managed_intent(&id, true)).is_err());
    std::fs::write(dir.join("different"), "kept").unwrap();
    assert!(request(&nested, "preview", managed_intent(&id, true)).is_ok());
}

#[test]
fn mc_managed_return_rejects_binary_alias_executable_and_symlink() {
    let (_cleanup, source, _, service) = managed_fixture();
    let (path, mut args) = managed_start(&service, false);
    args["action"] = json!("return");
    let review = || request(&service, "review", args.clone());
    let file = path.join("result.txt");
    std::fs::write(&file, b"a\0b").unwrap();
    assert!(review().is_err());
    std::fs::write(&file, "text").unwrap();
    std::fs::write(source.join("RESULT.txt"), "external").unwrap();
    assert!(review().is_err());
    std::fs::remove_file(source.join("RESULT.txt")).unwrap();
    assert!(review().is_ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(review().is_err());
        std::fs::remove_file(&file).unwrap();
        symlink("file.txt", &file).unwrap();
        assert!(review().is_err());
    }
}

#[test]
fn mc_auto_policy_reopen_ownership_and_cleanup_revocation() {
    let (_cleanup, source, project, service) = managed_fixture();
    let first = json!({"operationId":uuid::Uuid::new_v4().to_string(),"clientMessageId":"first"});
    let policy = json!({"enabled":true,"cleanup":true,"keep":1});
    assert!(request(&service, "auto.create", first.clone()).is_err());
    assert_eq!(
        request(&service, "auto.policy", json!({})).unwrap()["enabled"],
        false
    );
    assert!(
        request(
            &service,
            "auto.set",
            json!({"enabled":true,"cleanup":true,"keep":-1})
        )
        .is_err()
    );
    request(&service, "auto.set", policy.clone()).unwrap();
    let service = Arc::new(GitService::new(
        project,
        store::Store::new(source.parent().unwrap().join("private/development/test")),
    ));
    assert_eq!(request(&service, "auto.policy", json!({})).unwrap(), policy);
    let task = request(&service, "auto.create", first.clone()).unwrap();
    request(
        &service,
        "auto.set",
        json!({"enabled":true,"cleanup":true,"keep":0}),
    )
    .unwrap();
    assert_eq!(
        request(&service, "auto.candidates", json!({})).unwrap()[0]["cwd"],
        task["cwd"]
    );
    request(&service, "auto.set", policy.clone()).unwrap();
    assert_eq!(task["fresh"], true);
    let replay = request(&service, "auto.create", first.clone()).unwrap();
    assert_eq!(replay["fresh"], false);
    assert_eq!(replay["cwd"], task["cwd"]);
    let path = Path::new(task["cwd"].as_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(path.join("file.txt")).unwrap(),
        "before\n"
    );
    let id = uuid::Uuid::new_v4().to_string();
    let manual = confirmed(
        &service,
        &id,
        json!({"action":"managed","operationId":id,"clientMessageId":"manual"}),
    );
    request(&service, "apply", manual).unwrap();
    assert!(
        request(
            &service,
            "auto.create",
            json!({"operationId":id,"clientMessageId":"manual"})
        )
        .is_err()
    );
    assert_eq!(
        request(&service, "auto.candidates", json!({})).unwrap(),
        json!([])
    );
    request(
        &service,
        "auto.create",
        json!({"operationId":uuid::Uuid::new_v4().to_string(),"clientMessageId":"second"}),
    )
    .unwrap();
    let candidates = request(&service, "auto.candidates", json!({})).unwrap();
    assert_eq!(candidates.as_array().unwrap().len(), 1);
    assert_eq!(candidates[0]["cwd"], task["cwd"]);
    let mut args = json!({"action":"cleanup","operationId":first["operationId"],"path":task["path"],"confirmed":true,"requestId":uuid::Uuid::new_v4().to_string()});
    args["confirmation"] =
        request(&service, "review", args.clone()).unwrap()["confirmation"].clone();
    request(
        &service,
        "auto.set",
        json!({"enabled":true,"cleanup":false,"keep":1}),
    )
    .unwrap();
    assert!(request(&service, "auto.remove", args.clone()).is_err());
    request(&service, "auto.set", policy).unwrap();
    std::fs::write(path.join("keep.txt"), "safe").unwrap();
    assert!(request(&service, "auto.remove", args.clone()).is_err());
    std::fs::remove_file(path.join("keep.txt")).unwrap();
    let copy = Project::new(path);
    git(&copy, ["update-index", "--assume-unchanged", "file.txt"]).unwrap();
    std::fs::write(path.join("file.txt"), "hidden edit").unwrap();
    assert!(request(&service, "auto.remove", args.clone()).is_err());
    assert_eq!(
        std::fs::read_to_string(path.join("file.txt")).unwrap(),
        "hidden edit"
    );
    git(&copy, ["update-index", "--no-assume-unchanged", "file.txt"]).unwrap();
    std::fs::write(path.join("file.txt"), "before\n").unwrap();
    request(&service, "auto.remove", args).unwrap();
    assert!(!path.exists());
    assert!(request(&service, "auto.create", first).is_err());
}
