//! Drive the production IPC codec against a private loopback fixture. The child
//! has its own runtime directory; never replace the real user's endpoint.
use super::{Action, Side, exchange, position};
use freesync_ipc::{Request, TransferDirection};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;

const NAME: &str = "sync_bridge::ipc_checks::isolated_session_round_trip";

#[test]
fn isolated_session_round_trip() {
    if let Ok(expected) = std::env::var("DRYDOCK_PROTOCOL_TEST_CHILD") {
        let test_endpoint = freesync_ipc::read_endpoint().unwrap();
        assert_eq!(test_endpoint.address.to_string(), expected);
        assert!(test_endpoint.token == "test-only");
        exercise_client();
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let socket = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = json!({"address":socket.local_addr().unwrap().to_string(),"token":"test-only","protocol_version":freesync_ipc::PROTOCOL_VERSION});
    std::fs::write(temp.path().join("freesyncd.endpoint.json"), endpoint.to_string()).unwrap();
    std::fs::write(temp.path().join("example.zip"), b"fixture").unwrap();
    let expected = socket.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || serve(socket));
    let result = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(NAME)
        .env("FREESYNC_RUNTIME_DIR", temp.path())
        .env("DRYDOCK_PROTOCOL_TEST_CHILD", expected)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
    let (sends, pauses) = server.join().unwrap();
    assert_eq!((sends, pauses), (1, 1));
}

fn exercise_client() {
    let (mut client, update) = exchange(None, None);
    let initial = update.state.unwrap();
    assert!(initial.ready());
    assert_eq!(initial.session("live").unwrap().device_id, "mac");
    assert_eq!(initial.clipboard.len(), 2);
    let receipts = initial.receivable_files().collect::<Vec<_>>();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].offer_id, "files-1");
    assert!(
        initial.folder_error.is_some(),
        "storage failure must not prevent pause"
    );
    let path = freesync_ipc::endpoint_path().with_file_name("example.zip");
    let mut run = |cmd| {
        let (next, change) = exchange(client.take(), Some(cmd));
        client = next;
        change
    };
    let received = run(Action::Receive("live".into(), "files-1".into()));
    assert!(received.reply.unwrap().is_ok());
    assert_eq!(received.state.unwrap().receivable_files().count(), 0);
    let moved = run(Action::Place("mac".into(), Side::Above));
    assert_eq!(position(&moved.state.unwrap().layout, "pc", "mac"), Side::Above);
    let catalog = initial.runtime.unwrap().displays.unwrap();
    let plan = super::dual_plan(&catalog.monitors, 150, Side::Left, Side::Left);
    let changed = run(Action::Displays("mac".into(), Some(plan.clone())));
    assert!(changed.reply.unwrap().is_ok());
    assert_eq!(
        changed.state.unwrap().runtime.unwrap().displays.unwrap().plans["mac"],
        plan
    );
    let reset = run(Action::Displays("mac".into(), None));
    assert!(
        reset
            .state
            .unwrap()
            .runtime
            .unwrap()
            .displays
            .unwrap()
            .plans
            .is_empty()
    );
    assert!(
        run(Action::Send {
            session: "expired".into(),
            path: path.clone()
        })
        .reply
        .unwrap()
        .is_err()
    );
    assert!(
        run(Action::Send {
            session: "live".into(),
            path
        })
        .reply
        .unwrap()
        .is_ok()
    );
    assert!(
        run(Action::Cancel(
            "live".into(),
            "item".into(),
            TransferDirection::Outgoing
        ))
        .reply
        .unwrap()
        .is_ok()
    );
    let paused = run(Action::Pause(true)).state.unwrap();
    assert!(paused.paused() && paused.clipboard.is_empty() && paused.session("live").is_none());
}

