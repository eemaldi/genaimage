//! Settling runs whose prompt ComfyUI no longer knows, and the monitor's
//! polling and back-off policy.

use super::*;

/// Timing of the run monitor. Back-off applies only while the backend cannot be
/// read; a reachable backend is polled every `poll`.
#[derive(Clone, Copy, Debug)]
pub struct MonitorPolicy {
    pub poll: Duration,
    /// Upper bound of the doubling delay between polls while unreachable.
    pub backoff_max: Duration,
    /// The monitor stops after the backend has been unreadable this long.
    pub give_up: Duration,
    /// Pause before an absent prompt is looked up a second time and settled.
    pub absence_recheck: Duration,
}

impl Default for MonitorPolicy {
    fn default() -> Self {
        Self {
            poll: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            give_up: Duration::from_secs(15 * 60),
            absence_recheck: Duration::from_millis(500),
        }
    }
}

impl MonitorPolicy {
    pub(super) fn delay_after(&self, failures: u32) -> Duration {
        self.poll
            .saturating_mul(2u32.saturating_pow(failures))
            .min(self.backoff_max)
    }
}

/// Backend failures that a later poll may recover from.
pub(super) fn is_transient(error: &HarnessError) -> bool {
    matches!(
        error,
        HarnessError::ComfyUi(_) | HarnessError::Backend { .. }
    )
}

impl Harness {
    pub fn with_monitor_policy(mut self, policy: MonitorPolicy) -> Self {
        self.monitor = policy;
        self
    }

    /// Settles an acknowledged run as `lost` when a reachable ComfyUI knows its
    /// prompt neither in the queue nor in the history, on two looks a moment
    /// apart. ComfyUI keeps both in memory, so a restart empties them. The
    /// outcome is unknown and the prompt is never resubmitted. The settlement is
    /// one compare-and-set from a non-terminal status, so a result committed
    /// meanwhile wins and a later one cannot reopen the run.
    pub(super) async fn settle_if_lost(
        &self,
        run: &RunRecord,
        deadline: &CancellationToken,
    ) -> Result<()> {
        before_deadline(deadline, async {
            sleep(self.monitor.absence_recheck).await;
            Ok(())
        })
        .await?;
        let queue = before_deadline(deadline, self.backend.queue()).await?;
        let history = before_deadline(deadline, self.backend.history(&run.prompt_id)).await?;
        if queue.contains(&run.prompt_id)
            || history.prompt_id != run.prompt_id
            || history.outcome != HistoryOutcome::NotFound
        {
            return Ok(());
        }
        let cancelling = if run.status == RunStatus::Cancelling {
            " A cancellation had been requested; it was never confirmed."
        } else {
            ""
        };
        let message = format!(
            "{} no longer knows prompt '{}': it is in neither the queue nor the history, as after a restart or crash. The outcome is unknown, the prompt was not resubmitted and no outputs were captured.{cancelling}",
            self.backend.name(),
            run.prompt_id
        );
        if let Some((updated, transition)) = self
            .transition_to_terminal(&run.id, RunStatus::Lost, Some(&message), None)
            .await?
        {
            self.repository
                .as_async()
                .record_event(
                    &run.id,
                    "run_lost",
                    Some(&message),
                    &json!({
                        "reason": "prompt_absent",
                        "prompt_id": run.prompt_id,
                        "previous_status": run.status,
                    }),
                )
                .await?;
            transition.publish(Event::RunLost { run: updated });
        }
        Ok(())
    }
}
