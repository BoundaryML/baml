//! Whether a command may run: coding agents read the BAML skill first.
//!
//! Every command states its [`AccessRule`], and takes a [`Pass`] that only
//! this module can make. So no command can skip the check, forget to state a
//! rule, or run on the result of another command's check.
//!
//! People and CI always pass, without a disk access.

mod process;
mod record;

use std::{marker::PhantomData, path::Path};

use baml_env::caller::{Agent, AgentIdentity, Caller};
use serde::Serialize;

pub(crate) use self::record::{RecordScope, SkillRecord};
use crate::output::{Command, CommandContext, RawCommand};

/// The command that prints the skill and lets the agent through.
pub(crate) const SHOW_SKILL: &str = "baml skill show";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AccessRule {
    /// Anyone can run it at any time.
    Open,
    /// For writing BAML: an agent must have seen the skill.
    NeedsSkill,
    /// For building and running BAML, which install steps, build scripts and
    /// benchmarks do for agents that may not be working on BAML at all. An
    /// agent that hasn't seen the skill is reminded of it, never stopped.
    SuggestsSkill,
}

/// Whether this agent has been shown the skill.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SkillStatus {
    Shown,
    NotShown,
    /// There is nowhere to remember it, so `NotShown` would block it forever.
    CannotSave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Allow,
    AllowWithReminder,
    Block,
}

fn decide(
    rule: AccessRule,
    caller: &Caller,
    status_of: impl FnOnce(&Agent) -> SkillStatus,
) -> Access {
    let agent = match (rule, caller) {
        (AccessRule::Open, _)
        | (AccessRule::NeedsSkill | AccessRule::SuggestsSkill, Caller::Person | Caller::Ci) => {
            return Access::Allow;
        }
        (AccessRule::NeedsSkill | AccessRule::SuggestsSkill, Caller::Agent(agent)) => agent,
    };
    match (status_of(agent), &agent.identity) {
        (SkillStatus::Shown, _) => Access::Allow,
        (SkillStatus::NotShown | SkillStatus::CannotSave, _)
            if rule == AccessRule::SuggestsSkill =>
        {
            Access::AllowWithReminder
        }
        (SkillStatus::CannotSave, _) => Access::AllowWithReminder,
        // `AGENT=1` alone is too weak a sign to stop someone for.
        (SkillStatus::NotShown, AgentIdentity::Unnamed) => Access::AllowWithReminder,
        (SkillStatus::NotShown, AgentIdentity::Known(_) | AgentIdentity::SelfNamed(_)) => {
            Access::Block
        }
    }
}

/// Proof that the access check of the command `C` passed.
pub(crate) struct Pass<C: ?Sized> {
    /// A subagent may be using the skill its parent read.
    may_be_subagent: bool,
    command: PhantomData<fn(&C)>,
}

impl<C: Command + ?Sized> Pass<C> {
    pub(crate) fn for_command(cx: &CommandContext) -> anyhow::Result<Self> {
        Self::check(C::ACCESS, cx)
    }
}

impl<C: RawCommand + ?Sized> Pass<C> {
    pub(crate) fn for_raw_command(cx: &CommandContext) -> anyhow::Result<Self> {
        Self::check(C::ACCESS, cx)
    }
}

impl<C: ?Sized> Pass<C> {
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self::new(false)
    }

    fn new(may_be_subagent: bool) -> Self {
        Self {
            may_be_subagent,
            command: PhantomData,
        }
    }

    fn check(rule: AccessRule, cx: &CommandContext) -> anyhow::Result<Self> {
        let mut record = None;
        let access = decide(rule, &cx.caller, |agent| {
            record
                .insert(SkillRecord::of(agent, cx.project_dir.as_deref()))
                .status()
        });
        let show = || {
            record.as_ref().map_or_else(
                || SHOW_SKILL.to_owned(),
                |record| record.scope.show_command(),
            )
        };
        match access {
            Access::Allow => {}
            Access::AllowWithReminder => crate::reporter::print_note(format_args!(
                "note for AI agents: run `{}` before writing BAML ({})",
                show(),
                baml_version::CANONICAL_VERSION
            )),
            Access::Block => {
                let show = show();
                crate::skill_command::warn_if_agent_files_outdated(cx.project_dir.as_deref());
                anyhow::bail!(
                    "read the BAML skill before using BAML in this session\n  \
                     BAML {} differs from what you were trained on.\n  \
                     Run `{show}`, then run this command again.",
                    baml_version::CANONICAL_VERSION
                );
            }
        }
        Ok(Self::new(record.is_some_and(|record| {
            matches!(record.scope, RecordScope::Work(_))
        })))
    }

    /// After a mistake in BAML code: the agent that made it may be a subagent,
    /// which got in because its parent read the skill.
    pub(crate) fn remind_subagent(&self) {
        if self.may_be_subagent {
            crate::reporter::print_note(format_args!(
                "note for AI agents: if you haven't read the BAML skill in this conversation, \
                 run `{SHOW_SKILL}`."
            ));
        }
    }
}

