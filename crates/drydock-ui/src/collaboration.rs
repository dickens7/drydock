//! UI state stays on the GPUI thread. Never retain a recipient across a reconnect.
use super::{
    AppContext, Context, DrydockApp, Entity, InputState, NavTab, PathBuf, TokioHandle, Window,
    pick_file_async,
};
use crate::sync_bridge::{self, Access, Action, Snapshot, Update};
use drydock_core::{PinyinKeys, QuickLaunchItem, QuickLaunchKind};
use freesync_ipc::{TransferInfo, TransferState};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Send,
    Pause,
    Other,
}

#[derive(Default)]
struct PendingActions(std::collections::VecDeque<Pending>);

impl PendingActions {
    fn pausing(&self) -> bool {
        self.0.contains(&Pending::Pause)
    }

    fn submit(&mut self, channel: &mpsc::Sender<Action>, action: Action) -> Result<(), &'static str> {
        let kind = match &action {
            Action::Pause(true) => Pending::Pause,
            Action::Send { .. } => Pending::Send,
            _ => Pending::Other,
        };
        if kind == Pending::Pause && self.pausing() {
            return Ok(());
        }
        if !self.0.is_empty() && kind != Pending::Pause {
            return Err("上一个操作正在处理，请稍后再试");
        }
        channel
            .try_send(action)
            .map_err(|_| "协同服务暂不可用，请稍后重试")?;
        self.0.push_back(kind);
        Ok(())
    }

    fn complete(&mut self) -> Option<Pending> {
        self.0.pop_front()
    }
}

