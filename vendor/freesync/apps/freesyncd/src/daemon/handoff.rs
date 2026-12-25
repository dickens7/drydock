use super::*;
use freesync_protocol::{
    DisplayPlan, DisplaySide, InputCoordinateSpace, LayoutDevice, MonitorInfo,
};
use std::sync::{atomic::Ordering, mpsc::TryRecvError};

// Count movement samples only. Diagnostics never retain keys, buttons or cursor positions.
struct MotionDiagnostics {
    reported_at: Instant,
    samples: u64,
    moving: u64,
}

impl Default for MotionDiagnostics {
    fn default() -> Self {
        Self {
            reported_at: Instant::now(),
            samples: 0,
            moving: 0,
        }
    }
}

impl MotionDiagnostics {
    fn sample(&mut self, moving: bool, side: &'static str) {
        self.samples += 1;
        self.moving += u64::from(moving);
        if self.reported_at.elapsed() >= Duration::from_secs(1) {
            tracing::debug!(
                side,
                samples = self.samples,
                moving = self.moving,
                "handoff motion samples"
            );
            self.reported_at = Instant::now();
            self.samples = 0;
            self.moving = 0;
        }
    }
}

/// Remember releases, not keystroke history. Auto-repeat produces a single release.
#[derive(Default)]
struct Held(Vec<InputMessage>);

impl Held {
    fn observe(&mut self, event: &InputMessage) {
        let (release, down) = match event {
            InputMessage::Key { key, pressed } => (
                InputMessage::Key {
                    key: key.clone(),
                    pressed: false,
                },
                *pressed,
            ),
            InputMessage::MouseButton { button, pressed } => (
                InputMessage::MouseButton {
                    button: button.clone(),
                    pressed: false,
                },
                *pressed,
            ),
            InputMessage::MouseMove { .. }
            | InputMessage::DisplayMove { .. }
            | InputMessage::Scroll { .. } => return,
        };
        self.0.retain(|existing| existing != &release);
        if down {
            self.0.push(release);
        }
    }
}

/// A session owns its injected keys. Dropping it also covers cancellation of
/// the session task and a transport failure before the sender could let go.
pub(super) struct Injected<'a> {
    core: &'a FreeSyncCore,
    held: Held,
    consuming_v: bool,
    monitors: Vec<MonitorInfo>,
    selected: Option<String>,
    stale: bool,
    primary: Option<(Instant, (i32, i32, u32, u32))>,
    motion: MotionDiagnostics,
}

impl<'a> Injected<'a> {
    pub(super) fn new(core: &'a FreeSyncCore) -> Self {
        Self {
            core,
            held: Held::default(),
            consuming_v: false,
            monitors: Vec::new(),
            selected: None,
            stale: false,
            primary: None,
            motion: MotionDiagnostics::default(),
        }
    }

    pub(super) fn set_monitors(&mut self, monitors: Vec<MonitorInfo>) {
        if let Some(id) = &self.selected {
            let old = self.monitors.iter().find(|m| &m.id == id);
            if old != monitors.iter().find(|m| &m.id == id) {
                self.stale = true;
            }
        }
        self.monitors = monitors;
    }

    fn primary_bounds(&mut self) -> Result<(i32, i32, u32, u32), String> {
        if let Some((time, bounds)) = self.primary
            && time.elapsed() < Duration::from_millis(500)
        {
            return Ok(bounds);
        }
        let bounds = self.core.screen_bounds().map_err(|e| e.to_string())?;
        self.primary = Some((Instant::now(), bounds));
        Ok(bounds)
    }

    pub(super) fn receive(
        &mut self,
        frame: SessionFrame,
        offers: &FileOfferStore,
        session_id: &str,
    ) -> Result<Option<ClipboardOfferInfo>, String> {
        let Ok(BusinessMessage::Input(message)) = serde_json::from_slice(&frame.payload) else {
            return Err("invalid input frame".into());
        };
        if frame.message_type != 1 {
            return Err("unsupported input message".into());
        }
        // Never click at the previous location after a display disappeared.
        // Still let releases through so a held modifier or button cannot stick.
        if self.stale
            && matches!(
                &message,
                InputMessage::MouseButton { pressed: true, .. }
                    | InputMessage::Key { pressed: true, .. }
                    | InputMessage::Scroll { .. }
            )
        {
            return Ok(None);
        }
        // A remote shortcut belongs to the authenticated sender. Resolving it
        // through a global OS hook would lose the session identity.
        if let InputMessage::Key { key, pressed } = &message
            && key.eq_ignore_ascii_case("v")
        {
            if self.consuming_v {
                self.consuming_v = *pressed;
                return Ok(None);
            }
            let held_key = |name: &str| {
                self.held.0.iter().any(|input|matches!(input,InputMessage::Key{key,..} if key.eq_ignore_ascii_case(name)))
            };
            if *pressed && held_key("Control") && !held_key("Alt") && !held_key("Shift") {
                let remote = offers.remote();
                if let Some(offer) = remote
                    .shortcut_offer()
                    .filter(|o| o.session_id == session_id)
                    .cloned()
                {
                    self.consuming_v = true;
                    return Ok(Some(offer));
                }
            }
        }
        let event = match &message {
            InputMessage::DisplayMove {
                monitor,
                x,
                y,
                coordinate_space,
            } => {
                let Some(m) = self.monitors.iter().find(|m| m.id == *monitor) else {
                    self.stale = true;
                    return Ok(None);
                };
                self.selected = Some(monitor.clone());
                self.stale = false;
                InputEvent::MouseMove(map_handoff_cursor(
                    (*x, *y),
                    *coordinate_space,
                    (m.x, m.y, m.width, m.height),
                )?)
            }
            InputMessage::MouseMove {
                x,
                y,
                coordinate_space,
            } => {
                self.selected = None;
                self.stale = false;
                if let Some(space) = coordinate_space {
                    InputEvent::MouseMove(map_handoff_cursor(
                        (*x, *y),
                        *space,
                        self.primary_bounds()?,
                    )?)
                } else {
                    InputEvent::MouseMove(MouseMoveEvent { x: *x, y: *y })
                }
            }
            _ => map_input_message(message.clone())?,
        };
        match self.core.inject_input(event) {
            Ok(()) => {}
            Err(freesync_platform::PlatformError::UnmappedKey) => {
                // Peer keymaps can differ. Do not track a key that never went down.
                return Ok(None);
            }
            Err(error) => return Err(error.to_string()),
        }
        if matches!(
            message,
            InputMessage::MouseMove { .. } | InputMessage::DisplayMove { .. }
        ) {
            self.motion.sample(true, "receiver");
        }
        self.held.observe(&message);
        Ok(None)
    }
}

fn map_remote_cursor(
    cursor: (i32, i32),
    space: InputCoordinateSpace,
    bounds: (i32, i32, u32, u32),
) -> Result<MouseMoveEvent, String> {
    let (sx, sy, width, height) = bounds;
    if !(16..=65_536).contains(&space.width)
        || !(16..=65_536).contains(&space.height)
        || width == 0
        || height == 0
        || i64::from(sx) + i64::from(width) - 1 > i64::from(i32::MAX)
        || i64::from(sy) + i64::from(height) - 1 > i64::from(i32::MAX)
    {
        return Err("input coordinate space is invalid".into());
    }
    let map = |value: i32, logical: u32, origin: i32, native: u32| {
        let offset = i64::from(value).clamp(0, i64::from(logical) - 1);
        // Preserve both endpoints and native origin, including displays whose
        // native coordinate unit is a point instead of a physical pixel.
        (i64::from(origin) + offset * (i64::from(native) - 1) / (i64::from(logical) - 1)) as i32
    };
    Ok(MouseMoveEvent {
        x: map(cursor.0, space.width, sx, width),
        y: map(cursor.1, space.height, sy, height),
    })
}

