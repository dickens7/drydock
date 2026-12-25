//! Exercise the production session and pairing loops over loopback. No native
//! hooks, system clipboard, LAN discovery, or default identity/config paths.
use super::clipboard_tests::{tls_pair, wait_for};
use super::*;
use freesync_identity::DeviceIdentity;
use freesync_platform::{
    ClipboardAdapter, InputAdapter, MockFilesystemAdapter, PlatformError, PlatformResult,
};
use freesync_protocol::TransferState;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("fs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct CounterClipboard(Mutex<(isize, Option<ClipboardContent>)>);
impl ClipboardAdapter for CounterClipboard {
    fn revision(&self) -> Option<isize> {
        Some(self.0.lock().unwrap().0)
    }
    fn read(&self) -> PlatformResult<Option<ClipboardContent>> {
        Ok(self.0.lock().unwrap().1.clone())
    }
    fn write(&self, content: ClipboardContent) -> PlatformResult<()> {
        let mut data = self.0.lock().unwrap();
        data.0 += 1;
        data.1 = Some(content);
        Ok(())
    }
    fn clear(&self) -> PlatformResult<()> {
        let mut data = self.0.lock().unwrap();
        data.0 += 1;
        data.1 = None;
        Ok(())
    }
}

fn register_peer(sessions: &SessionRegistry) -> mpsc::Receiver<SessionCommand> {
    let (tx, rx) = mpsc::channel(4);
    let _closed = sessions.register(
        SessionInfo {
            session_id: "session".into(),
            device_id: "peer".into(),
            device_name: "Peer".into(),
            state: "connected".into(),
        },
        tx,
    );
    rx
}

#[test]
fn resume_never_broadcasts_a_paused_copy_even_if_a_peer_reconnects_immediately() {
    for with_counter in [true, false] {
        let mut platform = PlatformServices::mock();
        if with_counter {
            platform.clipboard = Arc::new(CounterClipboard::default());
        }
        let core = FreeSyncCore::new(platform, "local".into()).unwrap();
        let state = ClipboardSyncState::new(&core);
        let sessions = SessionRegistry::new();
        let offers = FileOfferStore::new();
        let (old, _) = offers.register_local_clipboard(ClipboardContent::Text("old".into()));
        offers.register_remote("r".into(), "s".into(), "peer".into(), vec![]);
        let previous = state.snapshot();
        sessions
            .change_sharing(true, &core, &state, &offers, || Ok(()))
            .unwrap();
        assert!(offers.local_clipboard(&old).is_none());
        assert!(offers.remote_offers().is_empty());
        core.write_clipboard(ClipboardContent::Text("private".into()))
            .unwrap();
        sessions.sync_clipboard(&core, &state, &offers);
        assert!(
            sessions
                .change_sharing(false, &core, &state, &offers, || Err(io::Error::other(
                    "disk"
                )))
                .is_err()
        );
        assert!(sessions.is_paused());
        sessions
            .change_sharing(false, &core, &state, &offers, || Ok(()))
            .unwrap();
        let mut rx = register_peer(&sessions);
        assert!(state.poll_since(&core, &offers, previous).is_none());
        for _ in 0..2 {
            sessions.sync_clipboard(&core, &state, &offers);
            assert!(matches!(
                rx.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
            assert!(offers.local_clipboard.lock().unwrap().is_empty());
        }
        core.write_clipboard(ClipboardContent::Text("after resume".into()))
            .unwrap();
        sessions.sync_clipboard(&core, &state, &offers);
        assert!(matches!(rx.try_recv(),Ok(SessionCommand::ClipboardOffer{
            kind:ClipboardOfferKind::Text{preview,..},..
        }) if preview == "after resume"));
    }
}

#[tokio::test]
async fn comparison_visible_on_both_screens_before_either_approval() {
    for (allow_a, allow_b, a_first) in [
        (true, true, true),
        (true, true, false),
        (true, false, false),
        (false, true, false),
    ] {
        let dir = Scratch::new();
        let a = DeviceIdentity::generate().unwrap();
        let b = DeviceIdentity::generate().unwrap();
        let initiator = Arc::new(ApprovalBroker::new());
        let responder = Arc::new(ApprovalBroker::new());
        let a_store = TrustStore::new(dir.0.join("a.json"));
        let b_path = dir.0.join("b.json");
        let server = PairingServer::bind(
            "127.0.0.1:0".parse().unwrap(),
            b.clone(),
            "B".into(),
            TrustStore::new(b_path.clone()),
            responder.clone(),
            24801,
        )
        .await
        .unwrap();
        let b_id = b.device_id();
        let (paired, accepted, ()) = tokio::join!(
            pair_once(
                server.local_addr().unwrap(),
                &a,
                "A",
                &b_id,
                b.public_key(),
                &a_store,
                initiator.clone()
            ),
            server.accept_once(),
            async {
                wait_for(|| !initiator.pending().is_empty() && !responder.pending().is_empty())
                    .await;
                let first = initiator.pending()[0].clone();
                let second = responder.pending()[0].clone();
                assert_eq!(first.comparison_code, second.comparison_code);
                assert_eq!(first.session_id, second.session_id);
                if a_first {
                    assert!(initiator.decide(&first.session_id, allow_a));
                    wait_for(|| initiator.pending.lock().unwrap().is_empty()).await;
                    assert_eq!(
                        responder.pending()[0].comparison_code,
                        first.comparison_code
                    );
                    assert!(responder.decide(&second.session_id, allow_b));
                } else {
                    // An early decision cannot persist trust before the peer confirms.
                    assert!(responder.decide(&second.session_id, allow_b));
                    assert!(!responder.decide(&second.session_id, !allow_b));
                    assert!(TrustStore::new(b_path.clone()).load().unwrap().is_empty());
                    assert!(initiator.decide(&first.session_id, allow_a));
                }
            }
        );
        accepted.unwrap();
        assert_eq!(paired.unwrap(), allow_a && allow_b);
        assert!(initiator.pending().is_empty() && responder.pending().is_empty());
        assert!(responder.pending.lock().unwrap().is_empty());
        for store in [a_store, TrustStore::new(b_path)] {
            assert_eq!(store.load().unwrap().len(), usize::from(allow_a && allow_b));
        }
    }
}

#[tokio::test]
async fn trusted_incoming_pair_stays_revocable_without_discovery() {
    let dir = Scratch::new();
    let (client, server, _a, b, addr) = tls_pair(&dir.0).await;
    let store = TrustStore::new(dir.0.join("target.json"));
    let registry = DiscoveryRegistry::new(client.peer().device_id.clone());
    let sessions = Arc::new(SessionRegistry::new());
    let rx = tokio::spawn(run_authenticated_session(
        server,
        addr,
        Arc::new(FreeSyncCore::new(PlatformServices::mock(), "B".into()).unwrap()),
        b,
        sessions.clone(),
        Arc::default(),
        Arc::new(FileOfferStore::new()),
    ));
    wait_for(|| sessions.all().len() == 1).await;
    let active = sessions.all()[0].device_id.clone();
    let rows = registry.all(&store).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].device_id, active);
    assert!(rows[0].trusted && rows[0].addresses.is_empty());
    assert!(registry.get(&active).is_none());
    registry.update(DiscoveredDevice {
        instance_name: "found".into(),
        device_id: active.clone(),
        device_name: "found".into(),
        public_key: rows[0].public_key,
        addresses: vec!["127.0.0.1".parse().unwrap()],
        port: 24800,
        session_port: 24801,
    });
    let merged = registry.all(&store).unwrap();
    assert_eq!(merged.len(), 1);
    assert!(merged[0].trusted && !merged[0].addresses.is_empty());
    registry.remove("found");
    assert_eq!(registry.all(&store).unwrap(), rows);
    store.remove(&active).unwrap();
    sessions.revoke(&active);
    rx.await.unwrap();
    assert!(sessions.all().is_empty() && registry.all(&store).unwrap().is_empty());
    drop(client);
}

#[test]
fn oversized_copy_reports_limit_without_sending_a_partial_selection() {
    let core = FreeSyncCore::new(PlatformServices::mock(), "A".into()).unwrap();
    let sessions = SessionRegistry::new();
    let mut rx = register_peer(&sessions);
    let offers = FileOfferStore::new();
    let state = ClipboardSyncState::default();
    for count in [129, 128] {
        let files = (0..count)
            .map(|i| ClipboardFile {
                path: PathBuf::from(format!("{i}.txt")),
                name: format!("{i}.txt"),
                size: 0,
            })
            .collect();
        core.write_clipboard(ClipboardContent::Files(files))
            .unwrap();
        sessions.sync_clipboard(&core, &state, &offers);
        if count == 129 {
            assert!(rx.try_recv().is_err());
            let failure = &core.transfer_tracker().all()[0];
            assert_eq!(failure.state, TransferState::Failed);
            assert!(failure.error.as_deref().unwrap().contains("128"));
        } else {
            assert!(matches!(rx.try_recv(), Ok(SessionCommand::ClipboardOffer {
                kind:ClipboardOfferKind::Files{files},..
            }) if files.len()==128));
        }
    }
}

#[tokio::test]
async fn loopback_only_delivers_the_first_post_resume_copy() {
    copy_over_loopback(false).await;
}

#[tokio::test]
async fn mixed_folder_and_file_copy_publishes_the_regular_file_over_loopback() {
    copy_over_loopback(true).await;
}

async fn copy_over_loopback(mixed_files: bool) {
    let dir = Scratch::new();
    let core = Arc::new(
        FreeSyncCore::new(
            PlatformServices {
                clipboard: Arc::new(CounterClipboard::default()),
                ..PlatformServices::mock()
            },
            "A".into(),
        )
        .unwrap(),
    );
    let state = Arc::new(ClipboardSyncState::new(&core));
    let sessions = Arc::new(SessionRegistry::new());
    let offers = Arc::new(FileOfferStore::new());
    sessions
        .change_sharing(true, &core, &state, &offers, || Ok(()))
        .unwrap();
    core.write_clipboard(ClipboardContent::Text("paused".into()))
        .unwrap();
    sessions
        .change_sharing(false, &core, &state, &offers, || Ok(()))
        .unwrap();

    // The receiver is already connected at the first poll after resume.
    let peer = Link::new(
        &dir.0,
        Arc::new(freesync_platform::MockInputAdapter::default()),
    )
    .await;
    let sender = tokio::spawn(run_authenticated_session(
        peer.client,
        peer.address,
        core.clone(),
        peer.source_trust,
        sessions.clone(),
        state.clone(),
        offers.clone(),
    ));
    wait_for(|| !sessions.all().is_empty()).await;
    sessions.sync_clipboard(&core, &state, &offers);
    assert!(offers.local_clipboard.lock().unwrap().is_empty());
    assert!(peer.offers.remote_clipboard_offers().is_empty());
    let content = if mixed_files {
        let file = dir.0.join("notes.txt");
        let folder = dir.0.join("folder");
        std::fs::write(&file, b"ok").unwrap();
        std::fs::create_dir(&folder).unwrap();
        let files = [file, folder]
            .into_iter()
            .filter_map(ClipboardFile::from_path)
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 1);
        ClipboardContent::Files(files)
    } else {
        ClipboardContent::Text("public".into())
    };
    core.write_clipboard(content).unwrap();
    sessions.sync_clipboard(&core, &state, &offers);
    wait_for(|| !peer.offers.remote_clipboard_offers().is_empty()).await;
    let preview = peer.offers.remote_clipboard_offers().remove(0);
    if mixed_files {
        assert!(
            matches!(&preview.kind,ClipboardOfferKind::Files{files} if files.len()==1 && files[0].name=="notes.txt")
        );
    } else {
        assert!(matches!(&preview.kind,ClipboardOfferKind::Text{preview,..} if preview=="public"));
    }
    peer.sessions
        .send(
            &preview.session_id.clone(),
            request_command_for_offer(preview, false),
        )
        .await
        .unwrap();
    wait_for(|| peer.core.read_clipboard().unwrap().is_some()).await;
    sessions.set_paused(true);
    peer.sessions.set_paused(true);
    sender.await.unwrap();
    peer.receiver.await.unwrap();
    match peer.core.read_clipboard().unwrap().unwrap() {
        ClipboardContent::Files(files) if mixed_files => {
            assert_eq!(files.len(), 1);
            assert_eq!(
                files[0].path,
                peer.core
                    .default_transfer_directory()
                    .unwrap()
                    .join("notes.txt")
            );
            assert_eq!(std::fs::read(&files[0].path).unwrap(), b"ok");
        }
        ClipboardContent::Text(text) if !mixed_files => assert_eq!(text, "public"),
        _ => panic!("unexpected clipboard content"),
    }
}

