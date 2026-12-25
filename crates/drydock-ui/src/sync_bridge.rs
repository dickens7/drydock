//! FreeSync protocol v5 integration. Blocking requests run on a serial worker.
//! Opening the workspace probes an existing service; only Start can launch one.
use std::{io, net::IpAddr, path::PathBuf, time::Duration};

use freesync_ipc::{
    ClipboardOfferInfo, DiscoveredDevice, DisplayPlan, DisplayRoute, DisplaySide, FileOfferInfo, IpcClient,
    LayoutDevice, MonitorInfo, PendingPairing, RuntimeInfo, ScreenLayout, SessionInfo, TransferDirection,
    TransferInfo, TransferState,
};
use tokio::sync::mpsc;

const CLIENT: &str = "drydock";
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Live,
    Disabled,
    Fixture,
}
#[derive(Default, PartialEq, Eq)]
pub struct Snapshot {
    pub runtime: Option<RuntimeInfo>,
    pub local_name: String,
    pub local_id: String,
    pub devices: Vec<DiscoveredDevice>,
    pub pending: Vec<PendingPairing>,
    pub sessions: Vec<SessionInfo>,
    pub layout: ScreenLayout,
    pub clipboard: Vec<ClipboardOfferInfo>,
    pub offers: Vec<FileOfferInfo>,
    pub transfers: Vec<TransferInfo>,
    pub folder: PathBuf,
    pub folder_error: Option<String>,
}

impl Snapshot {
    fn read(ipc: &mut IpcClient) -> io::Result<Self> {
        let (_, local_name, local_id) = ipc.get_status_info()?;
        let runtime = ipc.get_runtime_info()?;
        let mut devices = ipc.list_devices()?;
        let pending = ipc.list_pending_pairings()?;
        let sessions = ipc.list_sessions()?;
        // A missing Downloads directory must not disable pausing or revoking devices.
        let (folder, folder_error) = match ipc.transfer_directory() {
            Ok(path) => (PathBuf::from(path), None),
            Err(error) => (PathBuf::new(), Some(format!("接收目录不可用，{error}"))),
        };
        devices.sort_by_key(|d| {
            (
                !sessions.iter().any(|s| s.device_id == d.device_id),
                !d.trusted,
                d.device_name.clone(),
            )
        });
        Ok(Self {
            local_name,
            local_id,
            devices,
            pending,
            sessions,
            layout: ipc.get_layout()?,
            clipboard: if runtime.sharing_paused {
                vec![]
            } else {
                ipc.list_clipboard_offers()?
            },
            offers: if runtime.sharing_paused {
                vec![]
            } else {
                ipc.list_file_offers()?
            },
            transfers: ipc.list_transfers()?,
            folder,
            folder_error,
            runtime: Some(runtime),
        })
    }
    pub fn paused(&self) -> bool {
        self.runtime.as_ref().is_some_and(|r| r.sharing_paused)
    }
    pub fn ready(&self) -> bool {
        self.runtime.as_ref().is_some_and(|r| !r.sharing_paused)
    }
    pub fn session(&self, id: &str) -> Option<&SessionInfo> {
        self.sessions.iter().find(|s| s.session_id == id && self.ready())
    }
    // File previews also appear on the clipboard page. A matching preview
    // there does not mean the user already received this file.
    pub fn receivable_files(&self) -> impl Iterator<Item = &FileOfferInfo> {
        self.offers
            .iter()
            .filter(|offer| self.session(&offer.session_id).is_some())
    }

    pub fn name(&self, id: &str) -> String {
        self.sessions
            .iter()
            .find(|s| s.device_id == id)
            .map(|s| s.device_name.clone())
            .or_else(|| {
                self.devices
                    .iter()
                    .find(|d| d.device_id == id)
                    .map(|d| d.device_name.clone())
            })
            .unwrap_or_else(|| format!("离线设备 {}", id.chars().take(6).collect::<String>()))
    }
}

#[derive(Clone)]
pub enum Action {
    Start,
    Refresh,
    Pause(bool),
    Add(IpAddr, u16, u16),
    Pair(String),
    Decide(String, bool),
    Revoke(String),
    Connect(String),
    Place(String, Side),
    Displays(String, Option<DisplayPlan>),
    Clipboard(String, String),
    Receive(String, String),
    Send { session: String, path: PathBuf },
    Cancel(String, String, TransferDirection),
}

