use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use chrono::Utc;
use drydock_manifest::{
    AppKind, AppManifest, Artifact, ArtifactFormat, DetectRule, InstalledEntry, InstalledModuleRecord,
    InstallerManifest, LocalState, PortableManifest, ResolvedTarget, UnityEditorManifest,
    UnityHubModuleEntry, UnityInstallSpec, resolve_manifest_ref,
};
use drydock_transport::{CancelFlag, DownloadProgress, ProgressCallback, Transport, TransportError};
use drydock_win::elevation::{
    ElevatedBatchPlan, ElevatedStep, ElevatedStepKind, locate_helper_exe, run_elevated_batch,
};
use drydock_win::env_detect::{detect_command, detect_file_exists, detect_registry, detect_vswhere};
use drydock_win::held_file::HeldFile;
use drydock_win::rename_with_retry;
use drydock_win::shortcut::create_shortcut;

use crate::archive::{compute_file_sha256, extract_archive, verify_file_sha256};
use crate::error::CoreError;
use crate::paths::PathLayout;
use crate::pool::{DownloadPool, InstallQueue};

/// Callback invoked whenever an install task switches high-level phase or advances bytes.
pub type PhaseCallback = dyn Fn(InstallPhase) + Send + Sync;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallPhase {
    Queued,
    Downloading {
        item: String,
        downloaded: u64,
        total: Option<u64>,
    },
    Verifying {
        item: String,
    },
    Extracting {
        item: String,
    },
    RunningInstaller {
        item: String,
    },
    Finalizing,
}

/// Shared execution context passed to all installers, keeping function signatures compact.
pub struct InstallContext<'a> {
    pub transport: &'a Arc<dyn Transport>,
    pub layout: &'a PathLayout,
    pub pool: &'a DownloadPool,
    pub install_queue: &'a InstallQueue,
    pub on_phase: &'a Arc<PhaseCallback>,
    pub cancel: &'a CancelFlag,
}

struct NsisPendingStep {
    label: String,
    path: PathBuf,
    sha256: String,
    step_kind: ElevatedStepKind,
    success_exit_codes: Vec<i32>,
}

struct ArchiveTask {
    module_id: Option<String>,
    label: String,
    archive_path: PathBuf,
    format: ArtifactFormat,
    extract_to: String,
    strip_components: usize,
    sha256: String,
}

/// Evaluates whether a `DetectRule` is already satisfied on the local machine.
pub fn is_detect_rule_satisfied(rule: &DetectRule) -> bool {
    match rule {
        DetectRule::FileExists { path } => detect_file_exists(path),
        DetectRule::Registry {
            hive,
            subkey,
            value_name,
        } => detect_registry(hive, subkey, value_name.as_deref()),
        DetectRule::Vswhere {
            requires_component,
            min_version,
        } => detect_vswhere(requires_component, min_version.as_deref()),
        DetectRule::Command { program, args } => detect_command(program, args),
    }
}

