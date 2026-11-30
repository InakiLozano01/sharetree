#![cfg(unix)]

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Stdio};

use common::*;

const CONFIG: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/integrations/warp/sharetree_worktree.toml"
);

fn load() -> toml::Table {
    fs::read_to_string(CONFIG)
        .unwrap()
        .parse()
        .expect("tab config is valid TOML")
}

fn strings(value: &toml::Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

fn placeholders(text: &str) -> BTreeSet<String> {
    text.split("{{")
        .skip(1)
        .map(|rest| rest.split("}}").next().unwrap().trim().to_string())
        .collect()
}

fn substitute(text: &str, values: &[(&str, &str)]) -> String {
    values.iter().fold(text.to_string(), |text, (name, value)| {
        text.replace(&format!("{{{{{name}}}}}"), value)
    })
}

#[test]
fn tab_config_follows_warp_schema() {
    let config = load();
    assert!(config["name"].is_str());
    let panes = config["panes"].as_array().unwrap();
    let ids: Vec<&str> = panes.iter().map(|p| p["id"].as_str().unwrap()).collect();
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len());
    for pane in panes {
        if let Some(split) = pane.get("split") {
            assert!(["horizontal", "vertical"].contains(&split.as_str().unwrap()));
            let children = strings(&pane["children"]);
            assert!(children.len() >= 2);
            assert!(children.iter().all(|c| ids.contains(&c.as_str())));
        } else {
            assert!(["terminal", "agent", "cloud"].contains(&pane["type"].as_str().unwrap()));
        }
    }
    let params = config["params"].as_table().unwrap();
    for param in params.values() {
        assert!(["text", "branch", "repo"].contains(&param["type"].as_str().unwrap()));
    }
    let mut used = placeholders(config["title"].as_str().unwrap());
    for pane in panes {
        used.extend(placeholders(pane["directory"].as_str().unwrap()));
        for command in strings(&pane["commands"]) {
            used.extend(placeholders(&command));
        }
    }
    let declared: BTreeSet<String> = params.keys().cloned().collect();
    assert_eq!(used, declared);
}

#[test]
fn opening_the_tab_creates_a_sharetree_worktree_on_a_new_branch() {
    let sb = Sandbox::home();
    let main = sb.repo("main", &[]);
    let bin = sb.p("bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(BIN, bin.join("sharetree")).unwrap();

    let config = load();
    let pane = &config["panes"].as_array().unwrap()[0];
    let values = [
        ("repo", main.to_str().unwrap()),
        ("base_branch", "main"),
        ("branch_name", "task-1"),
    ];
    let directory = substitute(pane["directory"].as_str().unwrap(), &values);
    let commands: Vec<String> = strings(&pane["commands"])
        .iter()
        .map(|c| substitute(c, &values))
        .collect();
    assert!(commands[0].starts_with("sharetree add "), "{commands:?}");

    let script = format!("{}\npwd -P\ngit branch --show-current", commands.join("\n"));
    let mut cmd = Command::new("sh");
    sb.env(&mut cmd);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = cmd
        .args(["-e", "-c", &script])
        .env("PATH", path)
        .current_dir(&directory)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut lines = stdout.lines().rev();
    assert_eq!(lines.next(), Some("task-1"), "{stdout}");
    let created = Path::new(lines.next().unwrap());
    assert_eq!(created, sb.p("task-1").canonicalize().unwrap());
    assert!(created.join(".git").is_file());
    assert!(sb
        .git(&main, &["worktree", "list", "--porcelain"])
        .contains("branch refs/heads/task-1"));
}