fn serve(socket: TcpListener) -> (usize, usize) {
    let (mut stream, _) = socket.accept().unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let mut layout = json!({"devices":[]});
    let mut sends = 0;
    let mut pauses = 0;
    let mut authenticated = false;
    let mut received = false;
    let mut plans = json!({});
    for line in BufReader::new(stream.try_clone().unwrap()).lines() {
        let request: Request = serde_json::from_str(&line.unwrap()).unwrap();
        if !authenticated {
            assert!(matches!(&request,Request::Hello{token,client} if token=="test-only"&&client=="drydock"))
        }
        let paused = pauses > 0;
        let (kind, payload) = match request {
            Request::Hello { .. } => {
                authenticated = true;
                ("HelloAck", json!({"daemon":"freesyncd"}))
            }
            Request::GetStatus => (
                "Status",
                json!({"state":"online","device_name":"Studio","device_id":"pc"}),
            ),
            Request::GetRuntimeInfo => (
                "RuntimeInfo",
                json!({"info":{"version":"test","platform":"windows","log_directory":"","pairing_port":24800,"session_port":24801,"sharing_paused":paused,"input_capture":{"ready":true,"message":""},"paste_capture":{"ready":true,"message":""},
                "displays":{"monitors":[
                    {"id":"DISPLAY1","x":0,"y":0,"width":2560,"height":1440,"primary":true},
                    {"id":"DISPLAY2","x":-1920,"y":-160,"width":1920,"height":1080,"primary":false}],
                    "plans":plans,"compatible":["mac"]}}}),
            ),
            Request::ListDevices => ("Devices", json!({"devices":[]})),
            Request::ListPendingPairings => ("PendingPairings", json!({"pairings":[]})),
            Request::ListSessions => (
                "Sessions",
                json!({"sessions":[{"session_id":"live","device_id":"mac","device_name":"Mac","state":"active"}]}),
            ),
            Request::SetDisplayPlan { device_id, plan } => {
                assert_eq!(device_id, "mac");
                if let Some(plan) = plan {
                    plan.validate().unwrap();
                    assert_eq!(plan.routes.len(), 2);
                    plans["mac"] = json!(plan);
                } else {
                    plans = json!({});
                }
                ("DisplayPlanUpdated", Value::Null)
            }
            Request::GetLayout => ("Layout", json!({"layout":layout})),
            Request::SetLayout { layout: updated } => {
                updated.validate().unwrap();
                layout = json!(updated);
                ("Layout", json!({"layout":layout}))
            }
            Request::GetTransferDirectory => ("Error", json!({"message":"volume missing"})),
            Request::ListClipboardOffers if !paused => {
                let mut offers = vec![
                    json!({"session_id":"live","offer_id":"sample","device_name":"Mac","kind":{"Text":{"preview":"sample","length":6}}}),
                ];
                if !received {
                    offers.push(json!({"session_id":"live","offer_id":"files-1","device_name":"Mac","kind":{"Files":{"files":[{"name":"notes.txt","size":2}]}}}));
                }
                ("ClipboardOffers", json!({"offers": offers}))
            }
            Request::ListFileOffers if !paused => {
                let mut offers =
                    vec![json!({"session_id":"ended","offer_id":"old","device_name":"Mac","files":[]})];
                if !received {
                    offers.push(json!({"session_id":"live","offer_id":"files-1","device_name":"Mac","files":[{"name":"notes.txt","size":2}]}));
                }
                ("FileOffers", json!({"offers": offers}))
            }
            Request::PasteFileOffer { session_id, offer_id } => {
                assert_eq!((session_id.as_str(), offer_id.as_str()), ("live", "files-1"));
                assert!(!received);
                received = true;
                ("FilePasteStarted", Value::Null)
            }
            Request::ListTransfers => ("Transfers", json!({"transfers":[]})),
            Request::SendFile { session_id, path } => {
                assert!(path.ends_with("example.zip") && session_id == "live");
                sends += 1;
                ("FileSendStarted", Value::Null)
            }
            Request::CancelTransfer {
                session_id,
                transfer_id,
                direction: TransferDirection::Outgoing,
            } => {
                assert!(session_id == "live" && transfer_id == "item");
                ("TransferCancelled", Value::Null)
            }
            Request::SetSharingPaused { paused: true } => {
                pauses += 1;
                ("SharingUpdated", Value::Null)
            }
            unexpected => panic!("unexpected request {unexpected:?}"),
        };
        let mut reply = json!({"type":kind});
        if !payload.is_null() {
            reply["payload"] = payload;
        }
        writeln!(stream, "{reply}").unwrap();
    }
    (sends, pauses)
}
