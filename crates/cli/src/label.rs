use clap::Subcommand;
use topos_api::{Call, Color, Label, LabelPatch, Name, NewLabel, Ref};

use crate::input::{self, Confirm, Expected};
use crate::output::Text;
use crate::session::{ApiSession, CommandResult};

/// The labels of the workspace. To label an issue use issue update --add-label.
#[derive(Subcommand)]
pub enum Command {
    /// List the workspace's labels.
    List,
    /// Show one label.
    Get {
        /// Label.
        #[arg(value_name = "NAME", value_parser = input::name)]
        label: Ref,
    },
    /// Create a label.
    Create {
        /// Name.
        name: Name,
        /// Color, such as #d97706.
        #[arg(long, value_name = "HEX")]
        color: Option<Color>,
    },
    /// Rename or color a label.
    Update {
        /// Label.
        #[arg(value_name = "NAME", value_parser = input::name)]
        label: Ref,
        /// New name.
        #[arg(long = "name", value_name = "NEW")]
        name: Option<Name>,
        /// Color, such as #d97706.
        #[arg(long, value_name = "HEX")]
        color: Option<Color>,
        #[command(flatten)]
        expect: Expected,
    },
    /// Delete a label and take it off every issue. This cannot be undone.
    Delete {
        /// Label.
        #[arg(value_name = "NAME", value_parser = input::name)]
        label: Ref,
        #[command(flatten)]
        confirm: Confirm,
    },
}

impl Command {
    pub async fn run(self, session: &ApiSession) -> CommandResult {
        match self {
            Self::List => session.show(Label::list()).await,
            Self::Get { label } => {
                session
                    .show(Call::<Label>::get(["labels", label.as_str()]))
                    .await
            }
            Self::Create { name, color } => {
                let (id, color) = (None.into(), color.into());
                session
                    .show(Label::create(&NewLabel { id, name, color }))
                    .await
            }
            Self::Update {
                label,
                name,
                color,
                expect,
            } => {
                let patch = LabelPatch {
                    name: name.into(),
                    color: color.into(),
                    expect: expect.into(),
                };
                input::changes(&patch, "--name or --color")?;
                session.show(Label::update(&label, &patch)).await
            }
            Self::Delete { label, confirm } => {
                let what = format!("This takes the label \"{label}\" off every issue.");
                confirm.check(session.dry_run(), what)?;
                let call = Label::delete(&label);
                session.done(call, "Deleted", "label", label.as_str()).await
            }
        }
    }
}

impl Text for Label {
    fn text(&self) -> String {
        format!("{}  {}", self.name, self.color.0)
    }
}
