//! `baml cloud members` and `baml cloud invitations`.

use anyhow::{Context as _, Result};
use bcs_api::cloud::{
    members::{Invitation, Member, MemberStatus},
    organizations::Role,
};
use clap::{Subcommand, ValueEnum};

use super::{Cloud, CloudScope, Detail, Item, Listing, Row, id, optional, time, word};
use crate::{
    ExitCode,
    output::{CommandContext, Style, layout::Column},
    reporter::Reporter,
};

#[derive(ValueEnum, Clone, Copy, Debug, Default)]
pub(crate) enum RoleArg {
    #[default]
    Member,
    Admin,
}

impl From<RoleArg> for Role {
    fn from(role: RoleArg) -> Self {
        match role {
            RoleArg::Member => Self::Member,
            RoleArg::Admin => Self::Admin,
        }
    }
}

#[derive(Subcommand, Debug)]
pub(crate) enum MembersCommands {
    /// List the organization's members.
    #[command(
        after_long_help = "Examples:\n  List the members of the selected organization:\n    baml cloud members list\n\n  As JSON:\n    baml cloud members list --output-format json"
    )]
    List,
    /// Change a member's role.
    #[command(
        after_long_help = "Examples:\n  Make a member an administrator:\n    baml cloud members update alice@acme.com --role admin"
    )]
    Update {
        /// The member, by email, user ID or membership ID.
        user: String,

        /// The member's new role.
        #[arg(long, value_enum)]
        role: RoleArg,
    },
    /// Remove a member from the organization.
    #[command(
        after_long_help = "Examples:\n  Remove a member:\n    baml cloud members delete alice@acme.com\n\n  Remove a member and revoke the API keys they created:\n    baml cloud members delete alice@acme.com --revoke-keys"
    )]
    Delete {
        /// The member, by email, user ID or membership ID.
        user: String,

        /// Also revoke the API keys the member created.
        #[arg(long)]
        revoke_keys: bool,
    },
}

impl MembersCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        super::run(cx, scope, |cloud| {
            let organization = cloud.organization()?;
            match self {
                Self::List => {
                    let members = cloud.client.list_members(&organization.id)?.members;
                    cloud.show(&Listing(&members))
                }
                Self::Update { user, role } => {
                    let member = find_member(cloud, &organization.id, user)?;
                    let member = cloud.client.change_member_role(
                        &organization.id,
                        &member.id,
                        (*role).into(),
                    )?;
                    cloud.show(&Detail(&member))
                }
                Self::Delete { user, revoke_keys } => {
                    let member = find_member(cloud, &organization.id, user)?;
                    cloud
                        .client
                        .remove_member(&organization.id, &member.id, *revoke_keys)?;
                    Reporter::new().status(
                        "Removed",
                        format!("{} from {}", member.email, organization.name),
                    );
                    Ok(ExitCode::Success)
                }
            }
        })
    }
}

impl Row for Member {
    const COLUMNS: &'static [Column] = &[
        Column::text("EMAIL"),
        Column::text("NAME"),
        Column::text("ROLE"),
        Column::text("STATUS"),
        Column::text("ID"),
    ];
    const PLURAL: &'static str = "members";

    fn cells(&self, style: &Style) -> Vec<String> {
        vec![
            self.email.clone(),
            optional(style, self.name.as_deref()),
            word(&self.role),
            status(style, self.status),
            id(style, &self.id),
        ]
    }
}

impl Item for Member {
    fn heading(&self) -> String {
        self.email.clone()
    }

    fn fields(&self, style: &Style) -> Vec<(&'static str, String)> {
        vec![
            ("Name", optional(style, self.name.as_deref())),
            ("Role", word(&self.role)),
            ("Status", status(style, self.status)),
            ("ID", id(style, &self.id)),
            ("User ID", id(style, &self.user_id)),
        ]
    }
}

fn status(style: &Style, status: MemberStatus) -> String {
    match status {
        MemberStatus::Active => style.good(word(&status)),
        MemberStatus::Inactive => style.dim(word(&status)),
        MemberStatus::Pending => word(&status),
    }
}

/// The member `user` names in `organization`: an email, a user ID or a
/// membership ID.
fn find_member(cloud: &Cloud<'_>, organization: &str, user: &str) -> Result<Member> {
    cloud
        .client
        .list_members(organization)?
        .members
        .into_iter()
        .find(|member| {
            member.id == user || member.user_id == user || member.email.eq_ignore_ascii_case(user)
        })
        .with_context(|| format!("the organization has no member `{user}`"))
}

#[derive(Subcommand, Debug)]
pub(crate) enum InvitationsCommands {
    /// List the organization's pending invitations.
    #[command(
        after_long_help = "Examples:\n  List pending invitations:\n    baml cloud invitations list"
    )]
    List,
    /// Invite someone to the organization by email.
    #[command(
        after_long_help = "Examples:\n  Invite a member:\n    baml cloud invitations create alice@acme.com\n\n  Invite an administrator:\n    baml cloud invitations create alice@acme.com --role admin"
    )]
    Create {
        /// Who to invite.
        email: String,

        /// The role the invitation grants.
        #[arg(long, value_enum, default_value_t)]
        role: RoleArg,
    },
    /// Revoke a pending invitation.
    #[command(
        after_long_help = "Examples:\n  Revoke an invitation by the ID `baml cloud invitations list` shows:\n    baml cloud invitations delete inv_123"
    )]
    Delete {
        /// The invitation's ID.
        id: String,
    },
}

impl InvitationsCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        super::run(cx, scope, |cloud| {
            let organization = &cloud.organization()?.id;
            match self {
                Self::List => {
                    let invitations = cloud.client.list_members(organization)?.invitations;
                    cloud.show(&Listing(&invitations))
                }
                Self::Create { email, role } => {
                    let invitation =
                        cloud
                            .client
                            .invite_member(organization, email, (*role).into())?;
                    cloud.show(&Detail(&invitation))
                }
                Self::Delete { id } => {
                    let invitation = cloud.client.revoke_invitation(organization, id)?;
                    Reporter::new()
                        .status("Revoked", format!("the invitation to {}", invitation.email));
                    Ok(ExitCode::Success)
                }
            }
        })
    }
}

impl Row for Invitation {
    const COLUMNS: &'static [Column] = &[
        Column::text("EMAIL"),
        Column::text("ROLE"),
        Column::text("EXPIRES"),
        Column::text("ID"),
    ];
    const PLURAL: &'static str = "pending invitations";

    fn cells(&self, style: &Style) -> Vec<String> {
        vec![
            self.email.clone(),
            word(&self.role),
            time(self.expires_at),
            id(style, &self.id),
        ]
    }
}

impl Item for Invitation {
    fn heading(&self) -> String {
        self.email.clone()
    }

    fn fields(&self, style: &Style) -> Vec<(&'static str, String)> {
        vec![
            ("Role", word(&self.role)),
            ("Expires", time(self.expires_at)),
            ("ID", id(style, &self.id)),
        ]
    }
}
