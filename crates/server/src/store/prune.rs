use crate::store::{Caller, Error, Store, comment, file, issue, notification};

impl Store {
    /// Prunes telemetry, which is of no workspace, and then notifications, what was in the
    /// trash for its time, and unreferenced files per workspace; opening a `WriteTx` also
    /// clears expired idempotency keys.
    ///
    /// A failure in one workspace does not keep the others from their turn. The last one is
    /// returned at the end.
    pub async fn prune(&self) -> Result<(), Error> {
        let mut pruned = self
            .prune_telemetry()
            .await
            .inspect_err(|error| tracing::error!(?error, "pruning telemetry"));
        for topos in self.list_workspaces().await? {
            if let Err(error) = self.prune_workspace(&topos).await {
                tracing::error!(?error, workspace = %topos.workspace, "pruning a workspace");
                pruned = Err(error);
            }
        }
        pruned
    }

    async fn prune_workspace(&self, topos: &Caller) -> Result<(), Error> {
        let inboxes = self.write(topos, None, 200, async |tx| notification::prune(tx).await);
        inboxes.await?;
        // Commit one transaction per batch so other writers are not starved.
        loop {
            let mut done = false;
            self.write(topos, None, 200, async |tx| {
                done = issue::purge(tx).await? && {
                    // The end of a comment or a file in the trash is no news of its issue.
                    tx.keeps_times = true;
                    comment::purge(tx).await? && file::purge(tx).await?
                };
                Ok(())
            })
            .await?;
            if done {
                return Ok(());
            }
        }
    }
}