struct Link {
    client: Session,
    address: SocketAddr,
    source_trust: TrustStore,
    core: Arc<FreeSyncCore>,
    sessions: Arc<SessionRegistry>,
    offers: Arc<FileOfferStore>,
    receiver: tokio::task::JoinHandle<()>,
}

impl Link {
    async fn new(dir: &Path, input: Arc<dyn InputAdapter>) -> Self {
        let (client, server, source_trust, b, addr) = tls_pair(dir).await;
        let core = Arc::new(
            FreeSyncCore::new(
                PlatformServices {
                    input,
                    filesystem: Arc::new(MockFilesystemAdapter::new(dir.to_owned())),
                    ..PlatformServices::mock()
                },
                "B".into(),
            )
            .unwrap(),
        );
        let sessions = Arc::new(SessionRegistry::new());
        let offers = Arc::new(FileOfferStore::new());
        let receiver = tokio::spawn(run_authenticated_session(
            server,
            addr,
            core.clone(),
            b,
            sessions.clone(),
            Arc::default(),
            offers.clone(),
        ));
        wait_for(|| sessions.all().len() == 1).await;
        Self {
            client,
            address: addr,
            source_trust,
            core,
            sessions,
            offers,
            receiver,
        }
    }

    async fn send(&mut self, channel: Channel, msg: BusinessMessage) {
        self.client
            .send(channel, 1, &serde_json::to_vec(&msg).unwrap())
            .await
            .unwrap();
    }