pub fn manual_device(ip: &str, pair: &str, session: &str) -> Result<Action, String> {
    let address = ip
        .trim()
        .parse::<IpAddr>()
        .map_err(|_| "请填写另一台设备的 IPv4 或 IPv6 地址")?;
    if address.is_unspecified() || address.is_loopback() || address.is_multicast() {
        return Err("请使用另一台设备的局域网地址".into());
    }
    let port = |s: &str| {
        s.trim()
            .parse::<u16>()
            .ok()
            .filter(|v| *v != 0)
            .ok_or("端口范围为 1 至 65535")
    };
    let (pair, session) = (port(pair)?, port(session)?);
    if pair == session {
        return Err("配对端口和连接端口需要不同".into());
    }
    Ok(Action::Add(address, pair, session))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
    Off,
}
impl Side {
    pub const ALL: [Self; 5] = [Self::Left, Self::Above, Self::Below, Self::Right, Self::Off];
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "左侧",
            Self::Right => "右侧",
            Self::Above => "上方",
            Self::Below => "下方",
            Self::Off => "停用",
        }
    }
}

pub fn monitor_side(plan: &DisplayPlan, id: &str) -> Side {
    match plan.routes.iter().find(|r| r.monitor == id).map(|r| r.side) {
        Some(DisplaySide::Left) => Side::Left,
        Some(DisplaySide::Right) => Side::Right,
        Some(DisplaySide::Above) => Side::Above,
        Some(DisplaySide::Below) => Side::Below,
        None => Side::Off,
    }
}

pub fn assign_monitor(mut plan: DisplayPlan, id: &str, side: Side) -> DisplayPlan {
    let side = match side {
        Side::Left => DisplaySide::Left,
        Side::Right => DisplaySide::Right,
        Side::Above => DisplaySide::Above,
        Side::Below => DisplaySide::Below,
        Side::Off => {
            plan.routes.retain(|r| r.monitor != id);
            return plan;
        }
    };
    if let Some(route) = plan.routes.iter_mut().find(|r| r.monitor == id) {
        route.side = side;
    } else {
        plan.routes.push(DisplayRoute {
            monitor: id.into(),
            side,
        });
    }
    plan
}

pub fn dual_plan(monitors: &[MonitorInfo], speed: u16, first: Side, second: Side) -> DisplayPlan {
    [first, second].into_iter().zip(monitors).fold(
        DisplayPlan {
            speed,
            routes: Vec::new(),
        },
        |plan, (side, m)| assign_monitor(plan, &m.id, side),
    )
}

pub fn swap_monitors(mut plan: DisplayPlan, a: &str, b: &str) -> DisplayPlan {
    for route in &mut plan.routes {
        if route.monitor == a {
            route.monitor = b.into()
        } else if route.monitor == b {
            route.monitor = a.into()
        }
    }
    plan
}

