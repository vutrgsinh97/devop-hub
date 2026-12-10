use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use hub_core::{
    BuildResult, Error, ExitReason, Registry, Service, ServiceRuntime, ServiceStatus, Source,
    ValidationError, WORKSPACES_FILE, Workspace, default_data_dir,
};
use tempfile::TempDir;

fn service(cwd: &Path) -> Service {
    Service {
        name: "web".into(),
        cwd: cwd.to_owned(),
        run: "pnpm run dev".into(),
        ..Service::default()
    }
}

fn source(path: &Path) -> Source {
    Source {
        name: "shop".into(),
        path: path.to_owned(),
        services: vec![service(path)],
        ..Source::default()
    }
}

#[test]
fn jobs_need_approval_unless_a_workspace_says_otherwise() {
    let data = tempfile::tempdir().unwrap();
    // As saved before there were jobs.
    fs::write(
        data.path().join(WORKSPACES_FILE),
        r#"{"version": 1, "workspaces": [{"id": "ws-1", "name": "Work"}]}"#,
    )
    .unwrap();
    let mut registry = Registry::load(data.path()).unwrap();
    assert!(registry.get("ws-1").unwrap().needs_approval);
    assert!(registry.add("New").unwrap().needs_approval);

    registry.set_needs_approval("ws-1", false).unwrap();

    let reloaded = Registry::load(data.path()).unwrap();
    assert!(!reloaded.get("ws-1").unwrap().needs_approval);
}

struct Fixture {
    data: TempDir,
    folder: TempDir,
    registry: Registry,
    workspace: String,
}

impl Fixture {
    fn sources(&self) -> &[Source] {
        &self.registry.get(&self.workspace).unwrap().sources
    }

    fn add(&mut self, source: Source) -> hub_core::Result<Source> {
        self.registry.add_source(&self.workspace, source)
    }

    fn update(&mut self, source: Source) -> hub_core::Result<Source> {
        self.registry.update_source(&self.workspace, source)
    }

    /// A new folder below the fixture folder.
    fn subfolder(&self, name: &str) -> std::path::PathBuf {
        let path = self.folder.path().join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn reloaded(&self) -> Registry {
        Registry::load(self.data.path()).unwrap()
    }
}

/// A registry with one empty workspace.
fn fixture() -> Fixture {
    let data = TempDir::new().unwrap();
    let folder = TempDir::new().unwrap();
    let mut registry = Registry::load(data.path()).unwrap();
    let workspace = registry.add("oneBrain").unwrap().id;
    Fixture {
        data,
        folder,
        registry,
        workspace,
    }
}

fn rejection<T: std::fmt::Debug>(result: hub_core::Result<T>) -> ValidationError {
    match result {
        Err(Error::Invalid(error)) => error,
        other => panic!("expected a validation error, got {other:?}"),
    }
}

/// Applies `change` to a valid source and returns why adding it fails.
fn rejected_add(change: impl FnOnce(&mut Source)) -> ValidationError {
    let mut f = fixture();
    let mut candidate = source(f.folder.path());
    change(&mut candidate);

    let error = rejection(f.add(candidate));

    assert!(f.sources().is_empty());
    assert!(f.reloaded().list()[0].sources.is_empty());
    error
}

#[test]
fn missing_file_is_an_empty_registry() {
    let data = TempDir::new().unwrap();

    let registry = Registry::load(data.path().join("not-created-yet")).unwrap();

    assert!(registry.list().is_empty());
}

#[test]
fn saved_workspaces_load_back_unchanged() {
    let mut f = fixture();
    let api_dir = f.subfolder("api");
    let mut candidate = source(f.folder.path());
    let mut api = service(&api_dir);
    api.build = Some("mvn -q -DskipTests package".into());
    api.env = BTreeMap::from([("PORT".into(), "8080".into())]);
    candidate.services.push(api);

    let saved = f.add(candidate).unwrap();
    let empty = f.registry.add("Personal").unwrap();
    let reloaded = f.reloaded();

    assert_eq!(reloaded.list(), f.registry.list());
    assert_eq!(reloaded.get(&f.workspace).unwrap().sources, [saved]);
    assert_eq!(reloaded.get(&empty.id), Some(&empty));
    assert_eq!(reloaded.get("nope"), None);
}

#[test]
fn save_creates_the_directory_and_leaves_no_temp_file() {
    let data = TempDir::new().unwrap();
    let dir = data.path().join("nested/devops-hub");
    let mut registry = Registry::load(&dir).unwrap();

    registry.add("Personal").unwrap();
    registry.save().unwrap();

    let names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [WORKSPACES_FILE]);
}

