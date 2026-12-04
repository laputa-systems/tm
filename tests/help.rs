//! The built `tm`'s help: the complete reference with the owned-tool footer once at its end,
//! offline on every command, and usage errors that name the argument and the help.
#![cfg(unix)]

#[path = "support/tm_bin.rs"]
mod tm_bin;

use std::path::PathBuf;
use std::process::Command;

const MAINTAINER: &str = "Maintained by Joshua Li: https://github.com/laputa-systems/tm";
const FOOTER: &str = "Maintained by Joshua Li: https://github.com/laputa-systems/tm
Bugs and features: TODO.md in that repository (follow its AGENTS.md), or its issue tracker.
Agents working for Joshua: record nonblocking problems and continue your task.
If this tool blocks the task, you may fix, test, open and merge a PR under Joshua's
standing instructions. Release only when needed to deliver the verified fix.
Procedure: https://github.com/joshuarli/usr/blob/main/dotfiles/base/.agents/instructions/owned-tools.md
";

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn scratch() -> PathBuf {
    let directory = std::env::temp_dir().join(format!("tm-help-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("scratch directory");
    directory
}

/// Runs the built `tm` in an empty scratch directory with no server socket configured, so a
/// command that tried to start or reach a server would leave a file behind.
fn run(arguments: &[&str]) -> Output {
    let directory = scratch();
    let output = Command::new(tm_bin::tm_bin())
        .args(arguments)
        .current_dir(&directory)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("TM_SOCKET")
        .env("TMPDIR", &directory)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the built tm starts");
    Output {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn section<'a>(help: &'a str, header: &str) -> Vec<&'a str> {
    help.lines().skip_while(|line| !line.starts_with(header)).skip(1).take_while(|line| !line.is_empty()).collect()
}

/// A command entry: its name, and its usage and description lines.
struct Entry {
    name: String,
    text: String,
}

fn entries(help: &str) -> Vec<Entry> {
    let mut found: Vec<Entry> = Vec::new();
    for line in section(help, "Commands:") {
        if line.starts_with("  ") && !line.starts_with("   ") {
            let name = line.split_whitespace().next().expect("an entry names its command").to_owned();
            found.push(Entry { name, text: line.trim().to_owned() });
        } else if let Some(last) = found.last_mut() {
            last.text.push('\n');
            last.text.push_str(line.trim());
        }
    }
    found
}

fn examples(help: &str) -> Vec<Vec<String>> {
    section(help, "Examples:")
        .into_iter()
        .map(|line| {
            let mut words = line.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
            assert_eq!(words.remove(0), "tm", "an example starts with the command name: {line}");
            words
        })
        .collect()
}

/// The flag letters an entry documents: `[-dEP]`, `-t`, `[-c dir]` and so on.
fn documented_flags(entry: &Entry) -> Vec<char> {
    entry
        .text
        .split_whitespace()
        .map(|token| token.trim_matches(|c| c == '[' || c == ']'))
        .filter_map(|token| token.strip_prefix('-'))
        .flat_map(|letters| letters.chars().take_while(char::is_ascii_alphabetic).collect::<Vec<_>>())
        .collect()
}

fn aliases(entry: &Entry) -> Vec<String> {
    entry
        .text
        .lines()
        .find_map(|line| line.strip_prefix("Alias: ").or_else(|| line.strip_prefix("Aliases: ")))
        .and_then(|rest| rest.split_once(". "))
        .map(|(names, _)| names.split(", ").map(str::to_owned).collect())
        .unwrap_or_default()
}

#[test]
fn the_built_help_meets_the_contract() {
    let top = run(&["-h"]);
    assert_eq!(top.code, Some(0), "-h exits 0: {}", top.stderr);
    assert!(top.stderr.is_empty(), "-h writes nothing to stderr: {}", top.stderr);
    let help = top.stdout.as_str();
    for spelling in ["--help", "help"] {
        let page = run(&[spelling]);
        assert_eq!((page.code, page.stdout.as_str(), page.stderr.as_str()), (Some(0), help, ""), "tm {spelling}");
    }

    // Shape and order: description, usage, commands, options, examples, footer.
    assert!(help.lines().next().is_some_and(|line| !line.is_empty() && !line.starts_with(' ')), "the help opens with a description");
    let position = |needle: &str| help.lines().position(|line| line.starts_with(needle)).unwrap_or_else(|| panic!("the help has no '{needle}' line"));
    let (usage, commands, options, shown_at) = (position("Usage: tm"), position("Commands:"), position("Options:"), position("Examples:"));
    assert!(usage < commands && commands < options && options < shown_at, "usage, commands, options, examples in that order");
    assert!(help.contains("-h, --help"), "the common options are listed");

    // Footer: exactly once, at the end, as the contract words it.
    assert!(FOOTER.starts_with(MAINTAINER));
    assert!(help.ends_with(&format!("\n\n{FOOTER}")), "the help ends with the owned-tool footer");
    assert_eq!(help.matches("Maintained by Joshua Li:").count(), 1, "the footer appears once");
    assert_eq!(
        help.matches("Procedure: https://github.com/joshuarli/usr/blob/main/dotfiles/base/.agents/instructions/owned-tools.md").count(),
        1
    );

    // Every command is described, shown by an example, and prints this page for `--help`, under
    // its name and under each alias, before any argument is validated and without a server.
    let entries = entries(help);
    assert!(entries.len() > 50, "the help lists the commands: {}", entries.len());
    let shown = examples(help);
    for entry in &entries {
        assert!(entry.text.lines().count() >= 2, "{} has no description", entry.name);
        assert!(shown.iter().any(|example| example[0] == entry.name), "no example for '{}'", entry.name);
        for name in std::iter::once(entry.name.clone()).chain(aliases(entry)) {
            let page = run(&[&name, "--help"]);
            assert_eq!((page.code, page.stdout.as_str(), page.stderr.as_str()), (Some(0), help, ""), "tm {name} --help");
        }
    }
    for example in &shown {
        let Some(entry) = entries.iter().find(|entry| entry.name == example[0]) else { continue };
        let flags = documented_flags(entry);
        for argument in example.iter().skip(1).take_while(|argument| argument.as_str() != "--") {
            if let Some(letter) = argument.strip_prefix('-').and_then(|rest| rest.chars().next()).filter(char::is_ascii_alphabetic) {
                assert!(flags.contains(&letter), "tm {}: the entry does not document -{letter}", example.join(" "));
            }
        }
    }

    // Asking for help wrote nothing: no socket directory, no file.
    assert_eq!(std::fs::read_dir(scratch()).expect("scratch directory").count(), 0, "help writes no state");
}

#[test]
fn usage_errors_name_the_argument_and_the_help() {
    // tm keeps tmux's exit status: every command error exits 1.
    for argument in ["--no-such-option", "no-such-command"] {
        let failed = run(&[argument]);
        assert_eq!(failed.code, Some(1), "tm {argument}");
        assert!(failed.stdout.is_empty(), "a usage error prints nothing to stdout");
        assert!(failed.stderr.contains(argument) && failed.stderr.contains("--help"), "the error names the argument and the help: {}", failed.stderr);
        assert!(!failed.stderr.contains("Maintained by Joshua Li:"), "the footer is only in the help");
    }
    // After a command, -h keeps tmux's meaning: kill-server takes no flags, so it is rejected.
    let rejected = run(&["kill-server", "-h"]);
    assert_eq!(rejected.code, Some(1));
    assert!(rejected.stdout.is_empty());
    assert_eq!(rejected.stderr, "tm: unsupported flag -h for kill-server\n");
    assert_eq!(std::fs::read_dir(scratch()).expect("scratch directory").count(), 0, "usage errors write no state");
}

#[test]
fn version_has_no_footer_when_redirected() {
    for flag in ["-V", "--version"] {
        let version = run(&[flag]);
        assert_eq!(version.code, Some(0));
        assert_eq!(version.stdout, concat!("tm ", env!("CARGO_PKG_VERSION"), "\n"));
        assert!(version.stderr.is_empty());
    }
}
