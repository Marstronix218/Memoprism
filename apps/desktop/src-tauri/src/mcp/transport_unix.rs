use super::{hub::ConsentHub, wire::*};
use std::os::unix::{
    fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    io::AsRawFd,
    net::{UnixListener, UnixStream},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};
pub fn start(app_data: &Path, hub: Arc<ConsentHub>) -> io::Result<PathBuf> {
    fs::create_dir_all(app_data)?;
    let regular = app_data.join("mcp.sock");
    let path = if regular.as_os_str().len() > 100 {
        let dir = std::env::temp_dir().join(format!("memoprism-{}", unsafe { libc::getuid() }));
        fs::create_dir_all(&dir)?;
        let metadata = fs::symlink_metadata(&dir)?;
        if !metadata.is_dir() || metadata.uid() != unsafe { libc::getuid() } {
            return Err(io::Error::other("Unsafe socket directory"));
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let path = dir.join("mcp.sock");
        use std::io::Write;
        let mut pointer = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(app_data.join("mcp-socket-path"))?;
        pointer.set_permissions(fs::Permissions::from_mode(0o600))?;
        pointer.write_all(path.as_os_str().as_encoded_bytes())?;
        path
    } else {
        let _ = fs::remove_file(app_data.join("mcp-socket-path"));
        regular
    };
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        if !metadata.file_type().is_socket() || metadata.uid() != unsafe { libc::getuid() } {
            return Err(io::Error::other("Unsafe existing MCP socket path"));
        }
        if UnixStream::connect(&path).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "Memoprism MCP is already running",
            ));
        }
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let active = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let hub = hub.clone();
            let active = active.clone();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let mut uid = 0;
            let mut gid = 0;
            if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0
                || uid != unsafe { libc::getuid() }
            {
                continue;
            }
            if active.fetch_add(1, Ordering::SeqCst) >= 16 {
                active.fetch_sub(1, Ordering::SeqCst);
                let _ = hub.audit_transport_error("busy");
                // Use the correlation ID when a complete request is already
                // available, while keeping the accept loop responsive.
                let _ = stream.set_nonblocking(true);
                let id = read_frame::<WireRequest>(&mut stream, REQUEST_CAP)
                    .map(|request| request.id)
                    .unwrap_or_default();
                let _ = stream.set_nonblocking(false);
                let response = WireResponse {
                    v: WIRE_VERSION,
                    id,
                    outcome: WireOutcome::Error {
                        code: WireErrorCode::Busy,
                        message: "Memoprism is busy. Try again shortly.".into(),
                    },
                };
                let _ = write_frame(&mut stream, &response, RESPONSE_CAP);
                continue;
            }
            thread::spawn(move || {
                struct Active(Arc<AtomicUsize>);
                impl Drop for Active {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::SeqCst);
                    }
                }
                let _active = Active(active);
                match read_frame::<WireRequest>(&mut stream, REQUEST_CAP) {
                    Ok(request) => {
                        let _ = hub.handle_with_writer(request, |response| {
                            write_frame(&mut stream, response, RESPONSE_CAP)
                        });
                    }
                    Err(_) => {
                        let _ = hub.audit_transport_error("protocol_invalid");
                        let response = WireResponse {
                            v: WIRE_VERSION,
                            id: String::new(),
                            outcome: WireOutcome::Error {
                                code: WireErrorCode::InvalidArguments,
                                message: "Invalid or oversized request frame".into(),
                            },
                        };
                        let _ = write_frame(&mut stream, &response, RESPONSE_CAP);
                    }
                }
            });
        }
    });
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        db::Database,
        mcp::{consent::RequestView, hub::ApprovalNotifier},
    };
    struct Notifier;
    impl ApprovalNotifier for Notifier {
        fn request_created(&self, _: &RequestView) {}
    }
    fn hub() -> Arc<ConsentHub> {
        Arc::new(
            ConsentHub::new(Arc::new(Database::in_memory().unwrap()), Arc::new(Notifier))
                .with_wait(Duration::ZERO),
        )
    }
    #[test]
    fn socket_is_private_and_unknown_clients_wait_for_consent() {
        let directory = tempfile::tempdir().unwrap();
        let path = start(directory.path(), hub()).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let mut stream = UnixStream::connect(&path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let request = WireRequest {
            v: WIRE_VERSION,
            id: "test".into(),
            token: None,
            client: ClientInfoWire {
                name: "test".into(),
                version: "1".into(),
                instance: "a".into(),
            },
            op: WireOp::Hello,
        };
        write_frame(&mut stream, &request, REQUEST_CAP).unwrap();
        let response: WireResponse = read_frame(&mut stream, RESPONSE_CAP).unwrap();
        assert_eq!(response.id, "test");
        assert!(matches!(response.outcome, WireOutcome::Pending { .. }));
        assert_eq!(
            start(directory.path(), hub()).unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );
    }
    #[test]
    fn approved_client_round_trip_and_protocol_errors() {
        use crate::mcp::{
            catalog::Scope,
            store::{AuditFilter, GrantInput},
        };
        let directory = tempfile::tempdir().unwrap();
        let hub = hub();
        let fact = "Prefers marimba music";
        crate::intelligence::personal_facts::insert_for_test(
            &hub.db,
            fact,
            "preference",
            "confirmed",
            chrono::Utc::now().timestamp(),
        );
        let path = start(directory.path(), hub.clone()).unwrap();
        let (client, token) = hub
            .create_client(
                "codex",
                "Test Codex",
                None,
                &[GrantInput {
                    scope: Scope::Profile,
                    mode: "allow".into(),
                    max_range: None,
                    include_search_queries: false,
                    expires_at: None,
                }],
            )
            .unwrap();
        let mut request = WireRequest {
            v: WIRE_VERSION,
            id: "hello".into(),
            token: Some(token),
            client: ClientInfoWire {
                name: "codex".into(),
                version: "1".into(),
                instance: "a".into(),
            },
            op: WireOp::Hello,
        };
        let send = |request: &WireRequest| {
            let mut stream = UnixStream::connect(&path).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            write_frame(&mut stream, request, REQUEST_CAP).unwrap();
            read_frame::<WireResponse>(&mut stream, RESPONSE_CAP).unwrap()
        };
        let pending = send(&request);
        let WireOutcome::Pending { request_id, .. } = pending.outcome else {
            panic!("connection approval required")
        };
        hub.decide_request(&request_id, "allow").unwrap();
        request.op = WireOp::Call {
            tool: "get_profile".into(),
            arguments: serde_json::json!({}),
        };
        let WireOutcome::Ok { content, .. } = send(&request).outcome else {
            panic!("approved call must succeed")
        };
        assert!(content.to_string().contains(fact));
        request.v = 999;
        assert!(matches!(
            send(&request).outcome,
            WireOutcome::Error {
                code: WireErrorCode::ProtocolMismatch,
                ..
            }
        ));
        request.v = WIRE_VERSION;
        request.op = WireOp::Call {
            tool: "unknown".into(),
            arguments: serde_json::json!({}),
        };
        assert!(matches!(
            send(&request).outcome,
            WireOutcome::Error {
                code: WireErrorCode::UnknownTool,
                ..
            }
        ));
        let mut stream = UnixStream::connect(&path).unwrap();
        use std::io::Write;
        stream
            .write_all(&((REQUEST_CAP + 1) as u32).to_be_bytes())
            .unwrap();
        assert!(matches!(
            read_frame::<WireResponse>(&mut stream, RESPONSE_CAP)
                .unwrap()
                .outcome,
            WireOutcome::Error {
                code: WireErrorCode::InvalidArguments,
                ..
            }
        ));
        hub.revoke_client(&client.id).unwrap();
        request.op = WireOp::Hello;
        assert!(matches!(send(&request).outcome, WireOutcome::Denied { .. }));
        let audit = hub.db.mcp_audit(&AuditFilter::default()).unwrap();
        assert!(audit.len() >= 6);
        assert!(!serde_json::to_string(&audit).unwrap().contains(fact));
    }
    #[test]
    fn existing_regular_file_is_preserved() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mcp.sock");
        fs::write(&path, "preserve").unwrap();
        assert!(start(directory.path(), hub()).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "preserve");
    }
}