/// Downloads an artifact to the local downloads cache with resume and SHA-256 verification.
/// If an identical verified file already exists in cache, returns it immediately.
pub async fn download_verified_artifact(
    ctx: &InstallContext<'_>,
    manifest_dir: &str,
    artifact: &Artifact,
    item_label: &str,
) -> Result<PathBuf, CoreError> {
    let resolved = resolve_manifest_ref(manifest_dir, &artifact.url)?;
    let remote_ref = match resolved {
        ResolvedTarget::RepoRelative(p) => p,
        ResolvedTarget::AbsoluteUrl(u) => u,
    };

    let ext = match artifact.format {
        ArtifactFormat::Exe | ArtifactFormat::RawExe => "exe",
        ArtifactFormat::Msi => "msi",
        ArtifactFormat::Zip => "zip",
        ArtifactFormat::TarZst => "tar.zst",
        ArtifactFormat::SevenZ => "7z",
    };

    let cached = ctx
        .layout
        .downloads_dir()
        .join(format!("{}.{ext}", artifact.sha256.to_ascii_lowercase()));

    if cached.is_file() {
        (ctx.on_phase)(InstallPhase::Verifying {
            item: item_label.to_owned(),
        });
        if verify_file_sha256(&cached, &artifact.sha256).is_ok() {
            return Ok(cached);
        }
        let _ = fs::remove_file(&cached);
    }

    (ctx.on_phase)(InstallPhase::Queued);
    let _permit = ctx
        .pool
        .acquire_cancellable(ctx.cancel)
        .await
        .ok_or(TransportError::Cancelled)?;

    let part_path = cached.with_extension(format!("{ext}.part"));
    let resume_offset = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
    let resume_offset = if resume_offset < artifact.size {
        resume_offset
    } else {
        0
    };

    let cb_phase = Arc::clone(ctx.on_phase);
    let label_owned = item_label.to_owned();
    let expected_size = artifact.size;
    let progress_cb: Arc<ProgressCallback> = Arc::new(move |p: DownloadProgress| {
        cb_phase(InstallPhase::Downloading {
            item: label_owned.clone(),
            downloaded: p.downloaded_bytes,
            total: p.total_bytes.or(Some(expected_size)),
        });
    });

    ctx.transport
        .download_to(
            &remote_ref,
            &part_path,
            resume_offset,
            Some(progress_cb),
            ctx.cancel.clone(),
        )
        .await?;

    if ctx.cancel.is_cancelled() {
        return Err(TransportError::Cancelled.into());
    }

    (ctx.on_phase)(InstallPhase::Verifying {
        item: item_label.to_owned(),
    });
    if let Err(err) = verify_file_sha256(&part_path, &artifact.sha256) {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    if ctx.cancel.is_cancelled() {
        return Err(TransportError::Cancelled.into());
    }

    rename_with_retry(&part_path, &cached).map_err(|e| CoreError::io_path("移动下载缓存", &cached, e))?;
    Ok(cached)
}

/// Installs or upgrades a `PortableManifest` app (either standalone `raw-exe` or `.zip`/`.tar.zst`).
pub async fn install_portable(
    ctx: &InstallContext<'_>,
    manifest: &PortableManifest,
    manifest_dir: &str,
    target_dir: &Path,
) -> Result<InstalledEntry, CoreError> {
    let release = manifest
        .latest_release()
        .ok_or_else(|| CoreError::InstallFailed(format!("no release listed for `{}`", manifest.id)))?;

    let cached_file =
        download_verified_artifact(ctx, manifest_dir, &release.artifact, &manifest.name).await?;

    if ctx.cancel.is_cancelled() {
        return Err(TransportError::Cancelled.into());
    }

    fs::create_dir_all(target_dir).map_err(|e| CoreError::io_path("创建安装目录", target_dir, e))?;

    match release.artifact.format {
        ArtifactFormat::RawExe => {
            (ctx.on_phase)(InstallPhase::Finalizing);
            install_raw_exe(&manifest.id, &cached_file, target_dir, &manifest.entrypoint)?;
        }
        ArtifactFormat::Zip | ArtifactFormat::TarZst => {
            (ctx.on_phase)(InstallPhase::Extracting {
                item: manifest.name.clone(),
            });
            install_portable_archive(
                manifest,
                &cached_file,
                release.artifact.format,
                release.strip_components,
                target_dir,
                ctx.layout,
            )?;
        }
        other => {
            return Err(CoreError::InstallFailed(format!(
                "unsupported portable artifact format `{other:?}`"
            )));
        }
    }

    maybe_create_shortcuts(
        &manifest.name,
        &target_dir.join(&manifest.entrypoint),
        target_dir,
        &manifest.default_args,
        manifest.create_desktop_shortcut,
        manifest.create_start_menu_shortcut,
    );

    Ok(InstalledEntry {
        kind: AppKind::Portable,
        version: release.version.clone(),
        install_dir: ctx.layout.to_stored_path(target_dir),
        entrypoint_rel: Some(manifest.entrypoint.clone()),
        installed_at: Utc::now(),
        source_id: Some(ctx.transport.id().to_owned()),
        modules: BTreeMap::new(),
    })
}

/// Drops a standalone single-file executable into `<target_dir>/<entrypoint>` atomically,
/// leaving all sibling user configs, logs, and data files untouched.
fn install_raw_exe(
    app_id: &str,
    cached_exe: &Path,
    target_dir: &Path,
    entrypoint: &str,
) -> Result<(), CoreError> {
    let dest = target_dir.join(entrypoint);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| CoreError::io_path("创建安装目录", parent, e))?;
    }

    let staged = dest.with_extension("exe.new");
    fs::copy(cached_exe, &staged).map_err(|e| CoreError::io_path("复制到目标目录", &staged, e))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&staged, fs::Permissions::from_mode(0o755));
    }

    if dest.exists()
        && let Err(e) = fs::OpenOptions::new().write(true).open(&dest)
    {
        let _ = fs::remove_file(&staged);
        return Err(CoreError::AppFileLocked {
            app_id: app_id.to_owned(),
            path: format!("{} ({e})", dest.display()),
        });
    }

    rename_with_retry(&staged, &dest).map_err(|e| {
        let _ = fs::remove_file(&staged);
        CoreError::AppFileLocked {
            app_id: app_id.to_owned(),
            path: format!("{} ({e})", dest.display()),
        }
    })?;
    Ok(())
}