fn map_handoff_cursor(
    cursor: (i32, i32),
    space: InputCoordinateSpace,
    bounds: (i32, i32, u32, u32),
) -> Result<MouseMoveEvent, String> {
    let mapped = map_remote_cursor(cursor, space, bounds)?;
    let interior = |value: i32, origin: i32, extent: u32| {
        let first = i64::from(origin);
        let last = first + i64::from(extent) - 1;
        let inset = 3.min((last - first) / 2);
        i64::from(value).clamp(first + inset, last - inset) as i32
    };
    // Layout pixels can shrink below the receiver's edge trigger after scaling.
    // Keep the guard in native coordinates so only the source decides when the
    // handoff returns. Tiny displays retain the largest symmetric interior.
    Ok(MouseMoveEvent {
        x: interior(mapped.x, bounds.0, bounds.2),
        y: interior(mapped.y, bounds.1, bounds.3),
    })
}

impl Drop for Injected<'_> {
    fn drop(&mut self) {
        for release in self.held.0.drain(..).rev() {
            if let Ok(event) = map_input_message(release) {
                let _ = self.core.inject_input(event);
            }
        }
    }
}

fn outbound(event: InputEvent) -> InputMessage {
    match event {
        InputEvent::Key(KeyEvent { key, pressed }) => InputMessage::Key { key, pressed },
        InputEvent::MouseButton(MouseButtonEvent { button, pressed }) => {
            InputMessage::MouseButton {
                pressed,
                button: match button {
                    MouseButton::Left => MouseButtonMessage::Left,
                    MouseButton::Right => MouseButtonMessage::Right,
                    MouseButton::Middle => MouseButtonMessage::Middle,
                    MouseButton::Other(n) => MouseButtonMessage::Other(n),
                },
            }
        }
        InputEvent::MouseMove(MouseMoveEvent { x, y }) => InputMessage::MouseMove {
            x,
            y,
            coordinate_space: None,
        },
        InputEvent::Scroll(event) => InputMessage::Scroll {
            delta_x: event.delta_x,
            delta_y: event.delta_y,
            unit: match event.unit {
                freesync_platform::ScrollUnit::Wheel => freesync_protocol::ScrollUnit::Wheel,
                freesync_platform::ScrollUnit::Pixels => freesync_protocol::ScrollUnit::Pixels,
            },
        },
    }
}

/// One logical edge per side. Each panel retains a full coordinate space,
/// even when only a fraction of the Mac edge is allocated to its entry.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DisplayGroup {
    target: LayoutDevice,
    monitors: Vec<String>,
    speed: u16,
}

fn expand_layout(
    screen: &mut ScreenLayout,
    local_id: &str,
    plans: &HashMap<String, DisplayPlan>,
) -> Vec<DisplayGroup> {
    let Some(local) = screen
        .devices
        .iter()
        .find(|d| d.enabled && d.device_id == local_id)
        .cloned()
    else {
        return Vec::new();
    };
    let mut groups = Vec::new();
    screen.devices.retain(|d| {
        if d.device_id == local_id || !d.enabled {
            return true;
        }
        let Some(plan) = plans.get(&d.device_id) else {
            return true;
        };
        for side in [
            DisplaySide::Left,
            DisplaySide::Right,
            DisplaySide::Above,
            DisplaySide::Below,
        ] {
            let monitors: Vec<_> = plan
                .routes
                .iter()
                .filter(|r| r.side == side)
                .map(|r| r.monitor.clone())
                .collect();
            if monitors.is_empty() {
                continue;
            }
            let (dx, dy) = match side {
                DisplaySide::Left => (-(local.width as i32), 0),
                DisplaySide::Right => (local.width as i32, 0),
                DisplaySide::Above => (0, -(local.height as i32)),
                DisplaySide::Below => (0, local.height as i32),
            };
            let (Some(x), Some(y)) = (local.x.checked_add(dx), local.y.checked_add(dy)) else {
                continue;
            };
            let target = LayoutDevice {
                device_id: d.device_id.clone(),
                x,
                y,
                width: local.width,
                height: local.height,
                enabled: true,
            };
            groups.push(DisplayGroup {
                target,
                monitors,
                speed: plan.speed,
            });
        }
        false
    });
    screen
        .devices
        .extend(groups.iter().map(|g| g.target.clone()));
    groups
}

fn group_scale(group: Option<&DisplayGroup>, direction: EdgeDirection) -> (i32, i32) {
    let count = group.map_or(1, |g| g.monitors.len() as i32);
    match direction {
        EdgeDirection::Left | EdgeDirection::Right => (1, count),
        EdgeDirection::Up | EdgeDirection::Down => (count, 1),
    }
}

fn entry_position(
    group: Option<&DisplayGroup>,
    direction: EdgeDirection,
    (x, y): (i32, i32),
) -> (i32, i32) {
    let scale = group_scale(group, direction);
    (x * scale.0, y * scale.1)
}

fn pointer_message(
    target: &LayoutDevice,
    group: Option<&DisplayGroup>,
    (x, y): (i32, i32),
) -> InputMessage {
    let (w, h) = (target.width as i32, target.height as i32);
    let space = InputCoordinateSpace {
        width: target.width,
        height: target.height,
    };
    if let Some(group) = group {
        // Only the tangent axis spans more than one monitor.
        let index = (x / w + y / h) as usize;
        InputMessage::DisplayMove {
            monitor: group.monitors[index].clone(),
            x: x % w,
            y: y % h,
            coordinate_space: space,
        }
    } else {
        InputMessage::MouseMove {
            x: x.clamp(3, w - 4),
            y: y.clamp(3, h - 4),
            coordinate_space: Some(space),
        }
    }
}

struct Active {
    source: LayoutDevice,
    target: LayoutDevice,
    group: Option<DisplayGroup>,
    sender: mpsc::Sender<SessionCommand>,
    direction: EdgeDirection,
    held: Held,
    anchor: (i32, i32),
    remote: (i32, i32),
    motion_remainder: (i64, i64),
    context: u64,
    bounds: (i32, i32, u32, u32),
    motion: MotionDiagnostics,
}

fn step_axis(direction: EdgeDirection, prev: i32, delta: i32, extent: i32) -> Option<i32> {
    let value = prev.saturating_add(delta).clamp(0, extent - 1);
    match direction {
        EdgeDirection::Right | EdgeDirection::Down if value == 0 => None,
        EdgeDirection::Left | EdgeDirection::Up if value == extent - 1 => None,
        _ => Some(value),
    }
}

impl Active {
    // A speed adjustment is safe mid-drag. Changing the monitor under a
    // held button or remapping the seam must instead end the handoff.
    fn refresh_group(&mut self, groups: &[DisplayGroup]) -> bool {
        let next = groups.iter().find(|g| g.target == self.target);
        match (&mut self.group, next) {
            (None, None) => true,
            (Some(current), Some(next)) if current.monitors == next.monitors => {
                current.speed = next.speed;
                true
            }
            _ => false,
        }
    }

