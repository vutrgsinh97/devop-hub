use std::fs;
use std::path::{Component, Path, PathBuf};

use hub_core::Service;

use crate::suggestion;

const BOOT_PLUGIN: &str = "spring-boot-maven-plugin";

pub(crate) struct Suggestion {
    pub service: Service,
    /// Module folders covered by this service: no Maven suggestions in or below them.
    pub modules: Vec<PathBuf>,
}

pub(crate) fn suggest(dir: &Path) -> Option<Suggestion> {
    if !dir.join("pom.xml").is_file() {
        return None;
    }
    let modules = pom(dir).map_or_else(Vec::new, |text| modules(dir, &text));
    Some(if modules.is_empty() {
        Suggestion {
            service: single(dir),
            modules,
        }
    } else {
        Suggestion {
            service: aggregate(dir, &modules),
            modules,
        }
    })
}

// Offered without looking for the Spring Boot plugin: it often comes from a parent POM.
fn single(dir: &Path) -> Service {
    let mvn = if has_wrapper(dir) { "./mvnw" } else { "mvn" };
    suggestion(
        dir,
        format!("{mvn} spring-boot:run"),
        Some(format!("{mvn} -q -DskipTests package")),
    )
}

/// One service for a multi-module build. It runs in the module that has the Spring Boot
/// plugin, and builds from `dir` so that the modules it depends on are installed.
fn aggregate(dir: &Path, modules: &[PathBuf]) -> Service {
    let mut candidates = Vec::new();
    for module in modules {
        find_boot_modules(module, &mut candidates);
    }
    // A module may be listed again, by a profile or by a module that groups it.
    candidates.sort();
    candidates.dedup();
    let cwd = match candidates.as_slice() {
        [only] => only.as_path(),
        _ => dir,
    };
    let levels = cwd
        .strip_prefix(dir)
        .map_or(0, |below| below.components().count());
    let up = vec![".."; levels].join("/");
    let (run_mvn, build_mvn) = match (has_wrapper(dir), levels) {
        (false, _) => ("mvn".to_owned(), "mvn"),
        (true, 0) => ("./mvnw".to_owned(), "./mvnw"),
        (true, _) => (format!("{up}/mvnw"), "./mvnw"),
    };
    let install = format!("{build_mvn} -q -DskipTests install");
    let build = if levels == 0 {
        install
    } else {
        format!("cd {up} && {install}")
    };
    let mut service = suggestion(dir, format!("{run_mvn} spring-boot:run"), Some(build));
    service.cwd = cwd.to_owned();
    service
}

/// Adds the modules at or below `module` that mention the Spring Boot plugin. A module
/// that has modules of its own only groups them, so they are looked at instead.
fn find_boot_modules(module: &Path, found: &mut Vec<PathBuf>) {
    let Some(text) = pom(module) else { return };
    let nested = modules(module, &text);
    if nested.is_empty() {
        if text.contains(BOOT_PLUGIN) {
            found.push(module.to_owned());
        }
        return;
    }
    for child in nested {
        find_boot_modules(&child, found);
    }
}

fn has_wrapper(dir: &Path) -> bool {
    dir.join("mvnw").is_file()
}

/// The text of `pom.xml` without comments, so that what is commented out does not count.
fn pom(dir: &Path) -> Option<String> {
    let text = fs::read(dir.join("pom.xml")).ok()?;
    let text = String::from_utf8_lossy(&text);
    let mut parts = text.split("<!--");
    let mut kept = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        if let Some((_, after)) = part.split_once("-->") {
            kept.push_str(after);
        }
    }
    Some(kept)
}

/// The folders named in `<modules>` that lie below `dir` and have a `pom.xml`; plugin
/// settings use the same tags for other things. Folders elsewhere are left alone: a
/// service may not run outside the source folder.
fn modules(dir: &Path, pom: &str) -> Vec<PathBuf> {
    between(pom, "<modules>", "</modules>")
        .flat_map(|block| between(block, "<module>", "</module>"))
        .filter_map(|name| below(dir, name.trim()))
        .filter(|module| module.join("pom.xml").is_file())
        .collect()
}

fn between<'a>(text: &'a str, open: &'a str, close: &'a str) -> impl Iterator<Item = &'a str> {
    text.split(open)
        .skip(1)
        .filter_map(move |part| part.split_once(close))
        .map(|(inside, _)| inside)
}

/// `dir` joined with a module entry, if that is a folder name strictly below `dir`. An
/// entry may also name the module's POM file.
fn below(dir: &Path, entry: &str) -> Option<PathBuf> {
    let mut path = Path::new(entry);
    if path.extension().is_some_and(|extension| extension == "xml") {
        path = path.parent()?;
    }
    let mut relative = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) => relative.push(name),
            Component::ParentDir if relative.pop() => {}
            _ => return None,
        }
    }
    (!relative.as_os_str().is_empty()).then(|| dir.join(relative))
}