#[test]
fn failed_write_keeps_memory_unchanged_and_leaves_no_temp_file() {
    let data = TempDir::new().unwrap();
    let mut registry = Registry::load(data.path()).unwrap();
    // A folder in place of the file makes the final rename fail.
    fs::create_dir(data.path().join(WORKSPACES_FILE)).unwrap();

    let result = registry.add("Personal");

    assert!(matches!(result, Err(Error::Io { .. })));
    assert!(registry.list().is_empty());
    assert_eq!(fs::read_dir(data.path()).unwrap().count(), 1);
}

#[test]
fn broken_or_unknown_files_are_errors() {
    let data = TempDir::new().unwrap();
    let file = data.path().join(WORKSPACES_FILE);

    fs::write(&file, "{").unwrap();
    assert!(matches!(
        Registry::load(data.path()),
        Err(Error::Json { .. })
    ));

    fs::write(&file, r#"{"version":2,"workspaces":[]}"#).unwrap();
    assert!(matches!(
        Registry::load(data.path()),
        Err(Error::UnsupportedVersion { version: 2, .. })
    ));
}

#[test]
fn workspaces_are_added_renamed_and_removed() {
    let mut f = fixture();
    let other = f.registry.add("Personal").unwrap();

    assert!(other.sources.is_empty());
    assert_ne!(other.id, f.workspace);

    let renamed = f.registry.rename(&other.id, "Side projects").unwrap();
    assert_eq!(renamed.id, other.id);
    assert_eq!(renamed.name, "Side projects");
    assert_eq!(f.reloaded().get(&other.id), Some(&renamed));

    assert_eq!(f.registry.remove(&f.workspace).unwrap().name, "oneBrain");
    assert_eq!(f.reloaded().list(), [renamed]);
}

#[test]
fn empty_workspace_names_are_rejected() {
    let mut f = fixture();
    let before = f.registry.list().to_vec();

    assert_eq!(
        rejection(f.registry.add(" ")),
        ValidationError::EmptyWorkspaceName
    );
    assert_eq!(
        rejection(f.registry.rename(&f.workspace, "")),
        ValidationError::EmptyWorkspaceName
    );
    assert_eq!(f.registry.list(), before);
    assert_eq!(f.reloaded().list(), before);
}

#[test]
fn add_source_assigns_ids_names_and_drops_a_blank_build() {
    let mut f = fixture();
    let api_dir = f.subfolder("gateway-service");
    let web_dir = f.subfolder("host-app");
    let mut candidate = source(&api_dir);
    candidate.name = "  ".into();
    candidate.services.push(service(&api_dir));
    candidate.services[0].build = Some("  ".into());

    let first = f.add(candidate).unwrap();
    let second = f.add(source(&web_dir)).unwrap();

    assert_eq!(first.name, "gateway-service");
    assert_eq!(second.name, "shop");
    assert!(!first.id.is_empty());
    assert_ne!(first.id, second.id);
    assert_ne!(first.services[0].id, first.services[1].id);
    assert_ne!(first.services[0].id, second.services[0].id);
    assert_eq!(first.services[0].build, None);
    assert_eq!(f.sources(), [first, second]);
}

#[test]
fn update_source_replaces_it_and_keeps_existing_ids() {
    let mut f = fixture();
    let saved = f.add(source(f.folder.path())).unwrap();
    let mut changed = saved.clone();
    changed.name = "renamed".into();
    changed.services.push(service(f.folder.path()));

    let updated = f.update(changed).unwrap();

    assert_eq!(updated.id, saved.id);
    assert_eq!(updated.services[0].id, saved.services[0].id);
    assert!(!updated.services[1].id.is_empty());
    assert_eq!(f.reloaded().list()[0].sources, [updated]);
}

#[test]
fn rejected_update_keeps_the_saved_source() {
    let mut f = fixture();
    let saved = f.add(source(f.folder.path())).unwrap();
    let mut changed = saved.clone();
    changed.services[0].run.clear();

    let error = rejection(f.update(changed));

    assert!(matches!(error, ValidationError::EmptyRunCommand { .. }));
    assert_eq!(f.sources(), std::slice::from_ref(&saved));
    assert_eq!(f.reloaded().list()[0].sources, [saved]);
}

#[test]
fn remove_source_deletes_only_that_source() {
    let mut f = fixture();
    let first_dir = f.subfolder("first");
    let second_dir = f.subfolder("second");
    let first = f.add(source(&first_dir)).unwrap();
    let second = f.add(source(&second_dir)).unwrap();

    let removed = f.registry.remove_source(&f.workspace, &first.id).unwrap();

    assert_eq!(removed, first);
    assert_eq!(f.reloaded().list()[0].sources, [second]);
    assert!(first_dir.is_dir());
}

#[test]
fn unknown_workspaces_and_sources_are_reported() {
    let mut f = fixture();
    let saved = f.add(source(f.folder.path())).unwrap();
    let other = f.registry.add("Personal").unwrap().id;

    assert!(matches!(
        f.registry.rename("nope", "x"),
        Err(Error::WorkspaceNotFound(_))
    ));
    assert!(matches!(
        f.registry.remove("nope"),
        Err(Error::WorkspaceNotFound(_))
    ));
    assert!(matches!(
        f.registry.add_source("nope", source(f.folder.path())),
        Err(Error::WorkspaceNotFound(_))
    ));
    // A source is only reachable through its own workspace.
    assert!(matches!(
        f.registry.update_source(&other, saved.clone()),
        Err(Error::SourceNotFound(_))
    ));
    assert!(matches!(
        f.registry.remove_source(&other, &saved.id),
        Err(Error::SourceNotFound(_))
    ));
    assert_eq!(f.sources(), [saved]);
}

#[test]
fn empty_service_names_and_run_commands_are_rejected() {
    assert_eq!(
        rejected_add(|s| s.services[0].name = String::new()),
        ValidationError::EmptyServiceName
    );
    assert_eq!(
        rejected_add(|s| s.services[0].run = " ".into()),
        ValidationError::EmptyRunCommand {
            service: "web".into()
        }
    );
}

#[test]
fn bad_source_paths_are_rejected() {
    assert!(matches!(
        rejected_add(|s| s.path = "relative/path".into()),
        ValidationError::SourcePathNotAbsolute(_)
    ));
    assert!(matches!(
        rejected_add(|s| s.path.push("missing")),
        ValidationError::SourcePathNotFolder(_)
    ));
    assert!(matches!(
        rejected_add(|s| {
            let file = s.path.join("file");
            fs::write(&file, "").unwrap();
            s.path = file;
        }),
        ValidationError::SourcePathNotFolder(_)
    ));
}

/// Other spellings of `path`, a folder named `shop` inside `parent`.
fn same_folder(parent: &Path) -> Vec<std::path::PathBuf> {
    let link = parent.join("link");
    std::os::unix::fs::symlink(parent.join("shop"), &link).unwrap();
    let mut spellings = vec![
        parent.join("shop"),
        parent.join("shop/"),
        parent.join("shop/../shop"),
        link,
    ];
    // The usual macOS volume ignores case; elsewhere this spelling names no folder.
    let shouted = parent.join("SHOP");
    if shouted.is_dir() {
        spellings.push(shouted);
    }
    spellings
}

#[test]
fn a_source_folder_cannot_be_added_to_two_workspaces() {
    let mut f = fixture();
    let shop = f.subfolder("shop");
    f.add(source(&shop)).unwrap();
    let other = f.registry.add("Personal").unwrap().id;

    for path in same_folder(f.folder.path()) {
        assert_eq!(
            rejection(f.registry.add_source(&other, source(&path))),
            ValidationError::DuplicateSourcePath(path)
        );
    }
    assert!(f.reloaded().get(&other).unwrap().sources.is_empty());
}

#[test]
fn a_source_folder_cannot_be_added_twice_to_one_workspace() {
    let mut f = fixture();
    let shop = f.subfolder("shop");
    let saved = f.add(source(&shop)).unwrap();

    for path in same_folder(f.folder.path()) {
        assert_eq!(
            rejection(f.add(source(&path))),
            ValidationError::DuplicateSourcePath(path)
        );
    }
    assert_eq!(f.sources(), [saved]);
}

#[test]
fn a_source_cannot_be_moved_onto_another_source() {
    let mut f = fixture();
    let first_dir = f.subfolder("first");
    let second_dir = f.subfolder("second");
    f.add(source(&first_dir)).unwrap();
    let mut second = f.add(source(&second_dir)).unwrap();
    second.path = first_dir.clone();
    second.services[0].cwd = first_dir.clone();

    assert_eq!(
        rejection(f.update(second)),
        ValidationError::DuplicateSourcePath(first_dir)
    );
}

#[test]
fn a_missing_source_folder_blocks_neither_other_sources_nor_a_rename() {
    let mut f = fixture();
    let gone = f.subfolder("gone");
    let kept = f.subfolder("kept");
    let saved = f.add(source(&gone)).unwrap();
    fs::remove_dir(&gone).unwrap();

    f.add(source(&kept)).unwrap();
    f.registry.rename(&f.workspace, "renamed").unwrap();
    f.registry.remove_source(&f.workspace, &saved.id).unwrap();

    assert_eq!(f.reloaded().list()[0].sources.len(), 1);
}

#[test]
fn bad_service_folders_are_rejected() {
    let outside = TempDir::new().unwrap();

    assert!(matches!(
        rejected_add(|s| s.services[0].cwd = "relative".into()),
        ValidationError::CwdNotAbsolute(_)
    ));
    assert!(matches!(
        rejected_add(|s| s.services[0].cwd.push("missing")),
        ValidationError::CwdNotFolder(_)
    ));
    assert!(matches!(
        rejected_add(|s| s.services[0].cwd = outside.path().into()),
        ValidationError::CwdOutsideSource(_)
    ));
    assert!(matches!(
        rejected_add(|s| s.services[0].cwd.push("..")),
        ValidationError::CwdOutsideSource(_)
    ));
    assert!(matches!(
        rejected_add(|s| {
            let link = s.path.join("link");
            std::os::unix::fs::symlink(outside.path(), &link).unwrap();
            s.services[0].cwd = link;
        }),
        ValidationError::CwdOutsideSource(_)
    ));
}

#[test]
fn unsafe_ids_are_rejected() {
    assert!(matches!(
        rejected_add(|s| s.id = "a/b".into()),
        ValidationError::InvalidId(_)
    ));
    assert!(matches!(
        rejected_add(|s| s.services[0].id = "../x".into()),
        ValidationError::InvalidId(_)
    ));
}

#[test]
fn ids_are_unique_across_workspaces() {
    let mut f = fixture();
    let first_dir = f.subfolder("first");
    let second_dir = f.subfolder("second");
    let saved = f.add(source(&first_dir)).unwrap();
    let other = f.registry.add("Personal").unwrap().id;

    let mut same_source_id = source(&second_dir);
    same_source_id.id = saved.id.clone();
    assert_eq!(
        rejection(f.registry.add_source(&other, same_source_id)),
        ValidationError::DuplicateId(saved.id.clone())
    );

    let mut same_service_id = source(&second_dir);
    same_service_id.services[0].id = saved.services[0].id.clone();
    assert_eq!(
        rejection(f.registry.add_source(&other, same_service_id)),
        ValidationError::DuplicateId(saved.services[0].id.clone())
    );

    let mut twice_in_one = saved.clone();
    twice_in_one.services.push(saved.services[0].clone());
    assert_eq!(
        rejection(f.update(twice_in_one)),
        ValidationError::DuplicateId(saved.services[0].id.clone())
    );

    assert_eq!(f.sources(), [saved]);
}

#[test]
fn json_field_names_are_stable() {
    let full = Workspace {
        id: "w1".into(),
        name: "shop".into(),
        sources: vec![Source {
            id: "r1".into(),
            name: "shop".into(),
            path: "/shop".into(),
            services: vec![Service {
                id: "s1".into(),
                name: "web".into(),
                cwd: "/shop/web".into(),
                run: "npm run dev".into(),
                build: Some("npm run build".into()),
                env: BTreeMap::from([("A".into(), "1".into())]),
            }],
        }],
        shared_env: BTreeMap::from([("B".into(), "2".into())]),
        secret_env_keys: BTreeSet::from(["C".into()]),
        needs_approval: false,
    };

    assert_eq!(
        serde_json::to_string(&full).unwrap(),
        r#"{"id":"w1","name":"shop","sources":[{"id":"r1","name":"shop","path":"/shop","services":[{"id":"s1","name":"web","cwd":"/shop/web","run":"npm run dev","build":"npm run build","env":{"A":"1"}}]}],"sharedEnv":{"B":"2"},"secretEnvKeys":["C"],"needsApproval":false}"#
    );
}

#[test]
fn a_file_without_shared_env_still_loads() {
    let data = TempDir::new().unwrap();
    fs::write(
        data.path().join(WORKSPACES_FILE),
        r#"{"version":1,"workspaces":[{"id":"w1","name":"shop","sources":[]}]}"#,
    )
    .unwrap();

    let registry = Registry::load(data.path()).unwrap();

    let workspace = registry.get("w1").unwrap();
    assert!(workspace.shared_env.is_empty());
    assert!(workspace.secret_env_keys.is_empty());
}

#[test]
fn a_service_env_key_must_be_a_variable_name() {
    let error = rejected_add(|source| {
        source.services[0].env.insert("MY-KEY".into(), "1".into());
    });

    assert_eq!(error, ValidationError::InvalidEnvKey("MY-KEY".into()));
}

#[test]
fn shared_env_and_secret_names_are_saved_and_kept_apart() {
    let mut f = fixture();
    let id = f.workspace.clone();
    let env = BTreeMap::from([("PROFILE".to_owned(), "local".to_owned())]);

    f.registry.set_shared_env(&id, env.clone()).unwrap();
    assert!(f.registry.add_secret_key(&id, "SECRET").unwrap());
    assert!(!f.registry.add_secret_key(&id, "SECRET").unwrap());

    let saved = f.reloaded();
    assert_eq!(saved.get(&id).unwrap().shared_env, env);
    assert_eq!(
        saved.get(&id).unwrap().secret_env_keys,
        BTreeSet::from(["SECRET".to_owned()])
    );

    assert_eq!(
        rejection(f.registry.add_secret_key(&id, "PROFILE")),
        ValidationError::EnvKeyAlsoSecret("PROFILE".into())
    );
    assert_eq!(
        rejection(f.registry.add_secret_key(&id, "no way")),
        ValidationError::InvalidEnvKey("no way".into())
    );
    let clash = BTreeMap::from([("SECRET".to_owned(), "x".to_owned())]);
    assert_eq!(
        rejection(f.registry.set_shared_env(&id, clash)),
        ValidationError::EnvKeyAlsoSecret("SECRET".into())
    );
    let invalid = BTreeMap::from([("1X".to_owned(), "x".to_owned())]);
    assert_eq!(
        rejection(f.registry.set_shared_env(&id, invalid)),
        ValidationError::InvalidEnvKey("1X".into())
    );
    assert_eq!(f.registry.get(&id).unwrap().shared_env, env);

    f.registry.remove_secret_key(&id, "SECRET").unwrap();
    f.registry.remove_secret_key(&id, "SECRET").unwrap();
    assert!(f.reloaded().get(&id).unwrap().secret_env_keys.is_empty());
}

#[test]
fn runtime_json_is_stable() {
    let by_code = ServiceStatus::Exited {
        reason: ExitReason::Code(2),
    };
    let runtime = ServiceRuntime {
        status: ServiceStatus::Exited {
            reason: ExitReason::Signal("SIGKILL".into()),
        },
        pid: Some(7),
        ports: vec![3000],
        cpu_percent: 1.5,
        ram_mb: 20,
        last_build: Some(BuildResult {
            ok: false,
            reason: Some(ExitReason::Code(1)),
            interrupted: false,
            finished_at: 5,
        }),
        last_run_at: Some(9),
    };
    let interrupted = BuildResult {
        ok: false,
        reason: None,
        interrupted: true,
        finished_at: 5,
    };
    let interrupted_json = r#"{"ok":false,"interrupted":true,"finishedAt":5}"#;
    assert_eq!(
        serde_json::to_string(&interrupted).unwrap(),
        interrupted_json
    );
    assert_eq!(
        serde_json::from_str::<BuildResult>(interrupted_json).unwrap(),
        interrupted
    );

    assert_eq!(
        serde_json::to_string(&by_code).unwrap(),
        r#"{"state":"exited","code":2}"#
    );
    let json = serde_json::to_string(&runtime).unwrap();
    assert_eq!(
        json,
        r#"{"status":{"state":"exited","signal":"SIGKILL"},"pid":7,"ports":[3000],"cpuPercent":1.5,"ramMb":20,"lastBuild":{"ok":false,"code":1,"finishedAt":5},"lastRunAt":9}"#
    );
    assert_eq!(
        serde_json::from_str::<ServiceRuntime>(&json).unwrap(),
        runtime
    );
    assert_eq!(
        serde_json::to_string(&ServiceRuntime::default()).unwrap(),
        r#"{"status":{"state":"stopped"},"ports":[],"cpuPercent":0.0,"ramMb":0}"#
    );
}

#[test]
fn default_data_dir_is_in_application_support() {
    let dir = default_data_dir().unwrap();

    assert!(dir.ends_with("Library/Application Support/devops-hub"));
}