fn install_portable_archive(
    manifest: &PortableManifest,
    archive_path: &Path,
    format: ArtifactFormat,
    strip_components: usize,
    target_dir: &Path,
    layout: &PathLayout,
) -> Result<(), CoreError> {
    let task_id = format!("{}-{}", manifest.id, Utc::now().timestamp_millis());
    let staging = layout.staging_dir().join(&task_id);
    let preserve_dir = layout.staging_dir().join(format!("{task_id}-keep"));

    extract_archive(archive_path, format, &staging, strip_components)?;

    let mut kept = Vec::new();
    for rel in &manifest.keep_paths {
        let existing = target_dir.join(rel);
        if existing.exists() {
            let backup = preserve_dir.join(rel);
            if let Some(parent) = backup.parent() {
                fs::create_dir_all(parent)?;
            }
            copy_recursively_no_symlinks(&existing, &backup)?;
            kept.push((rel.clone(), backup));
        }
    }

    if target_dir.exists() {
        for entry in fs::read_dir(target_dir)? {
            let entry = entry?;
            let p = entry.path();
            if p.is_dir() {
                fs::remove_dir_all(&p)?;
            } else {
                fs::remove_file(&p)?;
            }
        }
    } else {
        fs::create_dir_all(target_dir)?;
    }

    copy_recursively_no_symlinks(&staging, target_dir)?;

    for (rel, backup) in kept {
        let dest = target_dir.join(&rel);
        if dest.is_dir() {
            let _ = fs::remove_dir_all(&dest);
        } else if dest.is_file() {
            let _ = fs::remove_file(&dest);
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        copy_recursively_no_symlinks(&backup, &dest)?;
    }

    let _ = fs::remove_dir_all(&staging);
    let _ = fs::remove_dir_all(&preserve_dir);
    Ok(())
}

/// Installs a Unity Editor version and selected modules:
/// - Downloads base + topologically ordered selected modules.
/// - Batches all NSIS `.exe` installers into a single UAC elevation via `drydock-helper`
///   while holding `HeldFile` locks.
/// - Extracts companion archive modules (Android SDK / NDK / OpenJDK `.zip` / `.tar.zst`).
/// - Writes Unity Hub compatible `modules.json`.
pub async fn install_unity(
    ctx: &InstallContext<'_>,
    manifest: &UnityEditorManifest,
    manifest_dir: &str,
    selected_module_ids: &[String],
    target_dir: &Path,
) -> Result<InstalledEntry, CoreError> {
    let ordered_modules = manifest.resolve_module_order(selected_module_ids)?;

    let base_file = download_verified_artifact(
        ctx,
        manifest_dir,
        &manifest.base.artifact,
        &format!("{} (Editor)", manifest.name),
    )
    .await?;

    let mut downloaded_modules = Vec::with_capacity(ordered_modules.len());
    for module in &ordered_modules {
        let path = download_verified_artifact(ctx, manifest_dir, &module.artifact, &module.name).await?;
        downloaded_modules.push((*module, path));
    }

    fs::create_dir_all(target_dir)?;

    let (nsis_steps, archive_tasks) =
        partition_unity_steps(manifest, base_file, downloaded_modules, target_dir);

    if !nsis_steps.is_empty() {
        run_unity_nsis_batch(ctx, manifest, nsis_steps).await?;
    }

    let mut installed_modules = BTreeMap::new();
    for module in &ordered_modules {
        if let UnityInstallSpec::NsisInstaller { .. } = &module.install {
            installed_modules.insert(
                module.id.clone(),
                InstalledModuleRecord {
                    method: "nsis-installer".to_owned(),
                    sha256: module.artifact.sha256.clone(),
                    installed_at: Utc::now(),
                    extract_to: None,
                    files: Vec::new(),
                },
            );
        }
    }

    for task in archive_tasks {
        (ctx.on_phase)(InstallPhase::Extracting { item: task.label });
        let dest = if task.extract_to == "." {
            target_dir.to_path_buf()
        } else {
            target_dir.join(&task.extract_to)
        };
        let files = extract_archive(&task.archive_path, task.format, &dest, task.strip_components)?;
        if let Some(mid) = task.module_id {
            installed_modules.insert(
                mid,
                InstalledModuleRecord {
                    method: "archive".to_owned(),
                    sha256: task.sha256,
                    installed_at: Utc::now(),
                    extract_to: Some(task.extract_to),
                    files,
                },
            );
        }
    }

    (ctx.on_phase)(InstallPhase::Finalizing);
    write_unity_hub_modules_json(manifest, &ordered_modules, target_dir)?;

    Ok(InstalledEntry {
        kind: AppKind::UnityEditor,
        version: manifest.version.clone(),
        install_dir: ctx.layout.to_stored_path(target_dir),
        entrypoint_rel: Some(manifest.entrypoint.clone()),
        installed_at: Utc::now(),
        source_id: Some(ctx.transport.id().to_owned()),
        modules: installed_modules,
    })
}

fn partition_unity_steps(
    manifest: &UnityEditorManifest,
    base_file: PathBuf,
    downloaded_modules: Vec<(&drydock_manifest::UnityModule, PathBuf)>,
    target_dir: &Path,
) -> (Vec<NsisPendingStep>, Vec<ArchiveTask>) {
    let mut nsis_steps = Vec::new();
    let mut archive_tasks = Vec::new();

    match &manifest.base.install {
        UnityInstallSpec::NsisInstaller {
            silent_args,
            dir_flag_prefix,
            success_exit_codes,
            ..
        } => {
            nsis_steps.push(NsisPendingStep {
                label: format!("{} Editor", manifest.version),
                path: base_file,
                sha256: manifest.base.artifact.sha256.clone(),
                step_kind: ElevatedStepKind::Nsis {
                    silent_args: silent_args.clone(),
                    dir_flag_prefix: dir_flag_prefix.clone(),
                    target_dir: target_dir.to_path_buf(),
                },
                success_exit_codes: success_exit_codes.clone(),
            });
        }
        UnityInstallSpec::Archive {
            extract_to,
            strip_components,
        } => {
            archive_tasks.push(ArchiveTask {
                module_id: None,
                label: format!("{} Editor", manifest.version),
                archive_path: base_file,
                format: manifest.base.artifact.format,
                extract_to: extract_to.clone(),
                strip_components: *strip_components,
                sha256: manifest.base.artifact.sha256.clone(),
            });
        }
    }

    for (module, path) in downloaded_modules {
        match &module.install {
            UnityInstallSpec::NsisInstaller {
                silent_args,
                dir_flag_prefix,
                success_exit_codes,
                ..
            } => {
                nsis_steps.push(NsisPendingStep {
                    label: module.name.clone(),
                    path,
                    sha256: module.artifact.sha256.clone(),
                    step_kind: ElevatedStepKind::Nsis {
                        silent_args: silent_args.clone(),
                        dir_flag_prefix: dir_flag_prefix.clone(),
                        target_dir: target_dir.to_path_buf(),
                    },
                    success_exit_codes: success_exit_codes.clone(),
                });
            }
            UnityInstallSpec::Archive {
                extract_to,
                strip_components,
            } => {
                archive_tasks.push(ArchiveTask {
                    module_id: Some(module.id.clone()),
                    label: module.name.clone(),
                    archive_path: path,
                    format: module.artifact.format,
                    extract_to: extract_to.clone(),
                    strip_components: *strip_components,
                    sha256: module.artifact.sha256.clone(),
                });
            }
        }
    }

    (nsis_steps, archive_tasks)
}

async fn run_unity_nsis_batch(
    ctx: &InstallContext<'_>,
    manifest: &UnityEditorManifest,
    nsis_steps: Vec<NsisPendingStep>,
) -> Result<(), CoreError> {
    let _turn = ctx
        .install_queue
        .acquire_cancellable(ctx.cancel)
        .await
        .ok_or(TransportError::Cancelled)?;
    (ctx.on_phase)(InstallPhase::RunningInstaller {
        item: format!("{} ({} 个安装包)", manifest.name, nsis_steps.len()),
    });

    let mut held_guards = Vec::with_capacity(nsis_steps.len());
    let mut plan_steps = Vec::with_capacity(nsis_steps.len());
    for step in nsis_steps {
        let held = HeldFile::open_and_verify(&step.path, &step.sha256)?;
        plan_steps.push(ElevatedStep {
            label: step.label,
            installer_path: held.path().to_path_buf(),
            expected_sha256: step.sha256,
            step_kind: step.step_kind,
            success_exit_codes: step.success_exit_codes,
        });
        held_guards.push(held);
    }

    let batch_id = format!("unity-{}-{}", manifest.id, Utc::now().timestamp_millis());
    let plan_path = ctx.layout.staging_dir().join(format!("{batch_id}.plan.json"));
    let report_path = ctx.layout.staging_dir().join(format!("{batch_id}.report.json"));
    let plan = ElevatedBatchPlan {
        steps: plan_steps,
        report_path: report_path.clone(),
    };
    fs::write(&plan_path, serde_json::to_vec_pretty(&plan)?)?;

    let helper = locate_helper_exe()?;
    let plan_path_clone = plan_path.clone();
    let report_path_clone = report_path.clone();
    let report = tokio::task::spawn_blocking(move || {
        run_elevated_batch(&helper, &plan_path_clone, &report_path_clone)
    })
    .await
    .map_err(|e| CoreError::InstallFailed(format!("elevated batch join failed: {e}")))??;

    drop(held_guards);
    let _ = fs::remove_file(&plan_path);
    let _ = fs::remove_file(&report_path);

    if !report.all_succeeded {
        let failed_msgs: Vec<String> = report
            .outcomes
            .iter()
            .filter(|o| !o.success)
            .map(|o| {
                format!(
                    "{}: {}",
                    o.label,
                    o.error.as_deref().unwrap_or("unknown installer failure")
                )
            })
            .collect();
        return Err(CoreError::InstallFailed(failed_msgs.join("; ")));
    }
    Ok(())
}

pub fn write_unity_hub_modules_json(
    manifest: &UnityEditorManifest,
    installed_modules: &[&drydock_manifest::UnityModule],
    target_dir: &Path,
) -> Result<(), CoreError> {
    let entries: Vec<UnityHubModuleEntry> = manifest
        .modules
        .iter()
        .map(|m| {
            let selected = installed_modules.iter().any(|im| im.id == m.id);
            let destination = match &m.install {
                UnityInstallSpec::Archive { extract_to, .. } => Some(extract_to.clone()),
                UnityInstallSpec::NsisInstaller { .. } => None,
            };
            UnityHubModuleEntry {
                id: m.unity_hub_id.clone().unwrap_or_else(|| m.id.clone()),
                name: m.name.clone(),
                description: m.description.clone(),
                category: "Platforms".to_owned(),
                selected,
                visible: true,
                destination,
            }
        })
        .collect();

    let json = serde_json::to_vec_pretty(&entries)?;
    fs::write(target_dir.join("modules.json"), json)?;
    Ok(())
}

/// Installs a standalone native installer (`kind: "installer"`, e.g. Visual Studio Build Tools).
pub async fn install_native(
    ctx: &InstallContext<'_>,
    manifest: &InstallerManifest,
    manifest_dir: &str,
) -> Result<InstalledEntry, CoreError> {
    let cached =
        download_verified_artifact(ctx, manifest_dir, &manifest.install.artifact, &manifest.name).await?;

    let _turn = ctx
        .install_queue
        .acquire_cancellable(ctx.cancel)
        .await
        .ok_or(TransportError::Cancelled)?;
    (ctx.on_phase)(InstallPhase::RunningInstaller {
        item: manifest.name.clone(),
    });

    let held = HeldFile::open_and_verify(&cached, &manifest.install.artifact.sha256)?;
    let step_kind = match manifest.install.artifact.format {
        ArtifactFormat::Msi => ElevatedStepKind::Msi {
            args: manifest.install.args.clone(),
        },
        _ => ElevatedStepKind::Exe {
            args: manifest.install.args.clone(),
        },
    };

    if manifest.requires_elevation {
        let batch_id = format!("native-{}-{}", manifest.id, Utc::now().timestamp_millis());
        let plan_path = ctx.layout.staging_dir().join(format!("{batch_id}.plan.json"));
        let report_path = ctx.layout.staging_dir().join(format!("{batch_id}.report.json"));
        let plan = ElevatedBatchPlan {
            steps: vec![ElevatedStep {
                label: manifest.name.clone(),
                installer_path: held.path().to_path_buf(),
                expected_sha256: manifest.install.artifact.sha256.clone(),
                step_kind,
                success_exit_codes: manifest.install.success_exit_codes.clone(),
            }],
            report_path: report_path.clone(),
        };
        fs::write(&plan_path, serde_json::to_vec_pretty(&plan)?)?;

        let helper = locate_helper_exe()?;
        let plan_c = plan_path.clone();
        let report_c = report_path.clone();
        let report = tokio::task::spawn_blocking(move || run_elevated_batch(&helper, &plan_c, &report_c))
            .await
            .map_err(|e| CoreError::InstallFailed(format!("helper join failed: {e}")))??;

        let _ = fs::remove_file(&plan_path);
        let _ = fs::remove_file(&report_path);

        if !report.all_succeeded {
            return Err(CoreError::InstallFailed(format!(
                "installer `{}` failed: {:?}",
                manifest.name, report.outcomes
            )));
        }
    } else {
        let status = match step_kind {
            ElevatedStepKind::Msi { args } => Command::new("msiexec.exe")
                .arg("/i")
                .arg(held.path())
                .args(args)
                .status()?,
            ElevatedStepKind::Exe { args } => Command::new(held.path()).args(args).status()?,
            ElevatedStepKind::Nsis { .. } => {
                return Err(CoreError::InstallFailed(
                    "unexpected NSIS step in native installer".into(),
                ));
            }
        };
        let code = status.code();
        if !code.is_some_and(|c| manifest.install.success_exit_codes.contains(&c)) {
            return Err(CoreError::InstallFailed(format!(
                "installer `{}` exited with {code:?}",
                manifest.name
            )));
        }
    }

    drop(held);

    Ok(InstalledEntry {
        kind: AppKind::Installer,
        version: manifest.version.clone(),
        install_dir: ctx.layout.to_stored_path(ctx.layout.data_dir()),
        entrypoint_rel: None,
        installed_at: Utc::now(),
        source_id: Some(ctx.transport.id().to_owned()),
        modules: BTreeMap::new(),
    })
}

/// Launches an installed application or Unity Editor directly without any shell wrapper.
pub fn launch_installed_app(
    app_id: &str,
    state: &LocalState,
    layout: &PathLayout,
    manifest: Option<&AppManifest>,
    extra_args: &[String],
) -> Result<(), CoreError> {
    let entry = state
        .installed
        .get(app_id)
        .ok_or_else(|| CoreError::NotInstalled(app_id.to_owned()))?;

    let install_dir = layout.resolve_stored_path(&entry.install_dir);
    let entrypoint_rel = entry
        .entrypoint_rel
        .as_deref()
        .ok_or_else(|| CoreError::InstallFailed(format!("app `{app_id}` has no launchable entrypoint")))?;
    let exe_path = install_dir.join(entrypoint_rel);
    if !exe_path.is_file() {
        return Err(CoreError::InstallFailed(format!(
            "entrypoint `{}` does not exist on disk",
            exe_path.display()
        )));
    }

    let mut all_args: Vec<String> = Vec::new();
    let mut has_custom_env = false;
    let mut cmd = Command::new(&exe_path);
    cmd.current_dir(&install_dir);

    if let Some(AppManifest::Portable(p)) = manifest {
        all_args.extend(p.default_args.clone());
        has_custom_env = !p.env.is_empty();
        cmd.args(&p.default_args);
        for (k, v) in &p.env {
            cmd.env(k, v);
        }
    }
    all_args.extend_from_slice(extra_args);
    cmd.args(extra_args);

    match cmd.spawn() {
        Ok(_) => Ok(()),
        Err(err) if cfg!(windows) && !has_custom_env && err.raw_os_error() == Some(740) => {
            drydock_win::open_shell_target(&exe_path, &all_args, Some(&install_dir))?;
            Ok(())
        }
        Err(err) => Err(CoreError::io_path("启动应用", &exe_path, err)),
    }
}

/// Removes an installed portable or Unity Editor directory safely and deletes its state record.
/// If a legacy entry points directly to a protected directory (such as `drydock.exe`'s own folder),
/// only removes the app's own entrypoint executable instead of wiping the shared directory.
pub fn uninstall_app(app_id: &str, state: &mut LocalState, layout: &PathLayout) -> Result<(), CoreError> {
    let entry = state
        .installed
        .get(app_id)
        .ok_or_else(|| CoreError::NotInstalled(app_id.to_owned()))?;

    if entry.kind != AppKind::Installer {
        let dir = layout.resolve_stored_path(&entry.install_dir);
        if layout.is_protected_dir(&dir).is_some() {
            if let Some(rel) = &entry.entrypoint_rel {
                let fname_lower = Path::new(rel)
                    .file_name()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let is_drydock_bin = matches!(
                    fname_lower.as_str(),
                    "drydock.exe" | "drydock-helper.exe" | "drydock-pack.exe" | "drydock"
                );
                if !is_drydock_bin {
                    let target_exe = dir.join(rel);
                    if target_exe.is_file() {
                        fs::remove_file(&target_exe)
                            .map_err(|e| CoreError::io_path("删除应用可执行文件", &target_exe, e))?;
                    }
                }
            }
        } else if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| CoreError::io_path("卸载删除应用目录", &dir, e))?;
        }
    }
    state.installed.remove(app_id);
    Ok(())
}

