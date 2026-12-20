//! The BAML guide for coding agents, compiled in so it always matches the
//! toolchain that prints it.

use clap::ValueEnum;

const CORE: &str = include_str!("../../../../skills/baml/guide.md");
const VERSION_PLACEHOLDER: &str = "{{BAML_TOOLCHAIN_VERSION}}";

/// One part of the guide that the core leaves out.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SkillTopic {
    /// The style rules, each with a bad and a good form.
    Style,
    /// Classes, interfaces, patterns, closures, collections, reflection.
    Language,
    /// Throwing, catching and declaring errors.
    Errors,
    /// `spawn`, futures, locks, `defer` and cleanup.
    Concurrency,
    /// Loops, threads, arguments, and programs you ship.
    Apps,
    /// Functions and classes written in Rust.
    Rust,
    /// Prompts, clients, agents, and debugging a recorded model call.
    Ai,
    /// What runs record, and how to keep a value out.
    Tracing,
    /// Several packages in one repo.
    Workspaces,
}

impl SkillTopic {
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::Style => include_str!("../../../../skills/baml/topics/style.md"),
            Self::Ai => include_str!("../../../../skills/baml/topics/ai.md"),
            Self::Language => include_str!("../../../../skills/baml/topics/language.md"),
            Self::Errors => include_str!("../../../../skills/baml/topics/errors.md"),
            Self::Concurrency => include_str!("../../../../skills/baml/topics/concurrency.md"),
            Self::Apps => include_str!("../../../../skills/baml/topics/apps.md"),
            Self::Rust => include_str!("../../../../skills/baml/topics/rust.md"),
            Self::Tracing => include_str!("../../../../skills/baml/topics/tracing.md"),
            Self::Workspaces => include_str!("../../../../skills/baml/topics/workspaces.md"),
        }
    }
}

/// The core of the guide: what an agent reads before anything else.
pub(crate) fn core() -> String {
    CORE.replace(VERSION_PLACEHOLDER, baml_version::CANONICAL_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(topic: SkillTopic) -> String {
        topic.to_possible_value().unwrap().get_name().to_owned()
    }

    #[test]
    fn the_core_names_its_version_and_every_topic() {
        assert!(core().starts_with(&format!("# BAML {}\n", baml_version::CANONICAL_VERSION)));
        for &topic in SkillTopic::value_variants() {
            let command = format!("`baml skill show {}`", name(topic));
            assert!(core().contains(&command), "{command} is missing");
        }
    }

    #[test]
    fn every_topic_file_can_be_shown() {
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../skills/baml/topics");
        let mut files: Vec<String> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                path.file_stem().unwrap().to_str().unwrap().to_owned()
            })
            .collect();
        files.sort();
        let mut topics: Vec<String> = SkillTopic::value_variants()
            .iter()
            .map(|&topic| name(topic))
            .collect();
        topics.sort();
        assert_eq!(files, topics);
    }

    /// Every agent pays to read the core, and some cut off long output.
    #[test]
    fn the_guide_stays_short() {
        assert!(core().len() < 18_000, "{}", core().len());
        for &topic in SkillTopic::value_variants() {
            let length = topic.text().len();
            assert!(length < 25_000, "{}: {length}", name(topic));
        }
    }

    /// The core lists the rules that the `style` topic explains.
    #[test]
    fn the_core_lists_every_style_rule() {
        let rules: Vec<&str> = SkillTopic::Style
            .text()
            .lines()
            .filter_map(|line| line.strip_prefix("## "))
            .filter(|title| title.starts_with(|first: char| first.is_ascii_digit()))
            .collect();
        assert!(!rules.is_empty());
        for rule in rules {
            assert!(core().lines().any(|line| line == rule), "{rule}");
        }
    }
}
