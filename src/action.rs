//! The action keys dispatch to terminals and the window, by id
//! (`terminal.copy`, `send:<text>`). From herdr-shell (Apache-2.0).

use gpui::{Action, SharedString};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellAction {
    id: SharedString,
}

impl ShellAction {
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self { id: id.into() }
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

impl Action for ShellAction {
    fn boxed_clone(&self) -> Box<dyn Action> {
        Box::new(self.clone())
    }

    /// Compares ids: every ShellAction is the same Rust type.
    fn partial_eq(&self, action: &dyn Action) -> bool {
        action.as_any().downcast_ref::<Self>().is_some_and(|other| other.id == self.id)
    }

    fn name(&self) -> &'static str {
        Self::name_for_type()
    }

    fn name_for_type() -> &'static str {
        "sasori::ShellAction"
    }

    fn build(value: serde_json::Value) -> anyhow::Result<Box<dyn Action>> {
        let id = value
            .get("id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("ShellAction needs an \"id\""))?;
        Ok(Box::new(Self::new(id.to_owned())))
    }
}
