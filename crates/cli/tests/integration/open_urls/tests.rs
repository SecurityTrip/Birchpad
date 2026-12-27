use birchpad_cli::CommandLine;
use url::Url;

#[test]
fn file_urls_open_absolute_paths_in_order_without_cli_interpretation() {
    let dir = tempfile::tempdir().unwrap();
    let files = [
        dir.path().join("первый файл #%.txt"),
        dir.path().join("-ro.txt"),
        dir.path().join("literal%20.txt"),
    ];
    let urls = files.map(|path| Url::from_file_path(path).unwrap().to_string());
    let request = CommandLine::from_file_urls(&urls).unwrap();
    assert_eq!(
        request,
        CommandLine {
            files: vec![
                dir.path().join("первый файл #%.txt"),
                dir.path().join("-ro.txt"),
                dir.path().join("literal%20.txt"),
            ],
            ..CommandLine::default()
        }
    );
}

#[test]
fn invalid_and_nonlocal_urls_do_not_open_or_activate_anything() {
    let invalid = [
        "",
        "not a URL",
        "file:relative.txt",
        "https://example.org/doc.txt",
        "file://remote.example/doc.txt",
        "file:///doc%00.txt",
        "file:///doc.txt?query",
        "file:///doc.txt#fragment",
    ];
    assert!(CommandLine::from_file_urls(&[]).is_none());
    for url in invalid {
        assert!(
            CommandLine::from_file_urls(&[url.to_owned()]).is_none(),
            "{url}"
        );
    }
}

#[test]
fn a_mixed_batch_keeps_local_files_and_ignores_other_schemes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("local.txt");
    let local = Url::from_file_path(&file).unwrap().to_string();
    let localhost = local.replacen("file:///", "file://localhost/", 1);
    let urls = [
        "https://example.org".to_owned(),
        localhost,
        "garbage".to_owned(),
        local,
    ];
    assert_eq!(
        CommandLine::from_file_urls(&urls).unwrap().files,
        [file.clone(), file]
    );
}
