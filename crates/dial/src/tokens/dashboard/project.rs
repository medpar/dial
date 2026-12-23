//! Groups working directories into projects.

use crate::paths;
use std::collections::{BTreeSet, HashMap};

/// The most paths listed for one project.
const MAX_PATHS: usize = 6;

/// A project a working directory belongs to; the path is missing for buckets
/// that stand for many unrelated folders.
#[derive(Debug, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: Option<String>,
}

impl Project {
    fn bucket(id: &str, name: &str) -> Project {
        Project {
            id: id.into(),
            name: name.into(),
            path: None,
        }
    }

    fn named(name: &str, path: &str) -> Project {
        Project {
            id: name.to_lowercase(),
            name: name.into(),
            path: Some(path.into()),
        }
    }
}

/// Worktrees fold into their repository, scratch and temporary folders into one
/// bucket each.
pub fn project_of(cwd: &str) -> Option<Project> {
    let path = cwd.trim();
    if path.is_empty() {
        return None;
    }
    if let Some(name) = path.strip_prefix("gemini:") {
        return Some(Project {
            path: None,
            ..Project::named(name, "")
        })
        .filter(|p| !p.id.is_empty());
    }
    let mut cwd = path;
    for marker in [
        "/.claude/worktrees/",
        "/.codex/worktrees/",
        "/.worktrees/",
        "/worktrees/",
    ] {
        let Some(i) = cwd.find(marker).filter(|i| *i > 0) else {
            continue;
        };
        if marker == "/.codex/worktrees/" {
            // ~/.codex/worktrees/<hash>/<repo>/…
            if let Some(repo) = cwd[i + marker.len()..].split('/').nth(1) {
                return Some(Project::named(repo, path)).filter(|p| !p.id.is_empty());
            }
        }
        cwd = &cwd[..i];
        break;
    }
    let contains = |parts: &[&str]| parts.iter().any(|p| cwd.contains(p));
    let starts = |parts: &[&str]| parts.iter().any(|p| cwd.starts_with(p));
    if contains(&["/scratch-workspaces/", "/.dial/desktop/", "/scratchpad"]) {
        return Some(Project::bucket("scratch", "Scratch"));
    }
    if starts(&[
        "/private/tmp",
        "/tmp",
        "/var/folders",
        "/private/var/folders",
    ]) {
        return Some(Project::bucket("tmp", "Temporary folders"));
    }
    let is_home = |user: &str| !user.contains('/');
    if *cwd == *paths::home().to_string_lossy()
        || cwd == "/root"
        || cwd.strip_prefix("/home/").is_some_and(is_home)
    {
        return Some(Project::bucket("home", "Home folder"));
    }
    let name = paths::base(cwd);
    (!matches!(name, "" | "." | "/")).then(|| Project::named(name, path))
}

/// The projects seen so far, by index. The first stands for "no project".
pub struct Projects {
    index: HashMap<(String, String), usize>,
    list: Vec<Entry>,
}

#[derive(Default)]
pub struct Entry {
    pub id: String,
    pub name: String,
    paths: BTreeSet<String>,
}

impl Projects {
    pub fn new() -> Projects {
        let none = Entry {
            name: "No project".into(),
            ..Entry::default()
        };
        Projects {
            index: HashMap::new(),
            list: vec![none],
        }
    }

    /// The index of the project `cwd` belongs to.
    pub fn at(&mut self, cwd: &str) -> usize {
        let Some(p) = project_of(cwd) else { return 0 };
        let i = *self
            .index
            .entry((p.id.clone(), p.name.clone()))
            .or_insert_with(|| {
                self.list.push(Entry {
                    id: p.id,
                    name: p.name,
                    ..Entry::default()
                });
                self.list.len() - 1
            });
        self.list[i].paths.extend(p.path);
        i
    }

    pub fn into_list(self) -> Vec<Entry> {
        self.list
    }
}

impl Entry {
    pub fn paths(&self) -> Vec<String> {
        self.paths.iter().take(MAX_PATHS).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_of_folders() {
        for (cwd, id) in [
            ("/Users/x/Documents/dial", "dial"),
            (
                "/Users/x/Documents/dial/.claude/worktrees/feature-1",
                "dial",
            ),
            ("/Users/x/.codex/worktrees/ab12/Dial/sub", "dial"),
            ("/Users/x/.codex/worktrees/ab12", "x"),
            ("/private/tmp/claude-501/s/1/scratchpad", "scratch"),
            ("/tmp/build", "tmp"),
            ("/home/me", "home"),
            ("/home/me/App/", "app"),
            ("/root", "home"),
            ("gemini:myproj", "myproj"),
            ("", ""),
            ("/", ""),
        ] {
            assert_eq!(project_of(cwd).map_or(String::new(), |p| p.id), id, "{cwd}");
        }
    }

    #[test]
    fn names_and_paths_are_kept() {
        let mut projects = Projects::new();
        assert_eq!(projects.at(""), 0);
        let dial = projects.at("/Users/x/Dial");
        assert_eq!(projects.at("/Users/x/Dial/.worktrees/w"), dial);
        assert_ne!(
            projects.at("/Users/x/dial"),
            dial,
            "names differing in case are listed separately"
        );
        let list = projects.into_list();
        assert_eq!(list[dial].name, "Dial");
        assert_eq!(
            list[dial].paths(),
            ["/Users/x/Dial", "/Users/x/Dial/.worktrees/w"]
        );
    }
}
