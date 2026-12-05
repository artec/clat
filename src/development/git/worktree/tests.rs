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

#[test]
fn worktree_clean_create_remove_restore_keeps_source_and_is_idempotent() {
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
