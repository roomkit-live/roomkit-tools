use crate::{
    Automation, AutomationContract, AutomationResult, AutomationRule, ManageAutomationsInput,
    Skills, invalid,
};
use roomkit_tools_core::{Output, ToolError};

impl ManageAutomationsInput {
    fn proposed(&self, old: Option<&AutomationRule>) -> Result<Option<AutomationRule>, ToolError> {
        let editing = self.action == "update";
        let fields = self.title.is_some()
            || self.schedule.is_some()
            || self.skill.is_some()
            || self.instructions.is_some()
            || self.allowed_tools.is_some();
        if self.action != "create" && !editing {
            if fields {
                return Err(invalid("Only create and update accept settings"));
            }
            return Ok(None);
        }
        if editing && !fields {
            return Err(invalid("Provide at least one change"));
        }
        let rule = AutomationRule {
            title: self
                .title
                .clone()
                .or_else(|| old.map(|r| r.title.clone()))
                .unwrap_or_default(),
            schedule: self
                .schedule
                .clone()
                .or_else(|| old.map(|r| r.schedule.clone()))
                .ok_or_else(|| invalid("Missing schedule"))?,
            skill: self
                .skill
                .clone()
                .or_else(|| old.map(|r| r.skill.clone()))
                .unwrap_or_default(),
            instructions: self
                .instructions
                .clone()
                .or_else(|| old.map(|r| r.instructions.clone()))
                .unwrap_or_default(),
            allowed_tools: self
                .allowed_tools
                .clone()
                .or_else(|| old.map(|r| r.allowed_tools.clone()))
                .unwrap_or_default(),
        };
        Ok(Some(rule))
    }
}

impl AutomationContract {
    /// # Errors
    /// Reject invalid requests and proposals that could not be approved.
    pub fn plan(
        skills: &Skills,
        input: ManageAutomationsInput,
        mut rows: Vec<Automation>,
    ) -> Result<Output<AutomationResult>, ToolError> {
        let action = input.action.as_str();
        let approval_required = match action {
            "list" | "status" | "history" => false,
            "create" | "update" | "pause" | "resume" | "run_now" | "remove" => true,
            _ => return Err(invalid("Unknown automation action")),
        };
        if matches!(action, "list" | "create") {
            if input.automation_id.is_some() {
                return Err(invalid("Omit automation_id for list and create"));
            }
            if action == "create" {
                rows.clear();
            }
        } else {
            rows.retain(|row| Some(&row.automation_id) == input.automation_id.as_ref());
            if rows.len() != 1 {
                return Err(invalid("Use an exact automation_id from list"));
            }
        }
        let proposal = input.proposed(rows.first().map(|a| &a.proposal))?;
        if action != "history" {
            for row in &mut rows {
                row.history.clear();
            }
        }
        let data = AutomationResult {
            action: input.action,
            automations: rows,
            proposal,
            approval_required,
            instruction: approval_required.then(|| {
                "Pending local approval. Nothing has changed or run. Ask the user to review the proposal in the app, then wait.".into()
            }),
        };
        // Validate before presenting the proposal, then again against live state on approval.
        if approval_required {
            let before = data.automations.first();
            let id = before.map_or("preview", |a| a.automation_id.as_str());
            Self::commit(skills, &data, id, before)?;
        }
        let text = serde_json::to_string(&data).map_err(|_| invalid("Invalid automation data"))?;
        Ok(Output::new(data, text))
    }
}
