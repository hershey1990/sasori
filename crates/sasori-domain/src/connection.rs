/// Where Sasori stands with herdr-core (design gap G01).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    /// The first attempt.
    Connecting,
    Connected { core_version: String },
    /// The connection dropped or an attempt failed; the next one is scheduled.
    Reconnecting { reason: String, attempt: u32, retry_secs: u64 },
    /// The core stopped after Sasori had connected. Only the person starts it again.
    Stopped,
    /// No herdr-core was found on this computer.
    NoCore,
    /// The running core can't serve this Sasori. Nothing is run or updated.
    UpdateRequired { message: String },
}

impl ConnectionState {
    /// Whether actions that change the core are allowed.
    pub fn can_act(&self) -> bool {
        matches!(self, Self::Connected { .. })
    }
}