pub(crate) fn copy_recursively_no_symlinks(src: &Path, dst: &Path) -> Result<(), CoreError> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        return Err(CoreError::InvalidInstallDir {
            target: src.display().to_string(),
            reason: "refusing to follow symlink during copy".into(),
        });
    }
    if meta.is_file() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dst)?;
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            copy_recursively_no_symlinks(&child_src, &child_dst)?;
        }
    }
    Ok(())
}

fn maybe_create_shortcuts(
    name: &str,
    exe_path: &Path,
    working_dir: &Path,
    args: &[String],
    desktop: bool,
    start_menu: bool,
) {
    if !desktop && !start_menu {
        return;
    }
    let Some(user_dirs) = directories::UserDirs::new() else {
        return;
    };
    if desktop && let Some(desktop_dir) = user_dirs.desktop_dir() {
        let lnk = desktop_dir.join(format!("{name}.lnk"));
        let _ = create_shortcut(&lnk, exe_path, Some(working_dir), args, name);
    }
    if start_menu && let Some(base_dirs) = directories::BaseDirs::new() {
        let start_dir = base_dirs
            .data_dir()
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Drydock");
        let lnk = start_dir.join(format!("{name}.lnk"));
        let _ = create_shortcut(&lnk, exe_path, Some(working_dir), args, name);
    }
}

/// Verifies whether a cached file's SHA-256 matches `expected` without failing on missing file.
pub fn file_matches_sha256(path: &Path, expected: &str) -> bool {
    path.is_file()
        && compute_file_sha256(path).is_ok_and(|actual| actual.eq_ignore_ascii_case(expected.trim()))
}
