use std::fs;
use std::path::Path;

use hub_core::{Registry, Service, Source};
use hub_discovery::scan;
use tempfile::TempDir;

const ALL_SCRIPTS: &str = r#"{"scripts":{"dev":"vite","start":"node .","build":"vite build"}}"#;
const SPRING_POM: &str = "<project><artifactId>spring-boot-maven-plugin</artifactId></project>";
const PLAIN_POM: &str = "<project></project>";

fn tree(files: &[(&str, &str)]) -> TempDir {
    let root = TempDir::new().unwrap();
    for (path, content) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    root
}

fn only(root: &Path) -> Service {
    let mut services = scan(root);
    assert_eq!(services.len(), 1, "{services:?}");
    services.remove(0)
}

#[test]
fn package_manager_follows_the_lockfile() {
    for (lockfile, manager) in [
        (Some("pnpm-lock.yaml"), "pnpm"),
        (Some("yarn.lock"), "yarn"),
        (Some("package-lock.json"), "npm"),
        (None, "npm"),
    ] {
        let mut files = vec![("package.json", ALL_SCRIPTS)];
        files.extend(lockfile.map(|name| (name, "")));
        let root = tree(&files);

        let service = only(root.path());

        assert_eq!(service.run, format!("{manager} run dev"));
        assert_eq!(service.build, Some(format!("{manager} run build")));
    }
}

#[test]
fn a_child_without_a_lockfile_inherits_the_source_roots() {
    let root = tree(&[
        ("pnpm-lock.yaml", ""),
        ("apps/web/package.json", ALL_SCRIPTS),
    ]);

    assert_eq!(only(root.path()).run, "pnpm run dev");
}

#[test]
fn the_nearest_lockfile_wins() {
    let root = tree(&[
        ("pnpm-lock.yaml", ""),
        ("apps/yarn.lock", ""),
        ("apps/web/package.json", ALL_SCRIPTS),
        ("server/package-lock.json", ""),
        ("server/package.json", ALL_SCRIPTS),
    ]);

    let runs: Vec<_> = scan(root.path()).into_iter().map(|s| s.run).collect();

    assert_eq!(runs, ["yarn run dev", "npm run dev"]);
}

#[test]
fn a_lockfile_above_the_source_root_is_ignored() {
    let outer = tree(&[
        ("pnpm-lock.yaml", ""),
        ("source/web/package.json", ALL_SCRIPTS),
    ]);

    assert_eq!(only(&outer.path().join("source")).run, "npm run dev");
}