    async fn file(&mut self, id: &str, name: &str) {
        for msg in [
            FileMessage::Begin {
                transfer_id: id.into(),
                file_name: name.into(),
                total_size: 2,
                offer_id: None,
                file_index: 0,
                file_count: 1,
                paste_after: false,
            },
            FileMessage::Chunk {
                transfer_id: id.into(),
                offset: 0,
                data: b"ok".to_vec(),
            },
            FileMessage::End {
                transfer_id: id.into(),
            },
        ] {
            self.send(Channel::File, BusinessMessage::File(msg)).await;
        }
    }

    async fn finish(self) {
        assert_eq!(self.sessions.all().len(), 1);
        self.sessions.set_paused(true);
        self.receiver.await.unwrap();
    }
}

#[tokio::test]
async fn legacy_oversized_preview_does_not_break_the_next_offer() {
    let dir = Scratch::new();
    let mut link = Link::new(
        &dir.0,
        Arc::new(freesync_platform::MockInputAdapter::default()),
    )
    .await;
    for count in [129, 128] {
        link.send(
            Channel::Clipboard,
            BusinessMessage::Clipboard(ClipboardMessage::FileOffer {
                offer_id: format!("files-{count}"),
                files: (0..count)
                    .map(|i| ClipboardFilePreview {
                        name: format!("{i}.txt"),
                        size: 1,
                    })
                    .collect(),
            }),
        )
        .await;
    }
    wait_for(|| !link.offers.remote_offers().is_empty() || link.receiver.is_finished()).await;
    let offers = link.offers.remote_offers();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].offer_id, "files-128");
    link.finish().await;
}