fn logical_display(id: &str, enabled: bool) -> LayoutDevice {
    LayoutDevice {
        device_id: id.into(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
        enabled,
    }
}

pub fn position(layout: &ScreenLayout, local: &str, peer: &str) -> Side {
    let find = |id: &str| layout.devices.iter().find(|d| d.enabled && d.device_id == id);
    let (Some(me), Some(other)) = (find(local), find(peer)) else {
        return Side::Off;
    };
    if other.x < me.x {
        Side::Left
    } else if other.x > me.x {
        Side::Right
    } else if other.y < me.y {
        Side::Above
    } else {
        Side::Below
    }
}

// Re-read the saved layout before each change. Never silently displace another screen.
fn placed(mut layout: ScreenLayout, local: &str, peer: &str, side: Side) -> Result<ScreenLayout, String> {
    if peer == local {
        return Err("本机屏幕不可移动".into());
    }
    if layout.devices.is_empty() {
        layout.devices.push(logical_display(local, true))
    }
    layout.validate()?;
    let me = layout
        .devices
        .iter()
        .find(|d| d.device_id == local && d.enabled)
        .cloned()
        .ok_or("未找到本机主屏")?;
    let mut target = layout
        .devices
        .iter()
        .find(|d| d.device_id == peer)
        .cloned()
        .unwrap_or_else(|| logical_display(peer, false));
    let (x, y) = (i64::from(me.x), i64::from(me.y));
    let (x, y) = match side {
        Side::Left => (x - i64::from(target.width), y),
        Side::Right => (x + i64::from(me.width), y),
        Side::Above => (x, y - i64::from(target.height)),
        Side::Below => (x, y + i64::from(me.height)),
        Side::Off => (i64::from(target.x), i64::from(target.y)),
    };
    target.enabled = side != Side::Off;
    target.x = i32::try_from(x).map_err(|_| "横坐标超出范围")?;
    target.y = i32::try_from(y).map_err(|_| "纵坐标超出范围")?;
    if let Some(old) = layout.devices.iter_mut().find(|d| d.device_id == peer) {
        *old = target
    } else {
        layout.devices.push(target)
    }
    layout.validate()?;
    Ok(layout)
}
pub fn active(t: &TransferInfo) -> bool {
    matches!(
        t.state,
        TransferState::Queued | TransferState::Transferring | TransferState::Preparing
    )
}

fn apply(ipc: &mut IpcClient, action: Action) -> io::Result<&'static str> {
    let result = match action {
        Action::Start => "已连接 FreeSync 后台",
        Action::Refresh => "已刷新设备状态",
        Action::Pause(paused) => {
            ipc.set_sharing_paused(paused)?;
            if paused {
                "已暂停共享，设备信任关系已保留"
            } else {
                "已恢复共享"
            }
        }
        Action::Add(ip, pair, session) => {
            ipc.add_manual_device(&ip.to_string(), pair, session)?;
            "已添加设备，请核对名称后配对"
        }
        Action::Pair(id) => {
            ipc.start_pairing(&id)?;
            "已请求配对，请核对两台电脑上的比较码"
        }
        Action::Decide(id, yes) => {
            ipc.decide_pairing(&id, yes)?;
            if yes {
                "已确认，等待双方完成配对"
            } else {
                "已拒绝配对"
            }
        }
        Action::Revoke(id) => {
            ipc.revoke_device(&id)?;
            "已撤销信任"
        }
        Action::Connect(id) => {
            ipc.connect_device(&id)?;
            "已请求连接"
        }
        Action::Displays(id, plan) => {
            let reset = plan.is_none();
            ipc.set_display_plan(id, plan)?;
            if reset {
                "已恢复主控端的单屏布局"
            } else {
                "显示器布局和指针速度已保存"
            }
        }
        Action::Place(id, side) => {
            let (_, _, local) = ipc.get_status_info()?;
            if side != Side::Off && !ipc.list_sessions()?.iter().any(|s| s.device_id == id) {
                return Err(io::Error::other("设备已离线，请重新连接后移动屏幕"));
            }
            let layout = placed(ipc.get_layout()?, &local, &id, side).map_err(io::Error::other)?;
            ipc.set_layout(layout)?;
            "主屏布局已保存"
        }
        Action::Clipboard(session, offer) => {
            ipc.paste_clipboard_offer(&session, &offer)?;
            "已请求内容，就绪后可在目标应用粘贴"
        }
        Action::Receive(session, offer) => {
            ipc.paste_file_offer(&session, &offer)?;
            "已请求接收文件"
        }
        Action::Send { session, path } => {
            if !ipc.list_sessions()?.iter().any(|s| s.session_id == session) {
                return Err(io::Error::other("接收设备已断开，请重新选择"));
            }
            if !path.is_absolute() || !path.is_file() {
                return Err(io::Error::other("找不到待发送的文件"));
            }
            ipc.send_file(
                &session,
                path.to_str()
                    .ok_or_else(|| io::Error::other("无法识别文件路径"))?,
            )?;
            "已加入发送队列，可在任务中心跟踪进度"
        }
        Action::Cancel(session, transfer, direction) => {
            ipc.cancel_transfer(&session, &transfer, direction)?;
            "已请求取消传输"
        }
    };
    Ok(result)
}

pub struct Update {
    pub state: Result<Snapshot, String>,
    pub reply: Option<Result<&'static str, String>>,
}
fn connection_message(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "未找到服务。请检查 freesyncd.exe 与 Drydock 是否在同一目录".into(),
        io::ErrorKind::ConnectionRefused => "后台已离线，请尝试重新连接".into(),
        io::ErrorKind::InvalidData => "后台版本不兼容，请使用同一版本的完整安装包".into(),
        io::ErrorKind::PermissionDenied => "后台拒绝了连接，请确认使用同一 Windows 用户".into(),
        _ => error.to_string(),
    }
}

fn exchange(mut client: Option<IpcClient>, command: Option<Action>) -> (Option<IpcClient>, Update) {
    let starting = matches!(command, Some(Action::Start));
    let connected = match client.take() {
        Some(client) if !starting => Ok(client),
        _ if starting => freesync_ipc::service::connect_or_start(CLIENT),
        _ => IpcClient::connect(CLIENT),
    };
    let mut ipc = match connected {
        Ok(ipc) => ipc,
        Err(e) => {
            let absent = e.kind() == io::ErrorKind::NotFound;
            let message = if absent && !starting {
                "协同服务尚未运行，请先在「我的设备」中启动。".to_owned()
            } else {
                connection_message(e)
            };
            let reply = command.map(|_| Err(message.clone()));
            return (
                None,
                Update {
                    state: if absent {
                        Ok(Snapshot::default())
                    } else {
                        Err(message)
                    },
                    reply,
                },
            );
        }
    };
    // Never retry writes automatically. A disconnect may follow a successful operation.
    let reply = command.map(|cmd| apply(&mut ipc, cmd).map_err(|e| e.to_string()));
    let state = Snapshot::read(&mut ipc).map_err(connection_message);
    (state.is_ok().then_some(ipc), Update { state, reply })
}