#[test]
fn start_is_used_without_a_dev_script() {
    let root = tree(&[("package.json", r#"{"scripts":{"start":"node ."}}"#)]);

    let service = only(root.path());

    assert_eq!(service.run, "npm run start");
    assert_eq!(service.build, None);
}

#[test]
fn package_without_usable_scripts_is_listed_with_an_empty_run() {
    for manifest in [
        r#"{"name":"lib"}"#,
        r#"{"scripts":{"test":"vitest"}}"#,
        "not json",
    ] {
        let root = tree(&[("package.json", manifest)]);

        let service = only(root.path());

        assert_eq!(service.run, "", "{manifest}");
        assert_eq!(service.build, None, "{manifest}");
    }
}

#[test]
fn services_are_named_after_their_folder() {
    let root = tree(&[
        ("package.json", ALL_SCRIPTS),
        ("apps/web/package.json", ALL_SCRIPTS),
        ("api/pom.xml", SPRING_POM),
    ]);

    let found: Vec<_> = scan(root.path())
        .into_iter()
        .map(|service| (service.name, service.cwd, service.id))
        .collect();

    let root_name = root.path().file_name().unwrap().to_str().unwrap();
    assert_eq!(
        found,
        [
            (root_name.to_owned(), root.path().to_owned(), String::new()),
            ("api".to_owned(), root.path().join("api"), String::new()),
            (
                "web".to_owned(),
                root.path().join("apps/web"),
                String::new()
            ),
        ]
    );
}

#[test]
fn depth_three_is_ignored() {
    let root = tree(&[
        ("a/b/package.json", ALL_SCRIPTS),
        ("a/b/c/package.json", ALL_SCRIPTS),
        ("x/y/z/pom.xml", SPRING_POM),
    ]);

    assert_eq!(only(root.path()).cwd, root.path().join("a/b"));
}

#[test]
fn dependency_and_output_folders_are_skipped() {
    let root = tree(&[
        ("node_modules/dep/package.json", ALL_SCRIPTS),
        ("target/package.json", ALL_SCRIPTS),
        (".git/package.json", ALL_SCRIPTS),
        ("web/dist/package.json", ALL_SCRIPTS),
    ]);

    assert!(scan(root.path()).is_empty());
}

#[test]
fn build_output_and_hidden_folders_are_not_suggested() {
    let root = tree(&[
        (".next/standalone/package.json", ALL_SCRIPTS),
        ("build/package.json", ALL_SCRIPTS),
        ("web/out/package.json", ALL_SCRIPTS),
        ("coverage/package.json", ALL_SCRIPTS),
        (".hidden/package.json", ALL_SCRIPTS),
        ("apps/web/package.json", ALL_SCRIPTS),
    ]);

    assert_eq!(only(root.path()).cwd, root.path().join("apps/web"));
}

#[test]
fn a_source_folder_with_a_skipped_name_is_still_scanned() {
    let outer = tree(&[(".tools/package.json", ALL_SCRIPTS)]);

    assert_eq!(only(&outer.path().join(".tools")).run, "npm run dev");
}

#[test]
fn symlinked_folders_are_not_followed() {
    let outside = tree(&[("package.json", ALL_SCRIPTS)]);
    let root = TempDir::new().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();

    assert!(scan(root.path()).is_empty());
}

#[test]
fn missing_root_gives_nothing() {
    let root = TempDir::new().unwrap();

    assert!(scan(&root.path().join("missing")).is_empty());
}

#[test]
fn maven_always_runs_spring_boot_with_the_wrapper_when_present() {
    for pom in [SPRING_POM, PLAIN_POM] {
        for (wrapper, mvn) in [(true, "./mvnw"), (false, "mvn")] {
            let mut files = vec![("pom.xml", pom)];
            if wrapper {
                files.push(("mvnw", ""));
            }
            let root = tree(&files);

            let service = only(root.path());

            assert_eq!(service.run, format!("{mvn} spring-boot:run"));
            assert_eq!(service.build, Some(format!("{mvn} -q -DskipTests package")));
        }
    }
}

#[test]
fn a_wrapper_higher_up_is_not_used() {
    let root = tree(&[("mvnw", ""), ("api/pom.xml", PLAIN_POM)]);

    assert_eq!(only(root.path()).run, "mvn spring-boot:run");
}

const BOOT_MODULES: &str = "<project><packaging>pom</packaging><modules>
    <module>svc-domain</module>
    <module>svc-application</module>
    <module>svc-presentation</module>
    <!-- <module>svc-old</module> -->
</modules></project>";

#[test]
fn a_multi_module_build_runs_in_its_only_boot_module() {
    for (wrapper, run, build) in [
        (
            true,
            "../mvnw spring-boot:run",
            "cd .. && ./mvnw -q -DskipTests install",
        ),
        (
            false,
            "mvn spring-boot:run",
            "cd .. && mvn -q -DskipTests install",
        ),
    ] {
        let mut files = vec![
            ("svc/pom.xml", BOOT_MODULES),
            ("svc/svc-domain/pom.xml", PLAIN_POM),
            (
                "svc/svc-application/pom.xml",
                "<project><!-- spring-boot-maven-plugin --></project>",
            ),
            ("svc/svc-presentation/pom.xml", SPRING_POM),
        ];
        if wrapper {
            files.push(("svc/mvnw", ""));
        }
        let root = tree(&files);

        let service = only(root.path());

        assert_eq!(service.name, "svc");
        assert_eq!(service.cwd, root.path().join("svc/svc-presentation"));
        assert_eq!(service.run, run);
        assert_eq!(service.build.as_deref(), Some(build));
    }
}

#[test]
fn without_exactly_one_boot_module_it_runs_at_the_root() {
    for (first, second) in [(PLAIN_POM, PLAIN_POM), (SPRING_POM, SPRING_POM)] {
        for (wrapper, mvn) in [(true, "./mvnw"), (false, "mvn")] {
            let mut files = vec![
                (
                    "pom.xml",
                    "<project><modules><module>a</module><module>b</module></modules></project>",
                ),
                ("a/pom.xml", first),
                ("b/pom.xml", second),
            ];
            if wrapper {
                files.push(("mvnw", ""));
            }
            let root = tree(&files);

            let service = only(root.path());

            assert_eq!(service.cwd, root.path());
            assert_eq!(service.run, format!("{mvn} spring-boot:run"));
            assert_eq!(service.build, Some(format!("{mvn} -q -DskipTests install")));
        }
    }
}

#[test]
fn modules_get_no_maven_suggestion_but_keep_their_node_ones() {
    let root = tree(&[
        ("mvnw", ""),
        (
            "pom.xml",
            "<project><modules>
                <module>./group/</module>
                <module>libs/core/pom.xml</module>
            </modules></project>",
        ),
        (
            "group/pom.xml",
            "<project><modules><module>app</module></modules></project>",
        ),
        ("group/app/pom.xml", SPRING_POM),
        ("group/tool/package.json", ALL_SCRIPTS),
        // Not listed as a module, but below one.
        ("group/tool/pom.xml", PLAIN_POM),
        ("libs/core/pom.xml", PLAIN_POM),
        ("libs/core/package.json", ALL_SCRIPTS),
        ("libs/other/pom.xml", PLAIN_POM),
        ("web/package.json", ALL_SCRIPTS),
    ]);

    let found: Vec<_> = scan(root.path())
        .into_iter()
        .map(|service| (service.cwd, service.run))
        .collect();

    assert_eq!(
        found,
        [
            (
                root.path().join("group/app"),
                "../../mvnw spring-boot:run".to_owned()
            ),
            (root.path().join("group/tool"), "npm run dev".to_owned()),
            (root.path().join("libs/core"), "npm run dev".to_owned()),
            (
                root.path().join("libs/other"),
                "mvn spring-boot:run".to_owned()
            ),
            (root.path().join("web"), "npm run dev".to_owned()),
        ]
    );
    assert_eq!(
        scan(root.path())[0].build.as_deref(),
        Some("cd ../.. && ./mvnw -q -DskipTests install")
    );
}

#[test]
fn a_boot_module_listed_twice_is_still_the_only_one() {
    let root = tree(&[
        (
            "pom.xml",
            "<project>
                <modules><module>app</module><module>group</module></modules>
                <profiles><profile><modules>
                    <module>./app</module><module>group/tool</module>
                </modules></profile></profiles>
            </project>",
        ),
        ("app/pom.xml", SPRING_POM),
        (
            "group/pom.xml",
            "<project><modules><module>tool</module></modules></project>",
        ),
        ("group/tool/pom.xml", PLAIN_POM),
    ]);

    assert_eq!(only(root.path()).cwd, root.path().join("app"));
}

#[test]
fn only_module_entries_with_a_pom_count() {
    let settings = "<project><build><plugins><plugin><configuration>
        <modules><module>web</module><module>com.example.Thing</module></modules>
    </configuration></plugin></plugins></build></project>";
    let root = tree(&[("pom.xml", settings), ("web/index.html", "")]);

    let service = only(root.path());

    assert_eq!(service.cwd, root.path());
    assert_eq!(service.build.as_deref(), Some("mvn -q -DskipTests package"));

    // A module that only a profile lists counts too.
    let profile = "<project><profiles><profile><modules><module>extra</module></modules>
        </profile></profiles></project>";
    let root = tree(&[("pom.xml", profile), ("extra/pom.xml", SPRING_POM)]);

    assert_eq!(only(root.path()).cwd, root.path().join("extra"));
}

#[test]
fn modules_outside_the_folder_are_left_alone() {
    let root = tree(&[
        (
            "parent/pom.xml",
            "<project><modules><module>../app</module></modules></project>",
        ),
        ("app/pom.xml", SPRING_POM),
    ]);

    let found: Vec<_> = scan(root.path()).into_iter().map(|s| s.cwd).collect();

    assert_eq!(found, [root.path().join("app"), root.path().join("parent")]);
}

#[test]
fn a_multi_module_suggestion_can_be_saved() {
    let root = tree(&[
        ("pom.xml", BOOT_MODULES),
        ("svc-presentation/pom.xml", SPRING_POM),
    ]);
    let data = TempDir::new().unwrap();
    let mut registry = Registry::load(data.path()).unwrap();
    let workspace = registry.add("shop").unwrap();

    let saved = registry.add_source(
        &workspace.id,
        Source {
            path: root.path().to_owned(),
            services: scan(root.path()),
            ..Source::default()
        },
    );

    assert_eq!(saved.unwrap().services.len(), 1);
}

#[test]
fn folder_with_both_manifests_gives_two_suggestions() {
    let root = tree(&[("package.json", ALL_SCRIPTS), ("pom.xml", SPRING_POM)]);

    let runs: Vec<_> = scan(root.path()).into_iter().map(|s| s.run).collect();

    assert_eq!(runs, ["npm run dev", "mvn spring-boot:run"]);
}

#[test]
fn runnable_suggestions_can_be_saved() {
    let root = tree(&[
        ("web/package.json", ALL_SCRIPTS),
        ("api/pom.xml", PLAIN_POM),
    ]);
    let data = TempDir::new().unwrap();
    let mut registry = Registry::load(data.path()).unwrap();
    let workspace = registry.add("shop").unwrap();

    let saved = registry
        .add_source(
            &workspace.id,
            Source {
                path: root.path().to_owned(),
                services: scan(root.path()),
                ..Source::default()
            },
        )
        .unwrap();

    assert_eq!(saved.services.len(), 2);
}