/// What an agent should run before it works on the project at `root`, if it
/// hasn't. For commands that let it through, such as `baml new`.
pub(crate) fn show_command_for(caller: &Caller, root: &Path) -> Option<String> {
    let record = SkillRecord::of(caller.agent()?, Some(root));
    match record.status() {
        SkillStatus::Shown => None,
        SkillStatus::NotShown | SkillStatus::CannotSave => Some(record.scope.show_command()),
    }
}

#[cfg(test)]
mod tests {
    use baml_env::caller::KnownAgent;

    use super::*;

    fn agent(identity: AgentIdentity) -> Caller {
        Caller::Agent(Agent {
            identity,
            detected_by: "TEST",
            present: Vec::new(),
            in_ci: false,
        })
    }

    #[test]
    fn open_commands_people_and_ci_never_look_for_a_record() {
        let never = |_: &Agent| panic!("looked for a record");
        let claude = agent(AgentIdentity::Known(KnownAgent::Claude));
        assert_eq!(decide(AccessRule::Open, &claude, never), Access::Allow);
        for caller in [Caller::Person, Caller::Ci] {
            assert_eq!(
                decide(AccessRule::NeedsSkill, &caller, never),
                Access::Allow
            );
        }
    }

    #[test]
    fn agents_need_the_skill() {
        use SkillStatus::{CannotSave, NotShown, Shown};
        let known = || AgentIdentity::Known(KnownAgent::Codex);
        let named = || AgentIdentity::SelfNamed("new-agent".into());
        for (identity, status, expected) in [
            (known(), Shown, Access::Allow),
            (named(), Shown, Access::Allow),
            (AgentIdentity::Unnamed, Shown, Access::Allow),
            (known(), NotShown, Access::Block),
            (named(), NotShown, Access::Block),
            (AgentIdentity::Unnamed, NotShown, Access::AllowWithReminder),
            (known(), CannotSave, Access::AllowWithReminder),
            (named(), CannotSave, Access::AllowWithReminder),
            (
                AgentIdentity::Unnamed,
                CannotSave,
                Access::AllowWithReminder,
            ),
        ] {
            let caller = agent(identity);
            assert_eq!(
                decide(AccessRule::NeedsSkill, &caller, |_| status),
                expected,
                "{caller:?} {status:?}"
            );
        }
    }

    #[test]
    fn building_and_running_only_remind_agents() {
        use SkillStatus::{CannotSave, NotShown, Shown};
        let never = |_: &Agent| panic!("looked for a record");
        for caller in [Caller::Person, Caller::Ci] {
            assert_eq!(
                decide(AccessRule::SuggestsSkill, &caller, never),
                Access::Allow
            );
        }
        let codex = agent(AgentIdentity::Known(KnownAgent::Codex));
        for (status, expected) in [
            (Shown, Access::Allow),
            (NotShown, Access::AllowWithReminder),
            (CannotSave, Access::AllowWithReminder),
        ] {
            assert_eq!(
                decide(AccessRule::SuggestsSkill, &codex, |_| status),
                expected
            );
        }
    }

    #[test]
    fn an_agent_in_ci_is_still_an_agent() {
        let Caller::Agent(agent) = agent(AgentIdentity::Known(KnownAgent::Claude)) else {
            unreachable!()
        };
        let caller = Caller::Agent(Agent {
            in_ci: true,
            ..agent
        });
        assert_eq!(
            decide(AccessRule::NeedsSkill, &caller, |_| SkillStatus::NotShown),
            Access::Block
        );
    }
}