// One regular action plus a reserved slot for a pause from the tray or window.
pub const COMMAND_CAPACITY: usize = 2;
pub fn worker(handle: &tokio::runtime::Handle) -> (mpsc::Sender<Action>, mpsc::Receiver<Update>) {
    let (tx, mut commands) = mpsc::channel(COMMAND_CAPACITY);
    let (events, rx) = mpsc::channel(2);
    handle.spawn(async move {
        let mut client = None;
        let mut wait = Duration::ZERO;
        loop {
            let command = match tokio::time::timeout(wait, commands.recv()).await {
                Ok(Some(action)) => Some(action),
                Ok(None) => break,
                Err(_) => None,
            };
            let requested = command.is_some();
            let task = tokio::task::spawn_blocking(move || exchange(client, command));
            let (next, update) = match task.await {
                Ok(out) => out,
                Err(_) => (
                    None,
                    Update {
                        state: Err("协同后台请求中断".into()),
                        reply: requested.then(|| Err("请求中断，请刷新状态".into())),
                    },
                ),
            };
            wait = if next.is_none() {
                Duration::from_secs(5)
            } else if update
                .state
                .as_ref()
                .is_ok_and(|s| s.transfers.iter().any(active))
            {
                Duration::from_millis(550)
            } else {
                Duration::from_millis(1800)
            };
            client = next;
            if events.send(update).await.is_err() {
                break;
            }
        }
    });
    (tx, rx)
}

#[cfg(test)]
#[path = "sync_ipc_tests.rs"]
mod ipc_checks;

#[cfg(test)]
mod tests {
    use super::{Action, Side, manual_device, placed, position};
    use freesync_ipc::ScreenLayout;
    #[test]
    fn dual_placement_swap_and_disable_preserve_monitor_identity_and_speed() {
        use super::{MonitorInfo, assign_monitor, dual_plan, monitor_side, swap_monitors};
        let monitors = ["DISPLAY2", "DISPLAY1"].map(|id| MonitorInfo {
            id: id.into(),
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            primary: id == "DISPLAY2",
        });
        let mut plan = dual_plan(&monitors, 150, Side::Left, Side::Right);
        assert_eq!(monitor_side(&plan, "DISPLAY1"), Side::Right);
        plan = assign_monitor(plan, "DISPLAY1", Side::Left);
        assert_eq!(plan.routes.len(), 2);
        plan = swap_monitors(plan, "DISPLAY1", "DISPLAY2");
        assert_eq!(plan.routes[0].monitor, "DISPLAY1");
        plan = assign_monitor(plan, "DISPLAY2", Side::Off);
        assert_eq!(plan.routes.len(), 1);
        assert_eq!(plan.speed, 150);
        assert_eq!(monitor_side(&plan, "DISPLAY2"), Side::Off);
    }

    #[test]
    fn placing_four_neighbors_is_reversible_and_valid() {
        let mut layout = ScreenLayout::default();
        for (index, side) in Side::ALL.into_iter().take(4).enumerate() {
            let key = index.to_string();
            layout = placed(layout, "me", &key, side).unwrap();
            assert_eq!(position(&layout, "me", &key), side);
            layout.validate().unwrap();
        }
        assert!(placed(layout.clone(), "me", "fifth", Side::Left).is_err());
        assert!(placed(layout.clone(), "me", "me", Side::Off).is_err());
        let layout = placed(layout, "me", "0", Side::Off).unwrap();
        assert_eq!(position(&layout, "me", "0"), Side::Off);
        assert!(placed(layout, "me", "fifth", Side::Left).is_ok());
    }
    #[test]
    fn placement_preserves_sizes_and_rejects_overflow() {
        let mut layout = placed(ScreenLayout::default(), "a", "b", Side::Left).unwrap();
        layout.devices[1].width = 880;
        let mut layout = placed(layout, "a", "b", Side::Left).unwrap();
        assert_eq!(layout.devices[1].x, -880);
        layout.devices[0].x = i32::MIN;
        assert!(placed(layout, "a", "b", Side::Left).is_err());
    }
    #[test]
    fn manual_entry_rejects_bad_addresses_and_ports() {
        assert!(matches!(
            manual_device(" 192.168.1.7 ", "24800", "24801"),
            Ok(Action::Add(_, 24800, 24801))
        ));
        assert!(manual_device("fe80::2", "2345", "9876").is_ok());
        for input in ["", "127.0.0.1", "0.0.0.0", "invalid"] {
            assert!(manual_device(input, "1", "2").is_err());
        }
        for port in ["", "0", "2", "65536"] {
            assert!(manual_device("10.0.0.2", port, "2").is_err());
        }
    }
}
