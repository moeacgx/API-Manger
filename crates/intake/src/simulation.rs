//! 确定性模拟适配器，只有两个明确的夹具型号，没有网络或真实模型后门。
use crate::{application::TestExecutor, domain::*};
use chrono::Utc;
pub struct Simulation;
impl TestExecutor for Simulation {
    fn execute(&self, model: &str, plan: &Plan, round: u16) -> Vec<Evidence> {
        plan.checks
            .iter()
            .map(|check| {
                let (status, reason) = if !matches!(model, "simulation/pass" | "simulation/fail") {
                    (Status::NotApplicable, "simulation_fixture_unmapped")
                } else if *check == Check::Image {
                    (Status::NotApplicable, "simulation_image_not_supported")
                } else if model == "simulation/fail" && round == plan.rounds.min(2) {
                    (Status::Failed, "simulation_expected_failure")
                } else {
                    (Status::PassedPendingConfirmation, "simulation_check_passed")
                };
                Evidence {
                    round,
                    check: *check,
                    status,
                    reason: reason.into(),
                    simulated: true,
                    executor: "deterministic_simulation".into(),
                    plan_version: plan.version,
                    recorded_at: Utc::now(),
                }
            })
            .collect()
    }
}