#[tokio::test]
async fn rejected_file_and_its_late_frames_do_not_disconnect_the_next_upload() {
    let dir = Scratch::new();
    let mut link = Link::new(
        &dir.0,
        Arc::new(freesync_platform::MockInputAdapter::default()),
    )
    .await;
    link.file("over", &"x".repeat(256)).await;
    link.file("next", "next.txt").await;
    wait_for(|| {
        link.receiver.is_finished()
            || link
                .core
                .transfer_tracker()
                .all()
                .iter()
                .any(|t| t.state == TransferState::Completed)
    })
    .await;
    let history = link.core.transfer_tracker().all();
    assert!(
        history
            .iter()
            .any(|t| t.transfer_id == "over" && t.state == TransferState::Failed)
    );
    let folder = link.core.default_transfer_directory().unwrap();
    assert_eq!(std::fs::read(folder.join("next.txt")).unwrap(), b"ok");
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
    link.finish().await;
}

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn chinese_name_over_255_utf8_bytes_is_received_intact_even_on_conflict() {
    let dir = Scratch::new();
    let mut link = Link::new(
        &dir.0,
        Arc::new(freesync_platform::MockInputAdapter::default()),
    )
    .await;
    let stem = "测".repeat(84);
    let name = format!("{stem}.txt");
    assert_eq!(name.len(), 256);
    for id in ["first", "second"] {
        link.file(id, &name).await;
        wait_for(|| {
            link.receiver.is_finished()
                || link
                    .core
                    .transfer_tracker()
                    .all()
                    .iter()
                    .any(|t| t.transfer_id == id && t.state == TransferState::Completed)
        })
        .await;
        assert!(!link.receiver.is_finished());
    }
    let folder = link.core.default_transfer_directory().unwrap();
    for received in [name, format!("{stem} (1).txt")] {
        assert_eq!(std::fs::read(folder.join(received)).unwrap(), b"ok");
    }
    link.finish().await;
}

