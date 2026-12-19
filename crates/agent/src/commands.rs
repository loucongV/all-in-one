//! Actions owned by the client, distinct from text commands advertised by an Agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FastModeChange {
    Toggle,
    Set(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentCommand {
    Fork,
    Side,
    Init,
    Compact,
    Archive,
    Feedback,
    Share,
    Fast,
    Reasoning,
    Model,
    Permissions,
}

impl AgentCommand {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fork => "fork",
            Self::Side => "side",
            Self::Init => "init",
            Self::Compact => "compact",
            Self::Archive => "archive",
            Self::Feedback => "feedback",
            Self::Share => "share",
            Self::Fast => "fast",
            Self::Reasoning => "reasoning",
            Self::Model => "model",
            Self::Permissions => "permissions",
        }
    }
}
