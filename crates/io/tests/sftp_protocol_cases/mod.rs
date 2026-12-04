use super::*;

fn frame(out: &mut Vec<u8>, body: &[u8]) {
    string(out, body);
}

fn scripted(replies: &[(u8, &[u8])], extension: Option<&str>) -> Client {
    let mut server = Vec::new();
    let mut version = vec![2, 0, 0, 0, 3];
    if let Some(extension) = extension {
        string(&mut version, extension.as_bytes());
        string(&mut version, b"1");
    }
    frame(&mut server, &version);
    for (index, (kind, body)) in replies.iter().enumerate() {
        let mut packet = vec![*kind];
        put(&mut packet, (index + 1) as u32);
        packet.extend_from_slice(body);
        frame(&mut server, &packet);
    }
    Client::negotiate(Box::new(io::sink()), Box::new(Cursor::new(server))).unwrap()
}

type Cursor = std::io::Cursor<Vec<u8>>;

#[test]
fn rejects_incomplete_and_incompatible_negotiation() {
    for bytes in [
        vec![0, 0, 0, 0],
        vec![0, 0, 0, 5, 2, 0],
        vec![0, 0, 0, 5, 2, 0, 0, 0, 4],
        vec![0, 0, 0, 6, 2, 0, 0, 0, 3, 0],
    ] {
        assert!(Client::negotiate(Box::new(io::sink()), Box::new(Cursor::new(bytes))).is_err());
    }
}

#[test]
fn maps_sftp_statuses_and_checks_reply_type() {
    for (code, expected) in [
        (2_u32, io::ErrorKind::NotFound),
        (3, io::ErrorKind::PermissionDenied),
        (8, io::ErrorKind::Unsupported),
        (4, io::ErrorKind::Other),
    ] {
        let mut client = scripted(&[(101, &code.to_be_bytes())], None);
        assert_eq!(client.lstat("/notes").unwrap_err().kind(), expected);
    }
    let mut client = scripted(&[(102, &[])], None);
    assert_eq!(
        client.lstat("/notes").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    let mut client = scripted(&[(105, &[])], None);
    assert_eq!(
        client.close(b"handle").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn saving_without_atomic_replacement_never_sends_a_file_request() {
    let mut client = scripted(&[], None);
    let error = client
        .save(
            &Location::parse("test-host/notes").unwrap(),
            b"edited text",
            Version {
                hash: [0; 32],
                attrs: Attrs::default(),
            },
        )
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(client.next_id, 0);
}

#[test]
fn attributes_accept_optional_extensions_but_not_unknown_flags() {
    let mut attrs = Vec::new();
    put(&mut attrs, 0x80000000 | 4);
    put(&mut attrs, FILE | 0o644);
    put(&mut attrs, 1);
    string(&mut attrs, b"comment");
    string(&mut attrs, b"notes");
    let result = Attrs::parse(&mut Reader(&attrs)).unwrap();
    assert_eq!(result.kind(), Some(FILE));
    assert!(result.size.is_none());
    assert_eq!(
        Attrs::parse(&mut Reader(&16_u32.to_be_bytes()))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn rejects_a_directory_page_without_entries() {
    // An empty directory still terminates with EOF; an empty NAME page cannot make progress.
    let mut handle = Vec::new();
    string(&mut handle, b"dir");
    let mut client = scripted(&[(102, &handle), (104, &[0; 4]), (101, &[0; 4])], None);
    let error = client.directory("/empty").unwrap_err();
    assert!(error.to_string().contains("listing is empty"));
    assert_eq!(client.next_id, 3, "the directory handle was closed");
}

#[test]
fn oversized_handles_are_not_used() {
    let mut handle = Vec::new();
    string(&mut handle, &[b'h'; 257]);
    let mut client = scripted(&[(102, &handle)], None);
    assert_eq!(
        client.handle(11, &path_args("/notes")).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn reply_is_associated_with_its_request() {
    let mut server = Vec::new();
    frame(&mut server, &[2, 0, 0, 0, 3]);
    // The first request uses ID 1, but this response is for ID 2.
    frame(&mut server, &[105, 0, 0, 0, 2]);
    let mut client =
        Client::negotiate(Box::new(io::sink()), Box::new(Cursor::new(server))).unwrap();
    assert_eq!(
        client.lstat("/notes").unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn reading_stops_if_the_opened_file_is_not_the_file_that_was_checked() {
    fn attrs(size: u64) -> Vec<u8> {
        let mut bytes = vec![];
        put(&mut bytes, 1 | 4);
        bytes.extend_from_slice(&size.to_be_bytes());
        put(&mut bytes, FILE | 0o644);
        bytes
    }
    let mut handle = Vec::new();
    string(&mut handle, b"file");
    let before = attrs(4);
    let after = attrs(5);
    let mut client = scripted(
        &[
            (105, &before),
            (102, &handle),
            (105, &after),
            (101, &[0; 4]),
        ],
        None,
    );
    let error = client
        .open(&Location::parse("test-host/notes").unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("changed"));
    assert_eq!(
        client.next_id, 4,
        "the inconsistent file was closed without reading"
    );
}

#[test]
fn returning_eof_before_the_reported_length_is_a_conflict() {
    let mut attrs = Vec::new();
    put(&mut attrs, 1 | 4);
    attrs.extend_from_slice(&4_u64.to_be_bytes());
    put(&mut attrs, FILE | 0o644);
    let mut handle = Vec::new();
    string(&mut handle, b"file");
    let mut client = scripted(
        &[
            (105, &attrs),
            (102, &handle),
            (105, &attrs),
            (101, &EOF.to_be_bytes()),
            (105, &attrs),
            (105, &attrs),
            (101, &[0; 4]),
        ],
        None,
    );
    let error = client
        .open(&Location::parse("test-host/notes").unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("changed"));
    assert_eq!(client.next_id, 7);
}