struct Trackpad {
    events: Mutex<Option<std::sync::mpsc::Receiver<InputEvent>>>,
    active: Arc<AtomicBool>,
    warps: Mutex<Vec<(i32, i32)>>,
}

impl InputAdapter for Trackpad {
    fn relative_handoff(&self) -> bool {
        true
    }
    fn inject(&self, _: InputEvent) -> PlatformResult<()> {
        panic!("unexpected injection on controller")
    }
    fn screen_bounds(&self) -> PlatformResult<(i32, i32, u32, u32)> {
        Ok((0, 0, 1440, 900))
    }
    fn cursor_position(&self) -> PlatformResult<(i32, i32)> {
        assert!(
            !self.active.load(Ordering::Acquire),
            "must not poll or recenter during relative capture"
        );
        Ok(self
            .warps
            .lock()
            .unwrap()
            .last()
            .copied()
            .unwrap_or((0, 675)))
    }
    fn warp_cursor(&self, x: i32, y: i32) -> PlatformResult<()> {
        self.warps.lock().unwrap().push((x, y));
        Ok(())
    }
    fn start_handoff_listener(
        &self,
    ) -> PlatformResult<(std::sync::mpsc::Receiver<InputEvent>, Arc<AtomicBool>)> {
        Ok((
            self.events.lock().unwrap().take().unwrap(),
            self.active.clone(),
        ))
    }
}