    fn send(&mut self, message: InputMessage) -> bool {
        // Both Command and Control map to the same logical modifier. Avoid
        // duplicate downs and orphan ups without suppressing text auto-repeat.
        if let InputMessage::Key { key, pressed } = &message
            && matches!(
                key.as_str(),
                "Control" | "Alt" | "Shift" | "Meta" | "Command"
            )
            && *pressed
                == self
                    .held
                    .0
                    .iter()
                    .any(|release| matches!(release,InputMessage::Key{key:k,..} if k==key))
        {
            return true;
        }
        let Ok(permit) = self.sender.try_reserve() else {
            warn!("handoff input queue unavailable; returning control");
            return false;
        };
        self.held.observe(&message);
        permit.send(SessionCommand::Input(message));
        true
    }

    fn advance(&mut self, core: &FreeSyncCore, cursor: (i32, i32)) -> bool {
        let raw_dx = cursor.0.saturating_sub(self.anchor.0);
        let raw_dy = cursor.1.saturating_sub(self.anchor.1);
        self.motion.sample((raw_dx, raw_dy) != (0, 0), "source");
        if (raw_dx, raw_dy) == (0, 0) {
            return true;
        }
        if !self.move_by((raw_dx, raw_dy), false) || !self.send_position() {
            return false;
        }
        if let Err(error) = core.warp_cursor(self.anchor.0, self.anchor.1) {
            warn!(%error, "handoff cursor recenter failed");
            return false;
        }
        true
    }

    fn send_position(&mut self) -> bool {
        self.send(pointer_message(
            &self.target,
            self.group.as_ref(),
            self.remote,
        ))
    }

    fn move_by(&mut self, (raw_dx, raw_dy): (i32, i32), relative: bool) -> bool {
        // Apply gain per physical sample before batching. A slow 1-unit nudge
        // stays precise. Fast strokes ramp continuously to 2.8x at 13 units.
        let magnitude = raw_dx.unsigned_abs().max(raw_dy.unsigned_abs());
        let curve = if relative {
            100 + 15 * magnitude.saturating_sub(1).min(12)
        } else {
            100
        };
        let gain = curve * self.group.as_ref().map_or(100, |g| u32::from(g.speed));
        let dx = scaled_motion(
            raw_dx,
            self.target.width,
            self.bounds.2,
            gain,
            &mut self.motion_remainder.0,
        );
        let dy = scaled_motion(
            raw_dy,
            self.target.height,
            self.bounds.3,
            gain,
            &mut self.motion_remainder.1,
        );
        let scale = group_scale(self.group.as_ref(), self.direction);
        let (w, h) = (
            self.target.width as i32 * scale.0,
            self.target.height as i32 * scale.1,
        );
        let (x, y) = match self.direction {
            EdgeDirection::Left | EdgeDirection::Right => {
                let y = self.remote.1.saturating_add(dy).clamp(0, h - 1);
                let Some(x) = step_axis(self.direction, self.remote.0, dx, w) else {
                    self.remote.1 = y;
                    info!("handoff return boundary reached");
                    return false;
                };
                (x, y)
            }
            EdgeDirection::Up | EdgeDirection::Down => {
                let x = self.remote.0.saturating_add(dx).clamp(0, w - 1);
                let Some(y) = step_axis(self.direction, self.remote.1, dy, h) else {
                    self.remote.0 = x;
                    info!("handoff return boundary reached");
                    return false;
                };
                (x, y)
            }
        };
        // Only guard the injected pixel. Logical motion must accumulate even
        // when the user moves back across the guard a single pixel at a time.
        self.remote = (x, y);
        true
    }

