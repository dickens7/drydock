//! Target-side plans persist locally. Only a negotiated, authenticated session
//! can supply a temporary plan to an already enabled source layout.
use super::*;
use freesync_protocol::{DisplayCatalog, DisplayPlan, MonitorInfo};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct DisplayStore {
    plans: Mutex<BTreeMap<String, DisplayPlan>>,
    monitors: Mutex<Vec<MonitorInfo>>,
}

fn path() -> io::Result<PathBuf> {
    Ok(freesync_config::screen_layout_path()?.with_file_name("display-plans.json"))
}

fn load(path: &Path) -> io::Result<BTreeMap<String, DisplayPlan>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error),
    };
    let plans: BTreeMap<String, DisplayPlan> =
        serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    for plan in plans.values() {
        plan.validate().map_err(io::Error::other)?;
    }
    Ok(plans)
}

impl DisplayStore {
    pub(super) fn restore(&self) {
        match path().and_then(|p| load(&p)) {
            Ok(plans) => *self.plans.lock().unwrap() = plans,
            Err(error) => warn!(%error,"display plans unavailable"),
        }
    }

    fn save(&self, path: &Path, device: String, plan: Option<DisplayPlan>) -> io::Result<()> {
        let mut current = self.plans.lock().unwrap();
        let mut next = current.clone();
        if let Some(plan) = plan {
            plan.validate().map_err(io::Error::other)?;
            next.insert(device, plan);
        } else {
            next.remove(&device);
        }
        freesync_config::write_private_atomic(
            path,
            &serde_json::to_vec_pretty(&next).map_err(io::Error::other)?,
        )?;
        *current = next;
        Ok(())
    }

    // An empty active plan disables entry until a configured monitor returns.
    // A missing plan retains the legacy single-screen layout.
    pub(super) fn active(&self, device: &str) -> (Option<DisplayPlan>, Vec<MonitorInfo>) {
        let Some(mut plan) = self.plans.lock().unwrap().get(device).cloned() else {
            return (None, Vec::new());
        };
        let mut monitors = self.monitors.lock().unwrap().clone();
        monitors.retain(|m| plan.routes.iter().any(|r| r.monitor == m.id));
        plan.routes
            .retain(|r| monitors.iter().any(|m| m.id == r.monitor));
        (Some(plan), monitors)
    }
}

impl SessionRegistry {
    pub(super) fn note_displays(&self, session: &str, plan: Option<DisplayPlan>) {
        if let Some(entry) = self.sessions.lock().unwrap().get_mut(session) {
            entry.supports_displays = true;
            entry.remote_plan = plan;
        }
    }

    pub(super) fn display_catalog(&self) -> DisplayCatalog {
        let mut compatible: Vec<_> = self
            .sessions
            .lock()
            .unwrap()
            .values()
            .filter(|entry| entry.supports_displays)
            .map(|entry| entry.info.device_id.clone())
            .collect();
        compatible.sort();
        DisplayCatalog {
            monitors: self.displays.monitors.lock().unwrap().clone(),
            plans: self.displays.plans.lock().unwrap().clone(),
            compatible,
        }
    }

    pub(super) fn set_display_plan(
        &self,
        device: String,
        plan: Option<DisplayPlan>,
    ) -> Result<(), String> {
        let catalog = self.display_catalog();
        if !catalog.compatible.contains(&device) {
            return Err("请先连接支持多屏的新版 FreeSync 主控端".into());
        }
        if let Some(next) = &plan {
            next.validate()?;
            if next.routes.iter().any(|r| {
                !catalog.monitors.iter().any(|m| m.id == r.monitor)
                    && !catalog
                        .plans
                        .get(&device)
                        .is_some_and(|p| p.routes.iter().any(|prev| prev.monitor == r.monitor))
            }) {
                return Err("显示器已变化，请刷新后重试".into());
            }
        }
        path()
            .and_then(|p| self.displays.save(&p, device, plan))
            .map_err(|e| format!("保存显示器设置失败 · {e}"))
    }
}

/// Never enumerate monitors on an input event or hold registry locks during OS calls.
pub(super) async fn watch(core: Arc<FreeSyncCore>, sessions: Arc<SessionRegistry>) {
    loop {
        let connected = !sessions.sessions.lock().unwrap().is_empty();
        if connected {
            let core = core.clone();
            let monitors = tokio::task::spawn_blocking(move || core.monitors())
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default()
                .into_iter()
                .map(|m| {
                    let (x, y, width, height) = m.bounds;
                    MonitorInfo {
                        id: m.id,
                        x,
                        y,
                        width,
                        height,
                        primary: m.primary,
                    }
                })
                .collect();
            *sessions.displays.monitors.lock().unwrap() = monitors;
        }
        tokio::time::sleep(Duration::from_millis(750)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freesync_protocol::{DisplayRoute, DisplaySide};

    fn example() -> DisplayPlan {
        DisplayPlan {
            speed: 150,
            routes: vec![DisplayRoute {
                monitor: "DISPLAY2".into(),
                side: DisplaySide::Left,
            }],
        }
    }

    #[test]
    fn save_is_atomic_and_unplug_does_not_redirect_to_the_primary() {
        let dir = std::env::temp_dir().join(format!("freesync-display-{}", uuid::Uuid::new_v4()));
        let path = dir.join("plans.json");
        let store = DisplayStore::default();
        store.save(&path, "mac".into(), Some(example())).unwrap();
        assert_eq!(load(&path).unwrap()["mac"], example());
        assert!(store.save(&path.join("bad"), "mac".into(), None).is_err());
        assert_eq!(store.active("second").0, None);
        assert!(store.active("mac").0.unwrap().routes.is_empty());
        store.monitors.lock().unwrap().push(MonitorInfo {
            id: "DISPLAY2".into(),
            x: -3840,
            y: 0,
            width: 3840,
            height: 2160,
            primary: false,
        });
        assert_eq!(store.active("mac").0, Some(example()));
        store.save(&path, "mac".into(), None).unwrap();
        assert_eq!(store.active("mac").0, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_speed_and_duplicate_or_unavailable_panels_are_rejected() {
        let mut p = example();
        p.speed = 0;
        assert!(p.validate().is_err());
        p.speed = 100;
        p.routes.push(p.routes[0].clone());
        assert!(p.validate().is_err());
        let registry = SessionRegistry::new();
        assert!(
            registry
                .set_display_plan("unconnected".into(), Some(example()))
                .is_err()
        );
    }
}
