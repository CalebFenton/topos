use crate::{Error, Store, comment, file, issue, notification};

impl Store {
    /// Prunes notifications, what was in the trash for its time, and unreferenced
    /// files per workspace; opening a `WriteTx` also clears expired idempotency keys.
    pub async fn prune(&self) -> Result<(), Error> {
        for topos in self.every_workspace().await? {
            let inboxes = self.write(&topos, None, 200, async |tx| notification::prune(tx).await);
            inboxes.await?;
            // Commit one transaction per batch so other writers are not starved.
            loop {
                let mut done = false;
                self.write(&topos, None, 200, async |tx| {
                    done = issue::purge(tx).await? && {
                        // The end of a comment or a file in the trash is no news of its issue.
                        tx.keeps_times = true;
                        comment::purge(tx).await? && file::purge(tx).await?
                    };
                    Ok(())
                })
                .await?;
                if done {
                    break;
                }
            }
        }
        Ok(())
    }
}