    // Coalesce consecutive motion only. Flush before every click, drag,
    // scroll or key transition and preserve the original input order.
    fn drain(
        &mut self,
        events: &std::sync::mpsc::Receiver<InputEvent>,
        relative: bool,
    ) -> Result<bool, TryRecvError> {
        let mut dirty = false;
        for _ in 0..128 {
            match events.try_recv() {
                Ok(InputEvent::MouseMove(MouseMoveEvent { x, y })) if relative => {
                    self.motion.sample((x, y) != (0, 0), "source");
                    let previous = self.remote;
                    if !self.move_by((x, y), true) {
                        return Ok(false);
                    }
                    dirty |= self.remote != previous;
                }
                Ok(event) => {
                    if dirty && !self.send_position() {
                        return Ok(false);
                    }
                    dirty = false;
                    if !self.send(outbound(event)) {
                        return Ok(false);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(error) => return Err(error),
            }
        }
        Ok(!dirty || self.send_position())
    }

    fn return_cursor(&self, bounds: (i32, i32, u32, u32)) -> (i32, i32) {
        let (sx, sy, width, height) = bounds;
        let map = |value: i64, origin: i32, logical: u32, physical_origin: i32, physical: u32| {
            let offset = (value - i64::from(origin)).clamp(0, i64::from(logical) - 1);
            let pixel = offset * i64::from(physical) / i64::from(logical);
            physical_origin.saturating_add(pixel as i32)
        };
        let scale = group_scale(self.group.as_ref(), self.direction);
        match self.direction {
            EdgeDirection::Left | EdgeDirection::Right => (
                local_edge_anchor(sx, width, self.direction),
                map(
                    i64::from(self.target.y) + i64::from(self.remote.1 / scale.1),
                    self.source.y,
                    self.source.height,
                    sy,
                    height,
                ),
            ),
            EdgeDirection::Up | EdgeDirection::Down => (
                map(
                    i64::from(self.target.x) + i64::from(self.remote.0 / scale.0),
                    self.source.x,
                    self.source.width,
                    sx,
                    width,
                ),
                local_edge_anchor(sy, height, self.direction),
            ),
        }
    }

    async fn finish(self) {
        for release in self.held.0.into_iter().rev() {
            if self
                .sender
                .send(SessionCommand::Input(release))
                .await
                .is_err()
            {
                break;
            }
        }
    }
}

fn scaled_motion(delta: i32, logical: u32, native: u32, gain: u32, remainder: &mut i64) -> i32 {
    let numerator =
        i128::from(delta) * i128::from(logical) * i128::from(gain) + i128::from(*remainder);
    let denominator = i128::from(native.max(1)) * 10_000;
    *remainder = (numerator % denominator) as i64;
    (numerator / denominator).clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
}

fn select_target<'a>(
    layout: &'a ScreenLayout,
    local_id: &str,
    bounds: (i32, i32, u32, u32),
    cursor: (i32, i32),
) -> Option<(EdgeDirection, &'a LayoutDevice, (i32, i32))> {
    let (sx, sy, width, height) = bounds;
    let local = layout.devices.iter().find(|d| d.device_id == local_id)?;
    if !local.enabled
        || width < 20
        || height < 20
        || width > i32::MAX as u32
        || height > i32::MAX as u32
        || !(16..=65_536).contains(&local.width)
        || !(16..=65_536).contains(&local.height)
        || !(0..i64::from(width)).contains(&(i64::from(cursor.0) - i64::from(sx)))
        || !(0..i64::from(height)).contains(&(i64::from(cursor.1) - i64::from(sy)))
    {
        return None;
    }
    let x = i64::from(local.x)
        + (i64::from(cursor.0) - i64::from(sx)) * i64::from(local.width) / i64::from(width);
    let y = i64::from(local.y)
        + (i64::from(cursor.1) - i64::from(sy)) * i64::from(local.height) / i64::from(height);
    let edges = [
        (
            EdgeDirection::Right,
            cursor.0 >= sx.saturating_add(width as i32 - 2),
        ),
        (EdgeDirection::Left, cursor.0 <= sx.saturating_add(1)),
        (
            EdgeDirection::Down,
            cursor.1 >= sy.saturating_add(height as i32 - 2),
        ),
        (EdgeDirection::Up, cursor.1 <= sy.saturating_add(1)),
    ];
    let mut selected = None;
    for (direction, at_edge) in edges {
        if !at_edge {
            continue;
        }
        for device in layout.devices.iter().filter(|d| {
            d.enabled
                && d.device_id != local_id
                && (16..=65_536).contains(&d.width)
                && (16..=65_536).contains(&d.height)
        }) {
            let entry = match direction {
                EdgeDirection::Right | EdgeDirection::Left => {
                    let aligned = match direction {
                        EdgeDirection::Right => {
                            i64::from(device.x) == i64::from(local.x) + i64::from(local.width)
                        }
                        _ => i64::from(device.x) + i64::from(device.width) == i64::from(local.x),
                    };
                    if !aligned
                        || !(i64::from(device.y)..i64::from(device.y) + i64::from(device.height))
                            .contains(&y)
                    {
                        continue;
                    }
                    (
                        if matches!(direction, EdgeDirection::Right) {
                            8
                        } else {
                            device.width as i32 - 8
                        },
                        (y - i64::from(device.y)) as i32,
                    )
                }
                EdgeDirection::Down | EdgeDirection::Up => {
                    let aligned = match direction {
                        EdgeDirection::Down => {
                            i64::from(device.y) == i64::from(local.y) + i64::from(local.height)
                        }
                        _ => i64::from(device.y) + i64::from(device.height) == i64::from(local.y),
                    };
                    if !aligned
                        || !(i64::from(device.x)..i64::from(device.x) + i64::from(device.width))
                            .contains(&x)
                    {
                        continue;
                    }
                    (
                        (x - i64::from(device.x)) as i32,
                        if matches!(direction, EdgeDirection::Down) {
                            8
                        } else {
                            device.height as i32 - 8
                        },
                    )
                }
            };
            // A corner or overlapping edge must not choose a peer arbitrarily.
            if selected.is_some() {
                return None;
            }
            selected = Some((direction, device, entry));
        }
    }
    selected
}

impl SessionRegistry {
    fn input_sender(&self, device: &str) -> Option<mpsc::Sender<SessionCommand>> {
        let all = self
            .sessions
            .lock()
            .expect("session registry mutex poisoned");
        let mut matching = all.values().filter(|entry| entry.info.device_id == device);
        let first = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        Some(first.commands.clone())
    }
}

pub(super) async fn run_edge_switcher(
    core: Arc<FreeSyncCore>,
    sessions: Arc<SessionRegistry>,
    layout: Arc<Mutex<ScreenLayout>>,
    local_device_id: String,
) {
    let relative = core.relative_handoff();
    let mut ticker = tokio::time::interval(Duration::from_millis(if relative { 8 } else { 16 }));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut listener = None;
    let mut active: Option<Active> = None;
    let mut needs_interior = false;
    let mut last: Option<Instant> = None;
    let mut last_start_warning: Option<Instant> = None;
    loop {
        ticker.tick().await;
        let mut screen = layout.lock().expect("screen layout mutex poisoned").clone();
        let plans = sessions
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter_map(|entry| {
                entry
                    .remote_plan
                    .as_ref()
                    .map(|p| (entry.info.device_id.clone(), p.clone()))
            })
            .collect::<HashMap<_, _>>();
        let groups = expand_layout(&mut screen, &local_device_id, &plans);
        if active.is_none()
            && !screen.devices.iter().any(|d| {
                d.enabled
                    && d.device_id != local_device_id
                    && sessions.input_sender(&d.device_id).is_some()
            })
        {
            listener = None;
            core.set_input_capture_status(
                false,
                if sessions.is_paused() {
                    "共享已暂停，恢复后自动启用键鼠监听"
                } else {
                    "连接设备并保存布局后启用键鼠监听"
                },
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        if listener.is_none() {
            match core.start_handoff_listener() {
                Ok(pair) => {
                    core.set_input_capture_status(true, "键鼠监听已就绪");
                    listener = Some(pair);
                }
                Err(error) => {
                    core.set_input_capture_status(false, format!("键鼠监听不可用 · {error}"));
                    warn!(%error,"edge handoff input listener unavailable");
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    continue;
                }
            }
        }
        let (events, enabled) = listener.as_ref().expect("listener initialized");
        let geometry = core.screen_bounds().and_then(|bounds| {
            if relative && let Some(current) = &active {
                Ok((bounds, current.anchor))
            } else {
                core.cursor_position().map(|pos| (bounds, pos))
            }
        });
        if let Some(current) = active.as_mut() {
            let listener_enabled = enabled.load(Ordering::Acquire);
            let geometry_matches = geometry
                .as_ref()
                .is_ok_and(|(bounds, _)| *bounds == current.bounds);
            // Preserve fail-open short-circuiting. Querying the Windows helper
            // after capture or geometry fails could delay remote key releases.
            let context_matches = (listener_enabled && geometry_matches).then(|| {
                core.platform().input.handoff_context().ok().flatten() == Some(current.context)
            });
            let same_desktop = context_matches == Some(true);
            let layout_matches = screen.devices.contains(&current.target)
                && screen.devices.contains(&current.source)
                && current.refresh_group(&groups);
            let session_matches = sessions
                .input_sender(&current.target.device_id)
                .is_some_and(|sender| sender.same_channel(&current.sender));
            let mut keep = same_desktop
                && layout_matches
                && session_matches
                && geometry
                    .as_ref()
                    .is_ok_and(|(_, cursor)| relative || current.advance(&core, *cursor));
            let mut listener_disconnected = false;
            if keep {
                match current.drain(events, relative) {
                    Ok(continued) => keep = continued,
                    Err(_) => {
                        core.set_input_capture_status(false, "键鼠监听已断开，正在重新启动");
                        listener_disconnected = true;
                        keep = false;
                    }
                }
            }
            if !keep {
                info!(
                    peer = %current.target.device_id,
                    listener_enabled, geometry_matches, ?context_matches,
                    layout_matches, session_matches, listener_disconnected,
                    "edge handoff ended"
                );
                enabled.store(false, Ordering::Release);
                let previous = active.take().expect("active handoff");
                needs_interior = !same_desktop;
                if same_desktop && let Ok((bounds, _)) = geometry {
                    let (x, y) = previous.return_cursor(bounds);
                    let _ = core.warp_cursor(x, y);
                }
                previous.finish().await;
                if listener_disconnected {
                    listener = None;
                }
                last = Some(Instant::now());
            }
            continue;
        }
        if last.is_some_and(|when| when.elapsed() < Duration::from_millis(90)) {
            continue;
        }
        let Ok((bounds, cursor)) = geometry else {
            continue;
        };
        if needs_interior {
            let x = cursor.0.saturating_sub(bounds.0);
            let y = cursor.1.saturating_sub(bounds.1);
            needs_interior =
                !(8..bounds.2 as i32 - 7).contains(&x) || !(8..bounds.3 as i32 - 7).contains(&y);
            continue;
        }
        let Some((direction, target, (x, y))) =
            select_target(&screen, &local_device_id, bounds, cursor)
        else {
            continue;
        };
        let Some(sender) = sessions.input_sender(&target.device_id) else {
            continue;
        };
        let Ok(Some(context)) = core.platform().input.handoff_context() else {
            needs_interior = true;
            continue;
        };
        if !core.platform().input.can_start_handoff() {
            needs_interior = true;
            continue;
        }
        // A previous handoff must never leave events for the next peer.
        while events.try_recv().is_ok() {}
        if matches!(events.try_recv(), Err(TryRecvError::Disconnected)) {
            core.set_input_capture_status(false, "键鼠监听已断开，正在重新启动");
            listener = None;
            continue;
        }
        let anchor = (
            bounds.0 + bounds.2 as i32 / 2,
            bounds.1 + bounds.3 as i32 / 2,
        );
        let group = groups.iter().find(|g| &g.target == target).cloned();
        let remote = entry_position(group.as_ref(), direction, (x, y));
        if let Err(error) = sender.try_send(SessionCommand::Input(pointer_message(
            target,
            group.as_ref(),
            remote,
        ))) {
            if last_start_warning.is_none_or(|when| when.elapsed() >= Duration::from_secs(3)) {
                warn!(%error, "handoff initial input queue unavailable");
                last_start_warning = Some(Instant::now());
            }
            continue;
        }
        if let Err(error) = core.warp_cursor(anchor.0, anchor.1) {
            if last_start_warning.is_none_or(|when| when.elapsed() >= Duration::from_secs(3)) {
                warn!(%error, "handoff initial cursor recenter failed");
                last_start_warning = Some(Instant::now());
            }
            continue;
        }
        info!(peer = %target.device_id, ?direction,
            native_width = bounds.2, native_height = bounds.3,
            target_width = target.width, target_height = target.height,
            "edge handoff started");
        active = Some(Active {
            source: screen
                .devices
                .iter()
                .find(|d| d.device_id == local_device_id)
                .expect("selected local layout")
                .clone(),
            target: target.clone(),
            sender,
            direction,
            held: Held::default(),
            anchor,
            group,
            remote,
            motion_remainder: (0, 0),
            context,
            bounds,
            motion: MotionDiagnostics::default(),
        });
        enabled.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use DisplaySide::{Above, Below, Left, Right};
    use freesync_protocol::DisplayRoute;

    fn plan(sides: &[DisplaySide]) -> DisplayPlan {
        DisplayPlan {
            speed: 100,
            routes: sides
                .iter()
                .enumerate()
                .map(|(i, side)| DisplayRoute {
                    side: *side,
                    monitor: format!("DISPLAY{}", i + 1),
                })
                .collect(),
        }
    }

    fn layout() -> ScreenLayout {
        let source = LayoutDevice {
            device_id: "mac".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            enabled: true,
        };
        ScreenLayout {
            devices: vec![
                source.clone(),
                LayoutDevice {
                    device_id: "win".into(),
                    x: 1920,
                    ..source
                },
            ],
        }
    }

    fn start(
        sides: &[DisplaySide],
        cursor: (i32, i32),
    ) -> (Active, mpsc::Receiver<SessionCommand>) {
        let mut screen = layout();
        let groups = expand_layout(
            &mut screen,
            "mac",
            &HashMap::from([("win".into(), plan(sides))]),
        );
        let bounds = (0, 0, 1440, 900);
        let (direction, target, entry) = select_target(&screen, "mac", bounds, cursor).unwrap();
        let group = groups.iter().find(|g| g.target == *target).cloned();
        let remote = entry_position(group.as_ref(), direction, entry);
        let (sender, receiver) = mpsc::channel(16);
        (
            Active {
                source: screen.devices[0].clone(),
                target: target.clone(),
                group,
                direction,
                sender,
                held: Held::default(),
                anchor: (720, 450),
                remote,
                motion_remainder: (0, 0),
                context: 1,
                bounds,
                motion: MotionDiagnostics::default(),
            },
            receiver,
        )
    }

    fn position(active: &Active) -> (String, i32, i32) {
        let InputMessage::DisplayMove { monitor, x, y, .. } =
            pointer_message(&active.target, active.group.as_ref(), active.remote)
        else {
            panic!("monitor expected")
        };
        (monitor, x, y)
    }

    #[test]
    fn mac_opposite_edges_select_different_monitors_of_one_windows_peer() {
        let (mut left, _) = start(&[Left, Right], (0, 450));
        let (mut right, _) = start(&[Left, Right], (1439, 450));
        assert_eq!(position(&left), ("DISPLAY1".into(), 1912, 540));
        assert_eq!(position(&right), ("DISPLAY2".into(), 8, 540));
        assert!(!left.move_by((12, 0), true));
        assert!(!right.move_by((-12, 0), true));
        assert_eq!(left.return_cursor(left.bounds), (8, 450));
        assert_eq!(right.return_cursor(right.bounds), (1432, 450));
    }

    #[test]
    fn stacked_left_entry_seam_and_return_are_continuous() {
        let (mut upper, _) = start(&[Left, Left], (0, 225));
        let (lower, _) = start(&[Left, Left], (0, 675));
        assert_eq!(position(&upper), ("DISPLAY1".into(), 1912, 540));
        assert_eq!(position(&lower), ("DISPLAY2".into(), 1912, 540));
        assert_eq!(lower.return_cursor(lower.bounds), (8, 675));
        upper.remote = (1000, 1079);
        assert!(upper.move_by((0, 1), true));
        assert_eq!(position(&upper), ("DISPLAY2".into(), 1000, 0));
        assert_eq!(upper.return_cursor(upper.bounds), (8, 450));
        assert!(upper.move_by((0, -1), true));
        assert_eq!(position(&upper), ("DISPLAY1".into(), 1000, 1079));
    }

    #[test]
    fn horizontal_rows_and_reversed_order_survive_vertical_handoff() {
        for (side, y) in [(Above, 0), (Below, 899)] {
            let (mut active, _) = start(&[side, side], (1080, y));
            assert_eq!(position(&active).0, "DISPLAY2");
            assert_eq!(active.return_cursor(active.bounds).0, 1080);
            active.group.as_mut().unwrap().monitors.reverse();
            assert_eq!(position(&active).0, "DISPLAY1");
        }
    }

    #[test]
    fn peer_plan_cannot_enable_disabled_device_or_steal_a_shared_edge() {
        let mut base = layout();
        let plans = HashMap::from([("win".into(), plan(&[Left, Right]))]);
        base.devices[1].enabled = false;
        assert!(expand_layout(&mut base, "mac", &plans).is_empty());
        assert!(select_target(&base, "mac", (0, 0, 1440, 900), (0, 400)).is_none());
        base.devices[1].enabled = true;
        base.devices.push(LayoutDevice {
            device_id: "other".into(),
            x: -1920,
            ..base.devices[1].clone()
        });
        expand_layout(&mut base, "mac", &plans);
        assert!(select_target(&base, "mac", (0, 0, 1440, 900), (0, 400)).is_none());
    }

    #[test]
    fn long_trackpad_swipe_is_not_clipped_by_anchor_and_slow_motion_keeps_precision() {
        let (mut active, _) = start(&[Right], (1439, 450));
        let initial = active.remote.0;
        for _ in 0..3 {
            assert!(active.move_by((1, 0), true));
        }
        assert_eq!(active.remote.0 - initial, 4);
        for _ in 0..3 {
            assert!(active.move_by((-1, 0), true));
        }
        assert_eq!(active.remote.0, initial);
        for _ in 0..32 {
            assert!(active.move_by((15, 0), true));
        }
        // 480 Mac units at fast-stroke gain travel 93% of a single 4K screen.
        assert_eq!(active.remote.0 - initial, 1792);
        let mapped = map_handoff_cursor(
            active.remote,
            InputCoordinateSpace {
                width: 1920,
                height: 1080,
            },
            (-3840, -2160, 3840, 2160),
        )
        .unwrap();
        assert!((-260..-220).contains(&mapped.x));
        assert!(active.move_by((i32::MAX, 0), true));
        assert_eq!(active.remote.0, 1919);
    }

    #[test]
    fn diagonal_return_uses_final_sample_and_fine_speed_is_reversible() {
        let (mut active, _) = start(&[Left, Left], (0, 225));
        active.group.as_mut().unwrap().speed = 75;
        for _ in 0..10 {
            assert!(active.move_by((-1, 0), true));
        }
        assert_eq!(active.remote.0, 1902);
        for _ in 0..10 {
            assert!(active.move_by((1, 0), true));
        }
        assert_eq!(active.remote.0, 1912);
        assert!(!active.move_by((25, 25), true));
        assert_eq!(active.return_cursor(active.bounds), (8, 250));
    }

    #[test]
    fn speed_update_preserves_drag_but_swapping_the_pair_ends_capture() {
        let (mut active, _rx) = start(&[Left, Left], (0, 225));
        assert!(active.send(InputMessage::MouseButton {
            button: MouseButtonMessage::Left,
            pressed: true
        }));
        let mut next = active.group.clone().unwrap();
        next.speed = 150;
        assert!(active.refresh_group(std::slice::from_ref(&next)));
        assert!(active.move_by((-10, 0), true));
        assert_eq!(active.remote.0, 1865);
        assert_eq!(active.held.0.len(), 1);
        next.monitors.reverse();
        assert!(!active.refresh_group(&[next]));
    }

    #[test]
    fn only_coalesce_modifier_transitions_not_typing_repeats() {
        let (mut active, mut rx) = start(&[Right], (1439, 450));
        for (key, pressed) in [
            ("Shift", false),
            ("Shift", true),
            ("Shift", true),
            ("a", true),
            ("a", true),
            ("a", false),
            ("Shift", false),
            ("Shift", false),
        ] {
            assert!(active.send(InputMessage::Key {
                key: key.into(),
                pressed
            }));
        }
        let mut changes = Vec::new();
        while let Ok(SessionCommand::Input(InputMessage::Key { key, pressed })) = rx.try_recv() {
            changes.push((key, pressed));
        }
        assert_eq!(
            changes,
            vec![
                ("Shift".into(), true),
                ("a".into(), true),
                ("a".into(), true),
                ("a".into(), false),
                ("Shift".into(), false)
            ]
        );
        assert!(active.held.0.is_empty());
    }

    #[tokio::test]
    async fn batched_drag_flushes_before_keys_and_buttons_and_releases_on_return() {
        let (mut active, mut rx) = start(&[Left, Left], (0, 449));
        let (tx, events) = std::sync::mpsc::channel();
        let delta = |x, y| InputEvent::MouseMove(MouseMoveEvent { x, y });
        for event in [
            delta(-4, 0),
            delta(-5, 0),
            InputEvent::Key(KeyEvent {
                key: "Shift".into(),
                pressed: true,
            }),
            InputEvent::MouseButton(MouseButtonEvent {
                button: MouseButton::Left,
                pressed: true,
            }),
            delta(0, 5),
            delta(0, 6),
        ] {
            tx.send(event).unwrap();
        }
        assert!(active.drain(&events, true).unwrap());
        active.finish().await;
        let mut messages = Vec::new();
        while let Ok(SessionCommand::Input(m)) = rx.try_recv() {
            messages.push(m)
        }
        assert!(matches!(messages.as_slice(),[
            InputMessage::DisplayMove{monitor:first,..},
            InputMessage::Key{pressed:true,..},
            InputMessage::MouseButton{pressed:true,..},
            InputMessage::DisplayMove{monitor:second,..},
            InputMessage::MouseButton{pressed:false,..},
            InputMessage::Key{pressed:false,..},
        ] if first=="DISPLAY1" && second=="DISPLAY2"));
    }

    #[test]
    fn missing_monitor_blocks_stale_click_but_releases_held_keys() {
        let input = Arc::new(DisplayInput {
            bounds: (0, 0, 1920, 1080),
            recorded: Default::default(),
        });
        let core = FreeSyncCore::new(
            PlatformServices {
                input: input.clone(),
                ..PlatformServices::mock()
            },
            String::new(),
        )
        .unwrap();
        let mut injected = Injected::new(&core);
        let offers = FileOfferStore::new();
        let frame = |m| SessionFrame {
            channel: Channel::Input,
            message_type: 1,
            sequence: 1,
            payload: serde_json::to_vec(&BusinessMessage::Input(m)).unwrap(),
        };
        let key = |pressed| InputMessage::Key {
            key: "Shift".into(),
            pressed,
        };
        let pointer = || InputMessage::DisplayMove {
            monitor: "DISPLAY2".into(),
            x: 0,
            y: 1079,
            coordinate_space: InputCoordinateSpace {
                width: 1920,
                height: 1080,
            },
        };
        injected.set_monitors(vec![MonitorInfo {
            id: "DISPLAY2".into(),
            x: -2560,
            y: -100,
            width: 2560,
            height: 1440,
            primary: false,
        }]);
        for event in [pointer(), key(true)] {
            injected.receive(frame(event), &offers, "mac").unwrap();
        }
        injected.set_monitors(Vec::new());
        for event in [
            pointer(),
            InputMessage::MouseButton {
                button: MouseButtonMessage::Left,
                pressed: true,
            },
            key(false),
        ] {
            injected.receive(frame(event), &offers, "mac").unwrap();
        }
        assert_eq!(
            input.recorded.events(),
            [
                InputEvent::MouseMove(MouseMoveEvent { x: -2557, y: 1336 }),
                map_input_message(key(true)).unwrap(),
                map_input_message(key(false)).unwrap(),
            ]
        );
    }

    struct DisplayInput {
        bounds: (i32, i32, u32, u32),
        recorded: freesync_platform::MockInputAdapter,
    }

    impl freesync_platform::InputAdapter for DisplayInput {
        fn inject(&self, event: InputEvent) -> freesync_platform::PlatformResult<()> {
            self.recorded.inject(event)
        }
        fn screen_bounds(&self) -> freesync_platform::PlatformResult<(i32, i32, u32, u32)> {
            Ok(self.bounds)
        }
        fn warp_cursor(&self, _x: i32, _y: i32) -> freesync_platform::PlatformResult<()> {
            Ok(())
        }
    }

    #[test]
    fn scroll_round_trips_to_platform_without_becoming_held_input() {
        for unit in [
            freesync_protocol::ScrollUnit::Wheel,
            freesync_protocol::ScrollUnit::Pixels,
        ] {
            let message = InputMessage::Scroll {
                delta_x: -30,
                delta_y: 120,
                unit,
            };
            assert_eq!(
                outbound(map_input_message(message.clone()).unwrap()),
                message
            );
            let mut held = Held::default();
            held.observe(&message);
            assert!(held.0.is_empty());
        }
        assert!(
            map_input_message(InputMessage::Scroll {
                delta_x: i32::MIN,
                delta_y: 0,
                unit: freesync_protocol::ScrollUnit::Wheel
            })
            .is_err()
        );
    }

    #[test]
    fn primary_display_mapping_covers_full_native_extent_and_nonzero_origin() {
        let space = InputCoordinateSpace {
            width: 1920,
            height: 1080,
        };
        for bounds in [
            (0, 0, 2560, 1440),
            (0, 0, 1512, 982),
            (-1512, -400, 1512, 982),
        ] {
            for (cursor, expected) in [
                ((0, 0), (bounds.0, bounds.1)),
                (
                    (1919, 1079),
                    (
                        bounds.0 + bounds.2 as i32 - 1,
                        bounds.1 + bounds.3 as i32 - 1,
                    ),
                ),
                (
                    (i32::MIN, i32::MAX),
                    (bounds.0, bounds.1 + bounds.3 as i32 - 1),
                ),
            ] {
                let event = map_remote_cursor(cursor, space, bounds).unwrap();
                assert_eq!((event.x, event.y), expected);
            }
        }
        assert!(
            map_remote_cursor(
                (1, 1),
                InputCoordinateSpace {
                    width: 0,
                    height: 1080
                },
                (0, 0, 2560, 1440)
            )
            .is_err()
        );
        assert!(map_remote_cursor((1, 1), space, (0, 0, 0, 1440)).is_err());
        assert!(map_remote_cursor((1, 1), space, (i32::MAX, 0, 2560, 1440)).is_err());
    }

    #[test]
    fn scaled_handoff_guard_cannot_start_a_return_handoff_on_the_receiver() {
        let space = InputCoordinateSpace {
            width: 1920,
            height: 1080,
        };
        let local = LayoutDevice {
            device_id: "receiver".into(),
            x: 0,
            y: 0,
            width: space.width,
            height: space.height,
            enabled: true,
        };
        // The old logical guard lands in the native edge trigger on a smaller
        // Windows desktop, before the source's return state reaches zero.
        let raw = map_remote_cursor((3, 540), space, (0, 0, 1008, 623)).unwrap();
        assert_eq!(raw.x, 1);
        for bounds in [
            (0, 0, 1008, 623),
            (0, 0, 1512, 982),
            (0, 0, 2560, 1440),
            (-1512, -400, 1512, 982),
            (500, -300, 1008, 623),
        ] {
            for (peer_x, peer_y, cursor) in [
                (-1920, 0, (3, 540)),
                (1920, 0, (1916, 540)),
                (0, -1080, (960, 3)),
                (0, 1080, (960, 1076)),
            ] {
                let screen = ScreenLayout {
                    devices: vec![
                        local.clone(),
                        LayoutDevice {
                            device_id: "source".into(),
                            x: peer_x,
                            y: peer_y,
                            ..local.clone()
                        },
                    ],
                };
                if bounds.2 == 1008 && peer_x == -1920 {
                    let raw = map_remote_cursor(cursor, space, bounds).unwrap();
                    assert!(select_target(&screen, "receiver", bounds, (raw.x, raw.y)).is_some());
                }
                let mapped = map_handoff_cursor(cursor, space, bounds).unwrap();
                assert!(
                    select_target(&screen, "receiver", bounds, (mapped.x, mapped.y)).is_none(),
                    "receiver must not return control for {cursor:?} on {bounds:?}"
                );
                assert!((bounds.0 + 3..=bounds.0 + bounds.2 as i32 - 4).contains(&mapped.x));
                assert!((bounds.1 + 3..=bounds.1 + bounds.3 as i32 - 4).contains(&mapped.y));
            }
        }
    }

    #[test]
    fn native_handoff_guard_preserves_an_interior_for_tiny_displays() {
        let space = InputCoordinateSpace {
            width: 1920,
            height: 1080,
        };
        for width in 1..=8 {
            for height in 1..=8 {
                let bounds = (-10, 20, width, height);
                let inset_x = 3.min((width as i32 - 1) / 2);
                let inset_y = 3.min((height as i32 - 1) / 2);
                let first = map_handoff_cursor((i32::MIN, i32::MIN), space, bounds).unwrap();
                let last = map_handoff_cursor((i32::MAX, i32::MAX), space, bounds).unwrap();
                assert_eq!((first.x, first.y), (-10 + inset_x, 20 + inset_y));
                assert_eq!(
                    (last.x, last.y),
                    (
                        -10 + width as i32 - 1 - inset_x,
                        20 + height as i32 - 1 - inset_y
                    )
                );
            }
        }
        for bounds in [
            (i32::MIN, i32::MIN, 20, 20),
            (i32::MAX - 19, i32::MAX - 19, 20, 20),
        ] {
            assert!(map_handoff_cursor((0, 0), space, bounds).is_ok());
            assert!(map_handoff_cursor((1919, 1079), space, bounds).is_ok());
        }
        assert!(map_handoff_cursor((0, 0), space, (0, 0, 0, 1)).is_err());
        assert!(map_handoff_cursor((0, 0), space, (0, 0, 1, 0)).is_err());
    }

    #[test]
    fn receiver_scales_declared_layout_units_and_preserves_legacy_native_coordinates() {
        let input = Arc::new(DisplayInput {
            bounds: (-300, 40, 2560, 1440),
            recorded: freesync_platform::MockInputAdapter::default(),
        });
        let core = FreeSyncCore::new(
            PlatformServices {
                input: input.clone(),
                ..PlatformServices::mock()
            },
            String::new(),
        )
        .unwrap();
        let offers = FileOfferStore::new();
        let mut injected = Injected::new(&core);
        for coordinate_space in [
            Some(InputCoordinateSpace {
                width: 1920,
                height: 1080,
            }),
            None,
        ] {
            injected
                .receive(
                    SessionFrame {
                        channel: Channel::Input,
                        message_type: 1,
                        sequence: 1,
                        payload: serde_json::to_vec(&BusinessMessage::Input(
                            InputMessage::MouseMove {
                                x: 1919,
                                y: 1079,
                                coordinate_space,
                            },
                        ))
                        .unwrap(),
                    },
                    &offers,
                    "peer",
                )
                .unwrap();
        }
        assert_eq!(
            input.recorded.events(),
            [
                InputEvent::MouseMove(MouseMoveEvent { x: 2256, y: 1476 }),
                InputEvent::MouseMove(MouseMoveEvent { x: 1919, y: 1079 }),
            ]
        );
    }

    #[test]
    fn fractional_source_motion_accumulates_without_losing_slow_movement() {
        for direction in [-1, 1] {
            let mut remainder = 0;
            let moved: i32 = (0..4)
                .map(|_| scaled_motion(direction, 1920, 2560, 10_000, &mut remainder))
                .sum();
            assert_eq!(moved, 3 * direction);
            assert_eq!(remainder, 0);
            let moved: i32 = (0..1512)
                .map(|_| scaled_motion(direction, 1920, 1512, 10_000, &mut remainder))
                .sum();
            assert_eq!(moved, 1920 * direction);
            assert_eq!(remainder, 0);
        }
    }

    #[test]
    fn all_four_handoffs_send_declared_target_coordinate_space() {
        let source = LayoutDevice {
            device_id: "here".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            enabled: true,
        };
        let input = Arc::new(DisplayInput {
            bounds: (0, 0, 2560, 1440),
            recorded: freesync_platform::MockInputAdapter::default(),
        });
        let core = FreeSyncCore::new(
            PlatformServices {
                input,
                ..PlatformServices::mock()
            },
            String::new(),
        )
        .unwrap();
        for direction in [
            EdgeDirection::Left,
            EdgeDirection::Right,
            EdgeDirection::Up,
            EdgeDirection::Down,
        ] {
            let (sender, mut receiver) = mpsc::channel(8);
            let mut active = Active {
                group: None,
                source: source.clone(),
                target: LayoutDevice {
                    device_id: "peer".into(),
                    ..source.clone()
                },
                sender,
                direction,
                held: Held::default(),
                anchor: (1280, 720),
                remote: (960, 540),
                motion_remainder: (0, 0),
                context: 1,
                bounds: (0, 0, 2560, 1440),
                motion: MotionDiagnostics::default(),
            };
            assert!(active.advance(&core, (1284, 724)));
            assert!(matches!(
                receiver.try_recv().unwrap(),
                SessionCommand::Input(InputMessage::MouseMove {
                    x: 963,
                    y: 543,
                    coordinate_space: Some(InputCoordinateSpace {
                        width: 1920,
                        height: 1080
                    })
                })
            ));
        }
    }

    #[test]
    fn slow_return_accumulates_through_guard_pixels_on_both_sides() {
        for delta in [1, 2] {
            for (direction, mut x, dx) in [
                (EdgeDirection::Right, 8, -delta),
                (EdgeDirection::Left, 91, delta),
                (EdgeDirection::Down, 8, -delta),
                (EdgeDirection::Up, 91, delta),
            ] {
                for _ in 1..8 / delta {
                    x = step_axis(direction, x, dx, 100).unwrap();
                }
                assert_eq!(step_axis(direction, x, dx, 100), None);
            }
        }
    }
    #[test]
    fn cross_screen_paste_is_bound_to_the_sender_and_consumes_one_press() {
        let input = Arc::new(freesync_platform::MockInputAdapter::default());
        let platform = PlatformServices {
            input: input.clone(),
            ..PlatformServices::mock()
        };
        let core = FreeSyncCore::new(platform, String::new()).unwrap();
        let mut injected = Injected::new(&core);
        let offers = FileOfferStore::new();
        offers.register_remote_clipboard(ClipboardOfferInfo {
            offer_id: "a".into(),
            session_id: "owner".into(),
            device_name: "peer".into(),
            kind: ClipboardOfferKind::Text {
                preview: "test".into(),
                length: 4,
            },
        });
        let mut key = |id: &str, name: &str, pressed: bool| {
            let payload = serde_json::to_vec(&BusinessMessage::Input(InputMessage::Key {
                key: name.into(),
                pressed,
            }))
            .unwrap();
            injected
                .receive(
                    SessionFrame {
                        channel: Channel::Input,
                        message_type: 1,
                        sequence: 1,
                        payload,
                    },
                    &offers,
                    id,
                )
                .unwrap()
        };
        assert!(key("other", "Control", true).is_none());
        assert!(key("other", "v", true).is_none());
        assert!(key("other", "v", false).is_none());
        assert!(key("other", "Control", false).is_none());
        // Non-owner session must NOT swallow Ctrl+V; 'v' down and up must be injected.
        let recorded = input.events();
        assert!(recorded.contains(&InputEvent::Key(KeyEvent {
            key: "v".into(),
            pressed: true,
        })));
        assert!(recorded.contains(&InputEvent::Key(KeyEvent {
            key: "v".into(),
            pressed: false,
        })));
        assert!(key("owner", "Control", true).is_none());
        assert_eq!(key("owner", "v", true).unwrap().offer_id, "a");
        assert!(key("owner", "v", true).is_none());
        assert!(key("owner", "v", false).is_none());
        assert!(key("owner", "Control", false).is_none());
    }

    #[test]
    fn release_only_outstanding_input_in_reverse_order() {
        let mut held = Held::default();
        let key = InputMessage::Key {
            key: "Control".into(),
            pressed: true,
        };
        let button = InputMessage::MouseButton {
            button: MouseButtonMessage::Right,
            pressed: true,
        };
        for m in [&key, &key, &button] {
            assert_eq!(outbound(map_input_message(m.clone()).unwrap()), *m);
            held.observe(m);
        }
        assert_eq!(held.0.len(), 2);
        held.observe(&InputMessage::MouseButton {
            button: MouseButtonMessage::Right,
            pressed: false,
        });
        assert_eq!(
            held.0,
            [InputMessage::Key {
                key: "Control".into(),
                pressed: false
            }]
        );
    }
    #[test]
    fn logical_edge_uses_physical_screen_and_rejects_ambiguity() {
        let here = LayoutDevice {
            device_id: "here".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            enabled: true,
        };
        let peer = LayoutDevice {
            device_id: "peer".into(),
            x: 1920,
            ..here.clone()
        };
        let mut screen = ScreenLayout {
            devices: vec![here, peer.clone()],
        };
        let pick = |s: &ScreenLayout| {
            select_target(s, "here", (0, 0, 1512, 982), (1511, 491))
                .map(|(_, d, (_, y))| (d.device_id.clone(), y))
        };
        assert_eq!(pick(&screen), Some(("peer".into(), 540)));
        for pos in [(1512, 491), (1511, -1), (1511, 982)] {
            assert!(select_target(&screen, "here", (0, 0, 1512, 982), pos).is_none());
        }
        screen.devices.push(LayoutDevice {
            device_id: "other".into(),
            ..peer
        });
        assert!(pick(&screen).is_none());
    }

    #[test]
    fn vertical_edges_map_offsets_and_reject_corner_ambiguity() {
        let here = LayoutDevice {
            device_id: "here".into(),
            x: -200,
            y: -300,
            width: 1920,
            height: 1080,
            enabled: true,
        };
        for (dy, cursor, expected_y) in [(-1080, (756, 0), 1072), (1080, (756, 981), 8)] {
            let peer = LayoutDevice {
                device_id: "peer".into(),
                y: here.y + dy,
                ..here.clone()
            };
            let mut screen = ScreenLayout {
                devices: vec![here.clone(), peer],
            };
            let (_, picked, entry) =
                select_target(&screen, "here", (0, 0, 1512, 982), cursor).unwrap();
            assert_eq!(picked.device_id, "peer");
            assert_eq!(entry, (960, expected_y));
            screen.devices.push(LayoutDevice {
                device_id: "right".into(),
                x: here.x + 1920,
                ..here.clone()
            });
            assert!(select_target(&screen, "here", (0, 0, 1512, 982), (1511, cursor.1)).is_none());
        }
    }

    #[test]
    fn return_cursor_respects_layout_scaling_and_all_four_edges() {
        let source = LayoutDevice {
            device_id: "here".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            enabled: true,
        };
        let (sender, _) = mpsc::channel(8);
        for (direction, x, y, remote, expected) in [
            (EdgeDirection::Right, 1920, 0, (0, 540), (1504, 491)),
            (EdgeDirection::Left, -1920, 0, (1919, 540), (8, 491)),
            (EdgeDirection::Down, 0, 1080, (960, 0), (756, 974)),
            (EdgeDirection::Up, 0, -1080, (960, 1079), (756, 8)),
        ] {
            let active = Active {
                group: None,
                source: source.clone(),
                target: LayoutDevice {
                    device_id: "peer".into(),
                    x,
                    y,
                    ..source.clone()
                },
                sender: sender.clone(),
                direction,
                held: Held::default(),
                anchor: (756, 491),
                remote,
                motion_remainder: (0, 0),
                context: 1,
                bounds: (0, 0, 1512, 982),
                motion: MotionDiagnostics::default(),
            };
            assert_eq!(active.return_cursor(active.bounds), expected);
        }
    }
}