#[tokio::test]
async fn authenticated_trackpad_handoff_selects_lower_display_and_returns_control() {
    use freesync_protocol::{DisplayPlan, DisplayRoute, DisplaySide, LayoutDevice};
    let dir = Scratch::new();
    let (tx, rx) = std::sync::mpsc::channel();
    let trackpad = Arc::new(Trackpad {
        events: Mutex::new(Some(rx)),
        active: Arc::default(),
        warps: Mutex::default(),
    });
    let mut link = Link::new(&dir.0, trackpad.clone()).await;
    let peer = link.sessions.all().remove(0);
    assert!(
        link.sessions
            .display_catalog()
            .compatible
            .contains(&peer.device_id)
    );
    let plan = DisplayPlan {
        speed: 150,
        routes: ["DISPLAY1", "DISPLAY2"]
            .into_iter()
            .map(|id| DisplayRoute {
                monitor: id.into(),
                side: DisplaySide::Left,
            })
            .collect(),
    };
    link.send(
        Channel::Control,
        BusinessMessage::Control(ControlMessage::Displays {
            plan: Some(plan.clone()),
        }),
    )
    .await;
    wait_for(|| {
        link.sessions
            .sessions
            .lock()
            .unwrap()
            .get(&peer.session_id)
            .is_some_and(|e| e.remote_plan.as_ref() == Some(&plan))
    })
    .await;

    let me = LayoutDevice {
        device_id: "mac".into(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        enabled: true,
    };
    let layout = ScreenLayout {
        devices: vec![
            me.clone(),
            LayoutDevice {
                device_id: peer.device_id,
                x: 1920,
                ..me
            },
        ],
    };
    let task = tokio::spawn(run_edge_switcher(
        link.core.clone(),
        link.sessions.clone(),
        Arc::new(Mutex::new(layout)),
        "mac".into(),
    ));
    wait_for(|| trackpad.active.load(Ordering::Acquire)).await;
    let motion = |x| InputEvent::MouseMove(MouseMoveEvent { x, y: 0 });
    let ctrl = InputEvent::Key(KeyEvent {
        key: "Control".into(),
        pressed: true,
    });
    for event in [motion(-10), ctrl.clone(), ctrl, motion(100)] {
        tx.send(event).unwrap();
    }
    let messages = tokio::time::timeout(Duration::from_secs(5), async {
        let mut messages = Vec::new();
        while messages.len() < 4 {
            let frame = link.client.receive().await.unwrap();
            if frame.channel == Channel::Input {
                let BusinessMessage::Input(msg) = serde_json::from_slice(&frame.payload).unwrap()
                else {
                    panic!("missing input")
                };
                messages.push(msg);
            }
        }
        messages
    })
    .await
    .unwrap();
    assert!(matches!(messages.as_slice(),[
        InputMessage::DisplayMove{monitor:a,x:1912,y:540,..},
        InputMessage::DisplayMove{monitor:b,x:1865,y:540,..},
        InputMessage::Key{key:down,pressed:true},
        InputMessage::Key{key:up,pressed:false},
    ] if a=="DISPLAY2" && a==b && down=="Control" && up==down));
    assert!(!trackpad.active.load(Ordering::Acquire));
    assert_eq!(*trackpad.warps.lock().unwrap(), [(720, 450), (8, 675)]);
    task.abort();
    link.finish().await;
}

#[derive(Default)]
struct LimitedInput(freesync_platform::MockInputAdapter);

impl InputAdapter for LimitedInput {
    fn inject(&self, event: InputEvent) -> PlatformResult<()> {
        if matches!(&event,InputEvent::Key(k) if k.key=="UnsupportedKey") {
            return Err(PlatformError::UnmappedKey);
        }
        self.0.inject(event)
    }
}

#[tokio::test]
async fn unsupported_key_does_not_strand_modifiers_or_disconnect() {
    let dir = Scratch::new();
    let input = Arc::new(LimitedInput::default());
    let mut link = Link::new(&dir.0, input.clone()).await;
    for (key, pressed) in [
        ("Control", true),
        ("UnsupportedKey", true),
        ("UnsupportedKey", false),
        ("Control", false),
        ("ForwardDelete", true),
        ("ForwardDelete", false),
    ] {
        link.send(
            Channel::Input,
            BusinessMessage::Input(InputMessage::Key {
                key: key.into(),
                pressed,
            }),
        )
        .await;
    }
    wait_for(|| link.receiver.is_finished() || input.0.events().len() == 4).await;
    link.finish().await;
    let keys = input
        .0
        .events()
        .into_iter()
        .map(|event| {
            let InputEvent::Key(k) = event else {
                panic!("expected key")
            };
            (k.key, k.pressed)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        vec![
            ("Control".into(), true),
            ("Control".into(), false),
            ("ForwardDelete".into(), true),
            ("ForwardDelete".into(), false)
        ]
    );
}