pub(super) struct Collaboration {
    pub snapshot: Snapshot,
    channel: Option<mpsc::Sender<Action>>,
    access: Access,
    pending: PendingActions,
    pub fault: Option<String>,
    pub feedback: Option<(bool, String)>,
    pub manual: bool,
    pub ip: Entity<InputState>,
    pub pairing_port: Entity<InputState>,
    pub session_port: Entity<InputState>,
    pub confirm_revoke: Option<String>,
    pub recipient: Option<String>,
    pub file: Option<PathBuf>,
    pub choosing: bool,
    pub diagnostics: bool,
}
impl Collaboration {
    pub fn new(
        handle: &TokioHandle,
        access: Access,
        window: &mut Window,
        cx: &mut Context<DrydockApp>,
    ) -> Self {
        let channel = if access == Access::Disabled {
            None
        } else {
            let (tx, mut events) = sync_bridge::worker(handle);
            cx.spawn(async move |this, cx| {
                while let Some(update) = events.recv().await {
                    if this.update(cx, |app, cx| app.receive_sync(update, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            Some(tx)
        };
        let ip = cx.new(|cx| InputState::new(window, cx).placeholder("例如 192.168.1.23"));
        let mut port = |value: &str| cx.new(|cx| InputState::new(window, cx).default_value(value.to_owned()));
        Self {
            snapshot: Snapshot::default(),
            channel,
            access,
            pending: PendingActions::default(),
            fault: None,
            feedback: None,
            manual: false,
            ip,
            pairing_port: port("24800"),
            session_port: port("24801"),
            confirm_revoke: None,
            recipient: None,
            file: None,
            choosing: false,
            diagnostics: false,
        }
    }
    pub(super) fn busy(&self) -> bool {
        !self.pending.0.is_empty()
    }
    pub(super) fn pausing(&self) -> bool {
        self.pending.pausing()
    }
    pub fn summary(&self) -> String {
        let s = &self.snapshot;
        if self.fault.is_some() {
            return "协同离线".into();
        }
        if !s.pending.is_empty() {
            return format!("{} 个配对请求", s.pending.len());
        }
        if s.paused() {
            return "共享已暂停".into();
        }
        if !s.ready() {
            return "协同未启动".into();
        }
        if s.sessions.is_empty() {
            return "等待连接".into();
        }
        format!("已连接 {} 台", s.sessions.len())
    }
    pub fn active_count(&self) -> usize {
        self.snapshot
            .transfers
            .iter()
            .filter(|t| sync_bridge::active(t))
            .count()
    }
    pub fn issue_count(&self) -> usize {
        self.snapshot
            .transfers
            .iter()
            .filter(|t| matches!(t.state, TransferState::Failed | TransferState::Cancelled))
            .count()
    }
    pub fn preview(&self) -> bool {
        self.access != Access::Live
    }
    fn tray_state(&self) -> Option<(bool, usize, usize)> {
        self.snapshot.runtime.as_ref().map(|runtime| {
            (
                runtime.sharing_paused,
                self.snapshot.sessions.len(),
                self.snapshot.pending.len(),
            )
        })
    }
    fn update(&mut self, update: Update) -> bool {
        let (snapshot, fault) = match update.state {
            Ok(s) => (s, None),
            Err(message) => (Snapshot::default(), Some(message)),
        };
        if update.reply.is_none() && self.snapshot == snapshot && self.fault == fault {
            return false;
        }
        self.fault = fault;
        self.snapshot = snapshot;
        if self
            .recipient
            .as_deref()
            .is_some_and(|id| self.snapshot.session(id).is_none())
        {
            self.recipient = None;
        }
        if let Some(reply) = update.reply {
            let completed = self.pending.complete();
            self.confirm_revoke = None;
            self.feedback = Some(match reply {
                Ok(message) => {
                    if completed == Some(Pending::Send) {
                        self.file = None
                    }
                    self.manual = false;
                    (true, message.into())
                }
                Err(message) => (false, message),
            });
        }
        true
    }
}

impl DrydockApp {
    fn receive_sync(&mut self, update: Update, cx: &mut Context<Self>) {
        let old = self.sync.tray_state();
        if !self.sync.update(update) {
            return;
        }
        let new = self.sync.tray_state();
        if new != old {
            self.desktop.collaboration(new)
        }
        cx.notify();
    }
    pub(super) fn sync_action(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.sync.preview() && matches!(action, Action::Start) {
            return;
        }
        let Some(channel) = &self.sync.channel else { return };
        self.sync.feedback = self
            .sync
            .pending
            .submit(channel, action)
            .err()
            .map(|error| (false, error.to_owned()));
        cx.notify();
    }
    pub(super) fn review_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.sync.busy() || self.sync.choosing {
            self.status_toast = Some("正在处理其他共享操作，请稍后重新选择文件。".into());
            cx.notify();
            return;
        }
        self.sync.file = Some(path);
        self.sync.recipient = None;
        self.sync.feedback = None;
        self.navigate(NavTab::Transfers, cx)
    }
    pub fn show_devices(&mut self, cx: &mut Context<Self>) {
        self.navigate(NavTab::Devices, cx)
    }
    pub fn tray_share(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.show_devices(cx);
        if paused || (self.sync.snapshot.runtime.is_some() && self.sync.snapshot.paused()) {
            self.sync_action(Action::Pause(paused), cx)
        }
    }
    pub(super) fn choose_send_file(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.sync.choosing || self.sync.busy() {
            return;
        }
        self.sync.choosing = true;
        let rx = pick_file_async("选择要发送的文件", "全部文件", &[], folder);
        cx.spawn(async move |this, cx| {
            let path = rx.await.ok().flatten();
            let _ = this.update(cx, |app, cx| {
                app.sync.choosing = false;
                if let Some(path) = path {
                    app.sync.file = Some(path);
                    app.sync.feedback = None;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub fn start_send(&mut self, recipient: Option<String>, cx: &mut Context<Self>) {
        self.navigate(NavTab::Transfers, cx);
        if self.sync.busy() || self.sync.choosing {
            return;
        }
        self.sync.feedback = None;
        self.sync.recipient = None;
        if recipient
            .as_ref()
            .is_some_and(|id| self.sync.snapshot.session(id).is_none())
        {
            self.sync.feedback = Some((false, "该连接已结束，请重新选择设备".into()));
            return;
        }
        self.sync.recipient = recipient;
        if self.sync.snapshot.ready() && self.sync.file.is_none() {
            self.choose_send_file(None, cx)
        }
    }
    pub(super) fn send_selected(&mut self, cx: &mut Context<Self>) {
        let (Some(path), Some(session)) = (self.sync.file.clone(), self.sync.recipient.clone()) else {
            return;
        };
        if self.sync.snapshot.session(&session).is_some() && !self.sync.choosing {
            self.sync_action(Action::Send { session, path }, cx)
        }
    }
    pub(super) fn cancel_transfer(&mut self, t: &TransferInfo, cx: &mut Context<Self>) {
        self.sync_action(
            Action::Cancel(t.session_id.clone(), t.transfer_id.clone(), t.direction.clone()),
            cx,
        );
    }
    pub fn device_shortcuts(&self) -> Vec<QuickLaunchItem> {
        let sync = &self.sync.snapshot;
        if !sync.ready() {
            return vec![];
        }
        sync.sessions
            .iter()
            .map(|peer| {
                let name = peer.device_name.clone();
                QuickLaunchItem {
                    key: format!("device:{}", peer.session_id),
                    app_id: peer.session_id.clone(),
                    search_keys: PinyinKeys::build(&name, &["设备", "发送文件", "FreeSync"]),
                    name,
                    subtitle: "跨设备协同 · 选择文件与接收方".into(),
                    category: "设备".into(),
                    source_label: "FreeSync".into(),
                    kind: QuickLaunchKind::Device,
                    pinned: false,
                    tags: vec![],
                    launch_count: 0,
                    last_launched_ms: 0,
                    open_dir_path: None,
                    icon_path: None,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_pause_has_a_reserved_slot_and_cannot_complete_a_send() {
        let (tx, mut rx) = mpsc::channel(sync_bridge::COMMAND_CAPACITY);
        let mut queue = PendingActions::default();
        queue
            .submit(
                &tx,
                Action::Send {
                    session: "live".into(),
                    path: "example".into(),
                },
            )
            .unwrap();
        assert!(queue.submit(&tx, Action::Refresh).is_err());
        queue.submit(&tx, Action::Pause(true)).unwrap();
        queue.submit(&tx, Action::Pause(true)).unwrap();
        assert!(matches!(rx.try_recv(), Ok(Action::Send { .. })));
        assert_eq!(queue.complete(), Some(Pending::Send));
        assert!(queue.pausing());
        assert!(matches!(rx.try_recv(), Ok(Action::Pause(true))));
        assert!(rx.try_recv().is_err());
        assert_eq!(queue.complete(), Some(Pending::Pause));
        assert!(!queue.pausing());
        drop(rx);
        assert!(queue.submit(&tx, Action::Pause(true)).is_err());
        assert!(queue.0.is_empty());
    }
}
