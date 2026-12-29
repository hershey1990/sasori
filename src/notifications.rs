//! Attention rules for agent notifications and the tags used to route native
//! OS notification clicks back to a terminal.

use sasori_domain::AgentState;

pub const NOTIFICATION_TAG_PREFIX: &str = "sasori/agent/";
pub const TEST_NOTIFICATION_TAG: &str = "sasori/test";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    Blocked,
    Failed,
    Done,
}

impl AlertKind {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Failed => "error",
            Self::Done => "done",
        }
    }
}

fn busy(state: Option<&AgentState>) -> bool {
    matches!(state, Some(AgentState::Working | AgentState::Blocked | AgentState::Failed))
}

/// Decides whether a status change should alert the person.
///
/// Entering `blocked`/`error` always alerts. Leaving a busy state for a
/// non-busy state (typically `done` or `idle` after working) is a completion
/// alert only when the person is not looking at that terminal.
pub fn alert_for(previous: Option<&AgentState>, next: Option<&AgentState>, looking: bool, notify_on_done: bool) -> Option<AlertKind> {
    if matches!(next, Some(AgentState::Failed)) && !matches!(previous, Some(AgentState::Failed)) {
        return Some(AlertKind::Failed);
    }
    if matches!(next, Some(AgentState::Blocked)) && !matches!(previous, Some(AgentState::Blocked | AgentState::Failed)) {
        return Some(AlertKind::Blocked);
    }
    if notify_on_done && busy(previous) && next.is_some() && !busy(next) && !looking {
        return Some(AlertKind::Done);
    }
    None
}

pub fn notification_tag(terminal: &str, kind: AlertKind) -> String {
    format!("{NOTIFICATION_TAG_PREFIX}{}/{terminal}", kind.slug())
}

/// Returns `(kind_slug, terminal)` for a notification posted by this app.
pub fn parse_notification_tag(tag: &str) -> Option<(&str, &str)> {
    let rest = tag.strip_prefix(NOTIFICATION_TAG_PREFIX)?;
    let (kind, terminal) = rest.split_once('/')?;
    (!kind.is_empty() && !terminal.is_empty()).then_some((kind, terminal))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_and_error_alert_on_entry_but_not_on_repeated_reports() {
        assert_eq!(alert_for(None, Some(&AgentState::Blocked), true, true), Some(AlertKind::Blocked));
        assert_eq!(alert_for(Some(&AgentState::Working), Some(&AgentState::Blocked), false, true), Some(AlertKind::Blocked));
        assert_eq!(alert_for(Some(&AgentState::Blocked), Some(&AgentState::Blocked), false, true), None);
        assert_eq!(alert_for(Some(&AgentState::Blocked), Some(&AgentState::Failed), false, true), Some(AlertKind::Failed));
        assert_eq!(alert_for(None, Some(&AgentState::Failed), false, true), Some(AlertKind::Failed));
    }

    #[test]
    fn done_alerts_when_leaving_busy_only_if_not_looking_and_enabled() {
        assert_eq!(alert_for(Some(&AgentState::Working), Some(&AgentState::Done), false, true), Some(AlertKind::Done));
        assert_eq!(alert_for(Some(&AgentState::Working), Some(&AgentState::Idle), false, true), Some(AlertKind::Done));
        assert_eq!(alert_for(Some(&AgentState::Working), Some(&AgentState::Idle), true, true), None);
        assert_eq!(alert_for(Some(&AgentState::Working), Some(&AgentState::Done), false, false), None);
        assert_eq!(alert_for(None, Some(&AgentState::Idle), false, true), None);
        assert_eq!(alert_for(Some(&AgentState::Working), Some(&AgentState::Working), false, true), None);
        assert_eq!(alert_for(Some(&AgentState::Done), Some(&AgentState::Idle), false, true), None);
        assert_eq!(alert_for(Some(&AgentState::Blocked), Some(&AgentState::Done), false, true), Some(AlertKind::Done));
    }

    #[test]
    fn notification_tags_round_trip_terminal_addresses() {
        let tag = notification_tag("machine/t7", AlertKind::Blocked);
        assert_eq!(tag, "sasori/agent/blocked/machine/t7");
        assert_eq!(parse_notification_tag(&tag), Some(("blocked", "machine/t7")));
        assert_eq!(parse_notification_tag("sasori/test"), None);
        assert_eq!(parse_notification_tag("elsewhere"), None);
    }
}
