use super::*;
fn fixture() -> (std::path::PathBuf, FileBrowser) {
    let root = std::env::temp_dir().join(format!("clat-browser-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir(root.join("private-db")).unwrap();
    (
        root.clone(),
        FileBrowser {
            private_storage: root.join("private-db"),
            project: Project::new(root),
        },
    )
}
#[test]
fn search_reports_nested_paths_with_slashes() {
    let (root, browser) = fixture();
    std::fs::create_dir_all(root.join("src").join("tui")).unwrap();
    std::fs::write(
        root.join("src").join("tui").join("markdown.rs"),
        "// markdown",
    )
    .unwrap();
    let value = browser.search("stmd").unwrap();
    let paths = value["paths"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item.as_str())
        .collect::<Vec<_>>();
    assert!(
        paths.contains(&"src/tui/markdown.rs"),
        "project search must keep slash paths, got {paths:?}"
    );
    assert!(paths.iter().all(|path| !path.contains('\\')));
    assert_eq!(
        slash_relative(&std::path::Path::new("src").join("tui").join("markdown.rs")),
        "src/tui/markdown.rs"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn reference_is_a_verified_fixed_snapshot_and_deleted_or_changed_files_fail() {
    let (root, browser) = fixture();
    std::fs::write(root.join("a.rs"), "one\ntwo\nthree").unwrap();
    let p = browser.preview("a.rs", 2, 3).unwrap();
    assert_eq!(p["content"], "two\nthree");
    assert!(p["modified_at_ms"].as_u64().unwrap() <= p["read_at_ms"].as_u64().unwrap());
    let quote = browser
        .reference("a.rs", 2, 3, p["version"].as_str().unwrap())
        .unwrap();
    assert!(
        quote["reference"]
            .as_str()
            .unwrap()
            .contains("> two\n> three")
    );
    std::fs::write(root.join("a.rs"), "changed").unwrap();
    assert!(
        browser
            .reference("a.rs", 2, 3, p["version"].as_str().unwrap())
            .is_err()
    );
    assert_eq!(quote["content"], "two\nthree");
    std::fs::remove_file(root.join("a.rs")).unwrap();
    assert!(browser.preview("a.rs", 1, 1).is_err());
    crate::test_support::cleanup_tree(&root);
}
#[test]
fn paths_sensitive_files_binary_and_giant_lines_are_bounded() {
    let (root, browser) = fixture();
    for path in [
        "../outside",
        "/etc/passwd",
        ".env.local",
        "a/.git/config",
        "credentials.json",
        "x\\y",
    ] {
        assert!(browser.preview(path, 1, 1).is_err(), "{path}");
    }
    std::fs::write(root.join(".env"), "secret").unwrap();
    std::fs::write(root.join("huge"), "x".repeat(READ_CAP * 2)).unwrap();
    std::fs::write(root.join("binary"), [0, 1]).unwrap();
    assert!(browser.preview("binary", 1, 1).is_err());
    let p = browser.preview("huge", 1, 1).unwrap();
    assert_eq!(p["truncated"], true);
    assert!(p["content"].as_str().unwrap().len() <= READ_CAP);
    assert!(
        browser
            .reference("huge", 1, 1, p["version"].as_str().unwrap())
            .unwrap_err()
            .contains("32 KiB")
    );
    assert!(
        !browser.search("").unwrap()["paths"]
            .as_array()
            .unwrap()
            .contains(&json!(".env"))
    );
    assert!(browser.preview("huge", 1, 201).is_err());
    crate::test_support::cleanup_tree(&root);
}
#[cfg(unix)]
#[test]
fn file_symlink_and_cross_project_directory_symlink_are_rejected() {
    let (root, browser) = fixture();
    let outside = root.with_extension("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("secret"), "outside").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret"), root.join("secret")).unwrap();
    assert!(browser.preview("secret", 1, 1).is_err());
    assert!(browser.preview("link/secret", 1, 1).is_err());
    assert_eq!(
        browser
            .resolve(&["secret".into(), "link/secret".into()])
            .unwrap()["paths"],
        json!([])
    );
    assert!(
        browser.search("secret").unwrap()["paths"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    crate::test_support::cleanup_tree(&root);
    crate::test_support::cleanup_tree(&outside);
}

#[test]
fn navigation_directory_listing_is_bounded_and_keeps_private_and_path_fences() {
    let (root, browser) = fixture();
    std::fs::create_dir(root.join("source")).unwrap();
    std::fs::write(root.join("source/file.rs"), "actual source").unwrap();
    std::fs::write(root.join(".env"), "secret").unwrap();
    let listing = browser.list("").unwrap();
    assert!(
        listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["path"] == "source" && e["directory"] == true)
    );
    assert!(
        !listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == ".env" || e["name"] == "private-db")
    );
    assert_eq!(
        browser.list("source").unwrap()["entries"][0]["path"],
        "source/file.rs"
    );
    assert!(browser.list("../").is_err());
    assert!(browser.list("private-db").is_err());
    std::fs::write(root.join("private-db/data.txt"), "private").unwrap();
    assert_eq!(
        browser
            .resolve(&[
                "source".into(),
                "source/file.rs".into(),
                "private-db/data.txt".into()
            ])
            .unwrap()["paths"],
        json!(["source/file.rs"])
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("source"), root.join("linked-source")).unwrap();
        assert!(browser.list("linked-source").is_err());
    }
    crate::test_support::cleanup_tree(&root);
}

#[test]
fn search_supports_fuzzy_subsequence_while_ranking_exact_substrings_first() {
    let (root, browser) = fixture();
    std::fs::create_dir_all(root.join("src/tui")).unwrap();
    std::fs::write(root.join("src/tui/markdown.rs"), "// md").unwrap();
    std::fs::write(root.join("src/tui/model_data.rs"), "// data").unwrap();
    std::fs::write(root.join("src/tui/.env.local"), "SECRET=1").unwrap();

    // 模糊子序列 "stmd" 命中 src/tui/markdown.rs，且不泄出敏感文件 .env.local。
    let fuzzy = browser.search("stmd").unwrap();
    let fuzzy_paths: Vec<&str> = fuzzy["paths"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        fuzzy_paths.contains(&"src/tui/markdown.rs"),
        "fuzzy subsequence must match src/tui/markdown.rs: {fuzzy_paths:?}"
    );
    assert!(!fuzzy_paths.iter().any(|p| p.contains(".env")));

    // 精确子串 "mark" 排名必在首位。
    let exact = browser.search("mark").unwrap();
    assert_eq!(exact["paths"][0], "src/tui/markdown.rs");

    // 长查询下完整子串命中必须始终高于模糊子序列（防止累积加分反超）。
    std::fs::write(root.join("abcdefghijklmnopqrstuv.rs"), "// exact").unwrap();
    std::fs::write(root.join("abcdefghijklmnopqrstu-v.rs"), "// fuzzy").unwrap();
    let long = browser.search("abcdefghijklmnopqrstuv").unwrap();
    let long_paths: Vec<&str> = long["paths"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(
        long_paths.first().copied(),
        Some("abcdefghijklmnopqrstuv.rs"),
        "exact substring must outrank fuzzy match even on long queries: {long_paths:?}"
    );
    crate::test_support::cleanup_tree(&root);
}
